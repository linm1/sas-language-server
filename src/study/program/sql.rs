//! The queries of PROC SQL, their table aliases, their `alias.column` names and the constants of their select lists.

use std::collections::HashMap;
use std::ops::Range;

use super::macro_code::{after_name, attached, holds_macro_code, is_call, skipped_clauses};
use super::{Column, Name, Parser, Read, Table, after_group, closing, identifier, is, is_macro_code, quoted};
use crate::diagnostics::semantic::lex::Token;

/// The keywords that can follow a table of PROC SQL, so they are not its alias.
const NOT_ALIAS: [&str; 17] = [
    "cross",
    "except",
    "from",
    "full",
    "group",
    "having",
    "inner",
    "intersect",
    "join",
    "left",
    "natural",
    "on",
    "order",
    "right",
    "union",
    "using",
    "where",
];

/// The column modifiers of a select item or column definition.
const MODIFIERS: [&str; 5] = ["format", "informat", "label", "length", "transcode"];

/// The tokens after which a name starts an expression, so it is not a modifier of what stands before it.
const OPENERS: [&str; 31] = [
    "(", ",", "=", "<", ">", "<=", ">=", "^=", "~=", "<>", "&", "|", "!", "^", "~", "and", "by", "case", "distinct",
    "else", "eq", "having", "if", "not", "on", "or", "select", "then", "unique", "when", "where",
];

/// Returns the indices of the `=` tokens of a statement that compare nothing. These are the `=` of a column modifier and
/// of an assignment of the SET clause of UPDATE or INSERT.
fn assignments(tokens: &[&Token]) -> Vec<usize> {
    let changes = is(tokens.first(), "update") || is(tokens.first(), "insert");
    let mut found = Vec::new();
    let mut depth = 0usize;
    let mut in_set = false;
    for (index, token) in tokens.iter().enumerate() {
        match token.text.as_str() {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            "set" if depth == 0 => in_set = changes,
            "where" if depth == 0 => in_set = false,
            "=" if index >= 2 => {
                let before = tokens[index - 2].text.as_str();
                let modifier = MODIFIERS.contains(&tokens[index - 1].text.as_str()) && !OPENERS.contains(&before);
                if modifier || in_set && depth == 0 && matches!(before, "set" | ",") {
                    found.push(index);
                }
            }
            _ => {}
        }
    }
    found
}

/// The words that start a statement of PROC SQL that compares values. Other statements, such as `libname` and `ods`,
/// give their options a value with `=`.
const COMPARING: [&str; 8] = ["(", "alter", "create", "delete", "insert", "select", "update", "validate"];

/// The words after which a name and a `(` can start the data set options of a table.
const BEFORE_TABLE: [&str; 7] = ["from", "into", "join", "like", "table", "update", "view"];

/// Returns the indices of the `=` tokens of the data set options that follow a table name, without those inside a
/// `WHERE=` expression.
fn group_assignments(tokens: &[&Token], open: usize) -> Vec<usize> {
    let mut found = Vec::new();
    let close = closing(tokens, open);
    let mut at = open + 1;
    while at < close {
        if tokens[at].text == "where" && is(tokens.get(at + 1), "=") {
            found.push(at + 1);
            at = after_group(tokens, at + 2);
            continue;
        }
        if tokens[at].text == "=" {
            found.push(at);
        }
        at += 1;
    }
    found
}

/// Returns the indices of the `=` tokens that compare nothing after the table names of a statement. These are those of the
/// data set options and of the arguments of the macro calls that are attached to a name. `tables` holds the bytes at
/// which table names start. A `(` after a table name starts options when a `name=` follows it.
fn option_assignments(tokens: &[&Token], tables: &[usize]) -> Vec<usize> {
    let mut found = Vec::new();
    for name in 1..tokens.len() {
        // The first table of a join in parentheses stands after them.
        let before = tokens[..name].iter().rev().find(|token| token.text != "(");
        let names_table = tables.contains(&tokens[name].start)
            || before.is_some_and(|before| BEFORE_TABLE.contains(&before.text.as_str()));
        if !names_table {
            continue;
        }
        let mut at = name + 1;
        loop {
            let call = tokens.get(at).is_some_and(|next| next.start == tokens[at - 1].end && is_call(&next.text));
            let open = at + usize::from(call);
            if is(tokens.get(open), "(") && (call || is(tokens.get(open + 2), "=")) {
                found.extend(group_assignments(tokens, open));
            }
            at = after_group(tokens, open);
            if !call {
                break;
            }
        }
    }
    found
}

