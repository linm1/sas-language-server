//! The constants that the conditions and expressions of a program compare with variables.

use super::macro_code::holds_macro_code;
use super::{Constant, Parser, closing, identifier, is, is_macro_code, quoted};
use crate::diagnostics::semantic::lex::Token;

/// The comparison operators as symbols and as words.
const COMPARISONS: [&str; 25] = [
    "=", "<", ">", "<=", ">=", "^=", "~=", "<>", "?", "eq", "ne", "gt", "lt", "ge", "le", "in", "like", "contains",
    "between", "eqt", "gtt", "ltt", "get", "let", "net",
];

/// The arithmetic and concatenation operators that are one token.
const ARITHMETIC: [&str; 6] = ["+", "-", "*", "/", "**", "||"];

/// Returns true when the token at `at` is an operator that extends the operand beside it.
fn extends(tokens: &[&Token], at: usize) -> bool {
    let text = tokens[at].text.as_str();
    if COMPARISONS.contains(&text) || ARITHMETIC.contains(&text) {
        return true;
    }
    match text {
        // The `¬` of `¬=`.
        "¬" => is(tokens.get(at + 1), "="),
        // `!!` and `¦¦` are two tokens each. A single `!` or `¦` is OR.
        "!" | "¦" => {
            let pairs = |other: Option<&&Token>| other.is_some_and(|other| other.text == text);
            pairs(tokens.get(at + 1)) || pairs(at.checked_sub(1).and_then(|previous| tokens.get(previous)))
        }
        _ => false,
    }
}

/// Returns true when the operand that starts at `at` is not a part of a longer expression to its left.
fn starts_operand(tokens: &[&Token], at: usize) -> bool {
    at.checked_sub(1).is_none_or(|previous| !extends(tokens, previous))
}

/// Returns true when the operand that ends before `at` is not a part of a longer expression to its right. A `(` after a
/// name, such as that of `h.find`, calls a function, and `{` or `[` reads an element of an array.
fn ends_operand(tokens: &[&Token], at: usize) -> bool {
    let subscripts = |token: &Token| matches!(token.text.as_str(), "(" | "{" | "[");
    tokens.get(at).is_none_or(|token| !subscripts(token) && !extends(tokens, at))
}

/// Returns the value of a quoted constant without a suffix, or none when it holds macro code.
pub(super) fn literal(token: &Token) -> Option<String> {
    let quote = token.text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let inner = token.text.strip_prefix(quote)?.strip_suffix(quote)?;
    let value = inner.replace(&format!("{quote}{quote}"), &quote.to_string());
    (!is_macro_code(&token.text)).then_some(value)
}

impl Parser {
    /// Records the constants of a condition or an expression of a SAS statement, unless it holds macro code.
    pub(super) fn condition(&mut self, tokens: &[&Token]) {
        if !holds_macro_code(tokens) {
            self.comparisons(tokens, &[]);
        }
    }

    /// Records the constants that an expression compares with a variable. A comparison that selects records to remove
    /// is left out. These are `^=`, `~=`, `¬=`, `NE`, `NOT IN` and every comparison inside a negated group.
    /// `assignments` holds the indices of the `=` tokens that compare nothing.
    pub(super) fn comparisons(&mut self, tokens: &[&Token], assignments: &[usize]) {
        let negates = |index: Option<usize>| {
            index.is_some_and(|index| matches!(tokens[index].text.as_str(), "not" | "^" | "~" | "¬"))
        };
        let mut found: Vec<(&Token, &Token)> = Vec::new();
        // The index at which the last negated group so far ends.
        let mut negated_end = 0;
        for (index, token) in tokens.iter().enumerate() {
            let previous = index.checked_sub(1);
            if token.text == "(" && negates(previous) {
                negated_end = negated_end.max(closing(tokens, index));
            }
            if index < negated_end {
                continue;
            }
            match token.text.as_str() {
                // The `=` of `¬=`.
                "=" if previous.is_some_and(|previous| tokens[previous].text == "¬") => continue,
                "=" | "eq" if !assignments.contains(&index) => {}
                "in" if !negates(previous) => {
                    let Some(variable) = previous else { continue };
                    if !is(tokens.get(index + 1), "(") {
                        continue;
                    }
                    let close = closing(tokens, index + 1);
                    if !starts_operand(tokens, variable) || !ends_operand(tokens, close + 1) {
                        continue;
                    }
                    let items = &tokens[index + 2..close];
                    let plain = items.iter().all(|item| {
                        quoted(item) || item.text == "," || item.text.starts_with(|c: char| c.is_ascii_digit())
                    });
                    if plain {
                        found.extend(items.iter().filter(|item| quoted(item)).map(|item| (tokens[variable], *item)));
                    }
                    continue;
                }
                _ => continue,
            }
            let (Some(left), Some(right)) = (previous, tokens.get(index + 1)) else { continue };
            if !starts_operand(tokens, left) || !ends_operand(tokens, index + 2) {
                continue;
            }
            let left = tokens[left];
            if quoted(right) {
                found.push((left, right));
            } else if quoted(left) {
                found.push((right, left));
            }
        }
        for (variable, constant) in found {
            self.constant(variable, constant);
        }
    }