/// What the aliases of one query stand for.
#[derive(Default)]
struct Aliases {
    /// The table of each alias, or none for a subquery or an alias that is bound twice.
    bound: HashMap<String, Option<Table>>,
    /// The bytes at which the table names of FROM and JOIN start.
    places: Vec<usize>,
    /// The old and new names of the `RENAME=` options of each alias.
    renamed: HashMap<String, Vec<String>>,
}

impl Aliases {
    fn bind(&mut self, alias: &str, table: Option<Table>, renamed: &[String]) {
        self.renamed.entry(alias.to_string()).or_default().extend_from_slice(renamed);
        self.bound
            .entry(alias.to_string())
            .and_modify(|known| {
                if *known != table {
                    *known = None;
                }
            })
            .or_insert(table);
    }
}

/// A query without the queries inside it.
struct Block<'a> {
    parent: Option<usize>,
    tokens: Vec<&'a Token>,
}

/// Returns true when a part of a name starts with `&` or `%` and holds macro code.
fn macro_part(text: &str) -> bool {
    text.starts_with(['&', '%']) && is_macro_code(text)
}

/// Returns the index after the parts that start at `at` and are written without white space, with the arguments of
/// their macro calls. The second value is true when a part outside those arguments is no macro code.
fn glued_name(tokens: &[&Token], mut at: usize) -> (usize, bool) {
    let mut named = false;
    loop {
        named |= !macro_part(&tokens[at].text);
        at = after_group(tokens, at + 1);
        let joined = tokens
            .get(at)
            .is_some_and(|next| next.start == tokens[at - 1].end && (identifier(&next.text) || macro_part(&next.text)));
        if !joined {
            return (at, named);
        }
    }
}

/// Splits a statement into its queries. A subquery leaves its parentheses in the outer query.
fn query_blocks<'a>(tokens: &[&'a Token], parent: Option<usize>, blocks: &mut Vec<Block<'a>>) {
    let mut current = blocks.len();
    blocks.push(Block { parent, tokens: Vec::new() });
    let mut at = 0;
    let mut depth = 0usize;
    while at < tokens.len() {
        let token = tokens[at];
        match token.text.as_str() {
            "(" if is(tokens.get(at + 1), "select") => {
                let close = closing(tokens, at);
                query_blocks(&tokens[at + 1..close], Some(current), blocks);
                blocks[current].tokens.push(token);
                blocks[current].tokens.extend(tokens.get(close));
                at = close + 1;
                continue;
            }
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            "except" | "intersect" | "union" if depth == 0 => {
                current = blocks.len();
                blocks.push(Block { parent, tokens: Vec::new() });
            }
            _ => {}
        }
        blocks[current].tokens.push(token);
        at += 1;
    }
}

impl Parser {
    /// Reads a statement of PROC SQL.
    pub(super) fn sql_statement(&mut self, tokens: &[&Token]) {
        let pass_through = tokens.windows(2).any(|pair| pair[0].text == "connection" && pair[1].text == "to");
        if pass_through || is(tokens.first(), "execute") {
            return;
        }
        let starts = |first: &str, second: &str| is(tokens.first(), first) && is(tokens.get(1), second);
        let creates_table = starts("create", "table");
        if creates_table && let Some(table) = self.table_at(tokens, 2) {
            self.program.writes.push(table);
        }
        let mut blocks = Vec::new();
        query_blocks(tokens, None, &mut blocks);
        let first_read = self.program.reads.len();
        let mut aliases: Vec<Aliases> = Vec::new();
        for block in &blocks {
            let bound = self.tables_of_query(&block.tokens);
            aliases.push(bound);
        }
        // The name that a statement creates or inserts into is a table and no `alias.column`. Macro calls can stand
        // before it.
        if creates_table || starts("create", "view") || starts("insert", "into") {
            let mut at = 2;
            while tokens.get(at).is_some_and(|token| is_call(&token.text)) {
                at = after_group(tokens, at + 1);
            }
            if let (Some(token), Some(first)) = (tokens.get(at), aliases.first_mut()) {
                first.places.push(token.start);
            }
        }
        let table_names: Vec<usize> = aliases.iter().flat_map(|query| query.places.iter().copied()).collect();
        if tokens.first().is_some_and(|first| COMPARING.contains(&first.text.as_str())) {
            let compare_nothing = [assignments(tokens), option_assignments(tokens, &table_names)].concat();
            self.comparisons(tokens, &compare_nothing);
        }
        for (index, block) in blocks.iter().enumerate() {
            self.columns(index, block, &blocks, &aliases);
            self.selected_constants(&block.tokens);
        }
        let skipped = match tokens {
            [first, .., last] if self.changes_by_macro(tokens, &table_names) => {
                std::iter::once(first.start..last.end).collect()
            }
            _ => skipped_clauses(tokens, &table_names),
        };
        self.leave_out(&skipped, first_read);
    }

    /// Returns true when an UPDATE, INSERT or ALTER statement holds macro code, which leaves the whole statement
    /// unchecked. A table name that a known `%LET` value completes is no macro code.
    fn changes_by_macro(&self, tokens: &[&Token], table_names: &[usize]) -> bool {
        let target = match tokens.first().map(|first| first.text.as_str()) {
            Some("update") => 1,
            Some("alter" | "insert") => 2,
            _ => return false,
        };
        tokens.iter().enumerate().any(|(index, token)| {
            let names_table = index == target || table_names.contains(&token.start);
            is_macro_code(&token.text) && !(names_table && self.table(token).is_some())
        })
    }

    /// Removes the columns, constants and option variables that are at the bytes of a skipped clause. `first_read` is
    /// the index of the first read of the statement.
    fn leave_out(&mut self, skipped: &[Range<usize>], first_read: usize) {
        let kept = |byte: usize| !skipped.iter().any(|clause| clause.contains(&byte));
        self.program.columns.retain(|column| kept(column.name.start));
        self.program.constants.retain(|constant| kept(constant.start));
        for read in &mut self.program.reads[first_read..] {
            read.options.variables.retain(|name| kept(name.start));
        }
    }

    /// Records the tables after FROM and JOIN of a query and returns what each alias and table name stands for.
    fn tables_of_query(&mut self, tokens: &[&Token]) -> Aliases {
        let mut aliases = Aliases::default();
        for (index, token) in tokens.iter().enumerate() {
            let from = token.text == "from";
            if !from && token.text != "join" {
                continue;
            }
            let mut at = index + 1;
            while at < tokens.len() {
                let mut table = None;
                let mut renamed = Vec::new();
                // True when the text does not show the new names of `RENAME=`.
                let mut hidden = false;
                if tokens[at].text == "(" {
                    at = after_group(tokens, at);
                } else if attached(tokens, at) {
                    aliases.places.push(tokens[at].start);
                    at = after_name(tokens, at);
                } else {
                    table = self.table(tokens[at]);
                    if table.is_none() {
                        break;
                    }
                    aliases.places.push(tokens[at].start);
                    let (options, next) = self.options(tokens, at + 1, false, true);
                    at = next;
                    renamed = options.rename.iter().flat_map(|(old, new)| [old.clone(), new.clone()]).collect();
                    hidden = options.rename_unknown;
                    if let Some(table) = table.clone() {
                        self.program.reads.push(Read { table, options });
                    }
                }
                // What the alias stands for. Its columns are unknown when the new names are.
                let bound = table.clone().filter(|_| !hidden);
                let explicit = is(tokens.get(at), "as");
                at += usize::from(explicit);
                let word = tokens.get(at).filter(|token| !NOT_ALIAS.contains(&token.text.as_str()));
                let by_macro = word
                    .is_some_and(|word| holds_macro_code(&[word]) || identifier(&word.text) && attached(tokens, at));
                if by_macro {
                    // The alias is unknown. Without AS, macro code that stands alone can also be a clause, so the member
                    // still names the table.
                    let (next, named) = glued_name(tokens, at);
                    if let Some(found) = table.as_ref().filter(|_| !explicit && !named) {
                        aliases.bind(&found.member, bound.clone(), &renamed);
                    }
                    at = next;
                } else {
                    match (word.filter(|word| identifier(&word.text)), &table) {
                        (Some(alias), _) => {
                            aliases.bind(&alias.text, bound, &renamed);
                            at += 1;
                        }
                        (None, Some(found)) => aliases.bind(&found.member, bound, &renamed),
                        (None, None) => {}
                    }
                }
                if !(from && is(tokens.get(at), ",")) {
                    break;
                }
                at += 1;
            }
        }
        aliases
    }