    /// Records a constant of a variable that is written as `V` or `alias.V`. In a DATA step a name such as `h.x` is an
    /// attribute of an object and no variable, because the step has no table aliases.
    pub(super) fn constant(&mut self, variable: &Token, constant: &Token) {
        let variable_start = variable.start;
        let (qualifier, variable) = match variable.text.split_once('.') {
            Some((alias, name)) if !self.data_step && identifier(alias) && alias != "first" && alias != "last" => {
                (Some(alias), name)
            }
            Some(_) => return,
            None => (None, variable.text.as_str()),
        };
        let Some(value) = literal(constant) else { return };
        let value = value.trim_end();
        if identifier(variable) && !value.is_empty() {
            self.program.constants.push(Constant {
                variable: variable.to_string(),
                value: value.to_string(),
                start: constant.start,
                end: constant.end,
                qualifier: qualifier.map(str::to_string),
                variable_start,
                unchecked: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::read;

    fn constants(text: &str) -> Vec<String> {
        read(text).constants.into_iter().map(|constant| constant.value).collect()
    }

    /// A program for each place that holds a condition, with `{}` in the place of the condition.
    const CONTEXTS: [&str; 16] = [
        "data a; if {} then x = 1; run;",
        "data a; where {}; run;",
        "data a; select; when ({}) x = 1; otherwise; end; run;",
        "data a; do while ({}); end; run;",
        "data a; do until ({}); end; run;",
        "data a; do i = 1 to 2 while ({}); end; run;",
        "data a; do i = 1 to &n until ({}); end; run;",
        "data a; if y then do i = 1 to 2 while ({}); end; run;",
        "proc print data=b; where {}; run;",
        "proc sql; select * from b where {}; quit;",
        "proc sql; select * from b join c on {}; quit;",
        "proc sql; select * from b group by z having {}; quit;",
        "proc sql; select {} from b; quit;",
        "proc sql; select * from b order by {}; quit;",
        "proc sql; select * from b group by {}; quit;",
        "proc sql; select case when {} then 1 end from b; quit;",
    ];

    /// Conditions and whether `BAD` is compared with a variable in them.
    const CONDITIONS: [(&str, bool); 26] = [
        ("flag = 'BAD'", true),
        ("a.flag = 'BAD'", true),
        ("'BAD' = flag", true),
        ("flag eq 'BAD'", true),
        ("flag in ('BAD')", true),
        ("y and flag = 'BAD' or z", true),
        ("y | flag = 'BAD' ! z", true),
        ("flag = 'BAD' || b", false),
        ("flag = 'BAD' !! b", false),
        ("b !! flag = 'BAD'", false),
        ("b ¦¦ flag = 'BAD'", false),
        ("b || flag in ('BAD')", false),
        ("a + flag = 'BAD'", false),
        ("a - flag = 'BAD'", false),
        ("a * flag = 'BAD'", false),
        ("a / flag = 'BAD'", false),
        ("a ** flag = 'BAD'", false),
        ("flag = 'BAD' + 1", false),
        ("'BAD' = upcase(flag)", false),
        ("'BAD' = arr{1}", false),
        ("'BAD' = h.find()", false),
        ("upcase(flag) = 'BAD'", false),
        ("y = flag = 'BAD'", false),
        ("y < flag = 'BAD'", false),
        ("flag in ('BAD') = y", false),
        ("flag ne 'BAD'", false),
    ];

    #[test]
    fn finds_a_comparison_that_its_neighbours_do_not_extend() {
        for context in CONTEXTS {
            for (condition, compared) in CONDITIONS {
                let text = context.replace("{}", condition);
                // `a.flag` of a DATA step is an object attribute and no variable.
                let attribute = context.starts_with("data ") && condition.starts_with("a.");
                let expected: &[&str] = if compared && !attribute { &["BAD"] } else { &[] };
                assert_eq!(constants(&text), expected, "{text}");
            }
        }
    }

    #[test]
    fn tells_the_column_modifiers_and_assignments_of_sql_from_comparisons() {
        for query in [
            "select a.flag='BAD' label='x' from b a",
            "select a.flag='BAD' format=8. from b a",
            "select a.flag='BAD' format=$8. label='x' from b a",
            "select a.flag='BAD' informat=8. from b a",
            "select a.flag='BAD' length=4 label='x' from b a",
            "create table t as select 'BAD' as flag transcode=no from b",
            "create table t as select 'BAD' as flag label='x' from b",
            "select 'BAD' as flag format=$8. informat=$8. length=8 from b",
            "create table t as select 'BAD' as flag transcode=no label='x' from b",
            "select * from b a order by a.flag='BAD'",
            "select * from b a order by a.flag='BAD' desc",
            "select * from b a group by a.flag='BAD'",
            "select label='BAD' from b",
            "select z, label='BAD' from b",
            "select * from b where label='BAD'",
            "select * from b where (label='BAD')",
            "select * from b where y and label='BAD'",
            "select case when label='BAD' then 1 end label='x' from b",
            "select count(*) label='x' from b where flag='BAD'",
            "create table t(keep=z label='x') as select * from b where flag='BAD'",
            "select z label='x' from b(keep=z label='x') where flag='BAD'",
            "create table t (z char(8) label='x', y num format=8. label='x') ; select * from t where flag='BAD'",
            "update b set flag='x', y='z' where flag='BAD'",
            "insert into b set flag='x', y='z' set flag='x'; select * from b where flag='BAD'",
            "update b set y=case when flag='BAD' then 'x' end",
            "connect to odbc (user='x' password='y'); select * from b where flag='BAD'",
        ] {
            assert_eq!(constants(&format!("proc sql; {query}; quit;")), ["BAD"], "{query}");
        }
        for statement in [
            "select x || 'BAD' as flag from b",
            "libname x odbc user='u' schema='s'",
            "ods html file='f' style='s'",
            "filename f 'p' encoding='e'",
        ] {
            assert_eq!(constants(&format!("proc sql; {statement}; quit;")), [""; 0], "{statement}");
        }
    }

    #[test]
    fn reads_the_conditions_of_a_do_statement_and_not_its_values() {
        assert_eq!(constants("data a; do flag = 'x', 'y'; end; run;"), [""; 0]);
        assert_eq!(constants("data a; do flag = 'x' while (flag = 'BAD'); end; run;"), ["BAD"]);
        let both = "data a; do i = 1 while (flag = 'a'), 2 until (flag = 'b'); end; run;";
        assert_eq!(constants(both), ["a", "b"]);
        assert_eq!(constants("data a; do while (flag = 'BAD' and &p); end; run;"), [""; 0]);
    }
}