    /// Records the `alias.column` names of a query. An alias of an outer query is visible in a subquery.
    fn columns(&mut self, index: usize, block: &Block, blocks: &[Block], aliases: &[Aliases]) {
        for (place, token) in block.tokens.iter().enumerate() {
            let Some((alias, column)) = token.text.split_once('.') else { continue };
            if !identifier(alias)
                || !identifier(column)
                || aliases[index].places.contains(&token.start)
                || attached(&block.tokens, place)
                || is(block.tokens.get(place + 1), "(")
            {
                continue;
            }
            let mut query = Some(index);
            while let Some(current) = query {
                if let Some(bound) = aliases[current].bound.get(alias) {
                    let renamed = aliases[current].renamed.get(alias);
                    let renames = renamed.is_some_and(|names| names.iter().any(|name| name == column));
                    if let Some(table) = bound.as_ref().filter(|_| !renames) {
                        let start = token.start + alias.len() + 1;
                        let name = Name { text: column.to_string(), start, end: token.end };
                        self.program.columns.push(Column { table: table.clone(), name });
                    }
                    break;
                }
                query = blocks[current].parent;
            }
        }
    }

    /// Records the `"constant" as V` items of the select list of a query.
    fn selected_constants(&mut self, tokens: &[&Token]) {
        let Some(select) = tokens.iter().position(|token| token.text == "select") else { return };
        let end = tokens.iter().position(|token| token.text == "from").unwrap_or(tokens.len());
        for index in select + 1..end {
            let starts = matches!(tokens[index - 1].text.as_str(), "select" | "distinct" | "unique" | ",");
            let ends = tokens.get(index + 3).is_none_or(|token| {
                let word = token.text.as_str();
                matches!(word, "," | "from" | "into") || MODIFIERS.contains(&word)
            });
            if starts
                && ends
                && quoted(tokens[index])
                && is(tokens.get(index + 1), "as")
                && let Some(variable) = tokens.get(index + 2)
            {
                self.constant(variable, tokens[index]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::read;

    /// Returns the column names, constants and data set option variables that the rules check in a program.
    fn checked(text: &str) -> Vec<String> {
        let program = read(text);
        let columns = program.columns.into_iter().map(|column| column.name.text);
        let constants = program.constants.into_iter().map(|constant| constant.value);
        let variables = program.reads.into_iter().flat_map(|read| read.options.variables).map(|name| name.text);
        columns.chain(constants).chain(variables).collect()
    }

    #[test]
    fn skips_each_clause_that_holds_macro_code() {
        for query in [
            "select case when a.paramcd='BAD' and &cond then 'Y' end as flag from clin.dm as a",
            "select case when &neg (a.paramcd='BAD') then 'Y' end as flag from clin.dm as a",
            "select a.typo, &extra from clin.dm a",
            "select * from clin.dm a order by a.typo, &ord.",
            "select * from clin.dm a group by a.typo, &grp",
            "select * from clin.dm a where a.x in (select b.typo from clin.dm b) and &p",
            "select * from clin.dm(keep=typo), &lib..x",
            "select * from clin.dm(where=(x='BAD')) a, &extra",
        ] {
            assert_eq!(checked(&format!("proc sql; {query}; quit;")), [""; 0], "{query}");
        }
    }

    #[test]
    fn skips_the_names_that_a_macro_call_is_attached_to() {
        for query in [
            "select dm.bad%suffix from clin.dm",
            "select %prefix()dm.bad from clin.dm",
            "create table %prefix()dm.adxx as select * from clin.adxx dm",
            "create table %prefix() dm.adxx as select * from clin.adxx dm",
            "insert into %prefix()dm.adxx select * from clin.adxx dm",
            "update clin.dm a set a.typo%suffix=1",
            "update clin.dm a set %prefix()a.typo=1",
        ] {
            assert_eq!(checked(&format!("proc sql; {query}; quit;")), [""; 0], "{query}");
        }
    }

    #[test]
    fn checks_the_clauses_beside_those_that_hold_macro_code() {
        for (query, expected) in [
            ("select a.typo from clin.dm a order by &ord", vec!["typo"]),
            ("select &x, a.gone from clin.dm a where a.dtype='BAD'", vec!["dtype", "BAD"]),
            ("select a.typo from clin.dm a, &lib..x", vec!["typo"]),
            ("select * from (select b.typo from clin.dm b where b.x=&p) s", vec!["typo"]),
            ("select * from clin.dm a where &p union select b.typo from clin.dm b", vec!["typo"]),
            ("select * from clin.dm a join clin.dm(keep=k) b on a.x=&p join &lib..c on a.typo=1", vec!["typo"]),
        ] {
            assert_eq!(checked(&format!("proc sql; {query}; quit;")), expected, "{query}");
        }
        let known = "%let lib=clin; proc sql; select * from &lib..dm(keep=typo); quit;";
        assert_eq!(checked(known), ["typo"]);
    }

    /// Returns the `libref.member.column` names that the rules check in a query.
    fn columns(query: &str) -> Vec<String> {
        let program = read(&format!("proc sql; {query}; quit;"));
        let name = |c: super::Column| format!("{}.{}.{}", c.table.libref, c.table.member, c.name.text);
        program.columns.into_iter().map(name).collect()
    }

    #[test]
    fn leaves_an_alias_that_macro_code_writes_or_completes_unknown() {
        for alias in
            ["as a%str(_source)", "a%str(_source)", "as %prefix()a", "%prefix()a", "as a&n", "a&n", "a%&n", "as a%&n"]
        {
            let query = format!("select a.bad from clin.dm {alias}, work.scratch as a");
            assert_eq!(columns(&query), ["work.scratch.bad"], "{query}");
        }
        for alias in ["as &alias", "&alias", "as %name()"] {
            let query = format!("select dm.bad from clin.dm {alias}, work.dm");
            let expected: &[&str] = if alias.starts_with("as") { &["work.dm.bad"] } else { &[] };
            assert_eq!(columns(&query), expected, "{query}");
        }
        for clause in ["&clause", "%&clause"] {
            assert_eq!(columns(&format!("select dm.bad from clin.dm {clause}")), ["clin.dm.bad"], "{clause}");
        }
    }

    #[test]
    fn takes_double_quoted_macro_code_as_macro_code() {
        assert_eq!(columns("select a.bad, \"&extra\" as flag from clin.dm a"), [""; 0]);
        assert_eq!(columns("select a.bad, \"%extra\" as flag from clin.dm a"), [""; 0]);
        assert_eq!(columns("select a.bad, '&extra' as flag from clin.dm a"), ["clin.dm.bad"]);
    }

    #[test]
    fn ends_a_select_item_at_into() {
        for item in ["'BAD' as paramcd", "1, a.paramcd='BAD'"] {
            let program = read(&format!("proc sql; select {item} into :code from clin.dm a; quit;"));
            assert_eq!(program.constants.len(), 1, "{item}");
        }
    }

    /// Returns the values of the constants that the rules check in a query.
    fn values(query: &str) -> Vec<String> {
        let program = read(&format!("proc sql; {query}; quit;"));
        program.constants.into_iter().map(|constant| constant.value).collect()
    }

    #[test]
    fn checks_a_comparison_that_is_a_select_item() {
        for query in [
            "select a.flag='BAD' as invalid from clin.dm a",
            "select distinct a.flag='BAD' as x from clin.dm a",
            "select unique a.flag='BAD' as x from clin.dm a",
            "select a.id, a.flag='BAD' as y from clin.dm a",
            "select a.flag='BAD' from clin.dm a",
            "select a.flag='BAD' into :m from clin.dm a",
            "select 'BAD'=a.flag as x from clin.dm a",
            "select a.flag in ('BAD') as x from clin.dm a",
        ] {
            assert_eq!(values(query), ["BAD"], "{query}");
        }
        let program = read("proc sql; select a.flag='BAD' as invalid from clin.dm a; quit;");
        assert_eq!(program.constants[0].variable, "flag");
        assert_eq!(program.constants[0].start, 24);
    }

    #[test]
    fn leaves_out_a_select_item_that_selects_records_to_remove() {
        for query in ["select a.flag ne 'BAD' as x from clin.dm a", "select not (a.flag='BAD') as x from clin.dm a"] {
            assert_eq!(values(query), [""; 0], "{query}");
        }
    }

    #[test]
    fn takes_a_constant_after_unique_as_after_distinct() {
        for word in ["distinct", "unique"] {
            let program = read(&format!("proc sql; select {word} 'a' as v from lib.t; quit;"));
            assert_eq!(program.constants.len(), 1, "{word}");
        }
    }

    #[test]
    fn takes_a_data_set_option_after_a_table_name_as_no_comparison() {
        for query in [
            "create table adxx(label='Analysis Dataset') as select label from clin.dm",
            "create table &lib..adxx(label='x') as select * from clin.dm",
            "create view v(label='x') as select * from clin.dm",
            "create table t like clin.dm(label='x')",
            "select * from clin.dm(label='Demographics')",
            "select * from clin.dm(compress='YES')",
            "select * from clin.dm (type='DATA' label='x') a",
            "select * from clin.dm(dbtype=(flag='char(5)'))",
            "select * from clin.dm a, clin.ae(label='x')",
            "select * from clin.dm a join clin.ae(label='x') b on a.x=b.x",
            "insert into adxx(label='x') select * from clin.dm",
            "update adxx(label='x') set y=z",
            "delete from adxx(label='x')",
            "alter table adxx(label='x') add y num",
            "create table adxx%sfx(label='x') as select * from clin.dm",
            "create table adxx%sfx()(label='x') as select * from clin.dm",
            "create table adxx%sfx%more (label='x') as select * from clin.dm",
            "select * from (clin.dm(label='x') a join clin.ae b on a.x=b.x)",
        ] {
            assert_eq!(values(query), [""; 0], "{query}");
        }
    }

    #[test]
    fn checks_the_where_option_and_the_parentheses_that_hold_no_options() {
        for query in [
            "select * from clin.dm(label='x' where=(flag='BAD'))",
            "create table adxx(where=(flag='BAD') label='x') as select * from clin.dm",
            "select sum(flag='BAD') from clin.dm",
            "select * from clin.dm where (label='BAD')",
            "create table t (y num, constraint c check (flag='BAD'))",
            "select * from clin.dm where x in (select y from clin.ae(label='x') where flag='BAD')",
        ] {
            assert_eq!(values(query), ["BAD"], "{query}");
        }
    }

    #[test]
    fn skips_the_queries_inside_a_from_clause_that_holds_macro_code() {
        for query in [
            "select s.renamed from (select a.renamed from adam.adx(rename=(flag=renamed)) as a) as s, \
             work.extra as &extra_alias",
            "select * from (select b.typo from clin.dm(keep=k) b where b.x='BAD') s, &extra",
        ] {
            assert_eq!(checked(&format!("proc sql; {query}; quit;")), [""; 0], "{query}");
        }
    }

    #[test]
    fn checks_the_on_condition_of_a_from_clause_that_holds_macro_code() {
        let query = "select * from clin.dm a join &lib..c c on a.x in (select b.typo from clin.ae b)";
        assert_eq!(columns(query), ["clin.dm.x", "clin.ae.typo"]);
    }

    #[test]
    fn leaves_the_columns_that_a_rename_option_renames_unchecked() {
        for query in [
            "select a.renamed from adam.adx(rename=(flag=renamed)) as a",
            "select a.flag from adam.adx(rename=(flag=renamed)) as a",
            "select adx.renamed from adam.adx(rename=(flag=renamed))",
            "select a.renamed from adam.adx(rename=(&old=renamed)) a",
            "select a.renamed from adam.adx(rename=(x1-x3=y1-y3)) a",
            "select * from clin.dm a where exists (select a.z from adam.adx(rename=(&o=n)) a)",
        ] {
            assert_eq!(columns(query), [""; 0], "{query}");
        }
        let query = "select a.renamed, a.other from adam.adx(rename=(flag=renamed)) a";
        assert_eq!(columns(query), ["adam.adx.other"]);
    }

    #[test]
    fn skips_an_update_insert_or_alter_statement_that_holds_macro_code() {
        for query in [
            "update adxx set id = case when &neg (flag='BAD') then 'Y' end",
            "update clin.dm a set a.typo='x' where a.dtype=&v",
            "insert into adxx set flag=case when &neg (flag='BAD') then 'Y' end",
            "insert into adxx set flag=case when flag='BAD' then &y end",
            "insert into adxx select a.typo from clin.dm(keep=gone) a where &p",
            "alter table adxx add check (&neg (flag='BAD'))",
        ] {
            assert_eq!(checked(&format!("proc sql; {query}; quit;")), [""; 0], "{query}");
        }
        let program = read("proc sql; insert into adxx select a.x from clin.dm a where &p; quit;");
        assert_eq!(program.reads.len(), 1);
    }

    #[test]
    fn checks_a_statement_whose_table_name_a_known_let_completes() {
        for (query, expected) in [
            ("update &lib..dm set x=1 where flag='BAD'", "BAD"),
            ("insert into &lib..dm select a.typo from clin.dm a", "typo"),
            ("alter table &lib..dm add check (flag='BAD')", "BAD"),
            ("insert into work.t select a.typo from &lib..dm a", "typo"),
        ] {
            assert_eq!(checked(&format!("%let lib=clin; proc sql; {query}; quit;")), [expected], "{query}");
        }
    }
}
