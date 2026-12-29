//! SAS031, a numeric value that PROC SQL compares as text with an identifier.

use std::collections::{HashMap, HashSet};

use super::lex::Token;
use super::{Kind, Step, call, closing, data_set, finding, sources, split};
use crate::diagnostics::Finding;
use crate::document::Document;

/// The words that end an ON or WHERE condition when they are outside its parentheses.
const CLAUSE_ENDS: [&str; 16] = [
    "where",
    "group",
    "order",
    "having",
    "on",
    "inner",
    "full",
    "join",
    "cross",
    "natural",
    "union",
    "except",
    "intersect",
    "select",
    "left",
    "right",
];

/// The functions that remove the blanks of a number that PUT writes.
const TRIMS: [&str; 4] = ["strip", "left", "compress", "cats"];

/// The column name without the name of its table.
fn column(word: &str) -> &str {
    word.rsplit('.').next().unwrap_or(word)
}

/// Returns the one column that the tokens are, possibly inside functions that keep its value.
pub(super) fn plain(tokens: &[Token]) -> Option<&str> {
    if let [token] = tokens {
        let word = token.text.as_str();
        return word.starts_with(|c: char| c.is_alphabetic() || c == '_').then_some(word);
    }
    let (name, arguments) = call(tokens)?;
    let keeps = matches!(name, "strip" | "trim" | "left" | "compress" | "cats" | "upcase");
    (keeps && arguments.len() == 1).then(|| plain(arguments[0])).flatten()
}

/// Returns the column that the tokens write as text with a BEST format without blanks.
fn rendered(tokens: &[Token], trimmed: bool) -> Option<&str> {
    let (name, arguments) = call(tokens)?;
    if name == "put" && arguments.len() == 2 {
        let format = arguments[1].first()?.text.as_str();
        let left = arguments[1].iter().any(|token| token.text == "l");
        let width = format.strip_prefix("best")?;
        let best = width.trim_end_matches('.').bytes().all(|byte| byte.is_ascii_digit());
        return (best && (trimmed || left)).then(|| plain(arguments[0])).flatten();
    }
    if arguments.len() != 1 || !(TRIMS.contains(&name) || matches!(name, "trim" | "upcase")) {
        return None;
    }
    rendered(arguments[0], trimmed || TRIMS.contains(&name))
}

/// The columns of each data set that the program builds with PUT or INPUT, which are not raw identifiers.
#[derive(Default)]
pub(super) struct Converted(HashMap<String, HashSet<String>>);

fn converts(tokens: &[Token]) -> bool {
    tokens.windows(2).any(|pair| matches!(pair[0].text.as_str(), "put" | "input") && pair[1].text == "(")
}

/// Returns the parentheses of each subquery that is not inside another one.
fn subqueries(tokens: &[Token]) -> Vec<(usize, usize)> {
    let (mut found, mut at) = (Vec::new(), 0);
    while at + 1 < tokens.len() {
        if tokens[at].text == "(" && tokens[at + 1].text == "select" {
            let close = closing(tokens, at);
            found.push((at, close));
            at = close;
        }
        at += 1;
    }
    found
}

/// Returns the converted columns that the items of a query and of its subqueries name with AS.
fn named(tokens: &[Token]) -> Vec<String> {
    let mut found: Vec<String> = split(tokens, &[",", "from", "select"])
        .into_iter()
        .filter_map(|item| match item {
            [rest @ .., keyword, name] if keyword.text == "as" && converts(rest) => {
                let subquery = rest.first().is_some_and(|token| token.text == "(")
                    && rest.get(1).is_some_and(|token| token.text == "select");
                (!subquery).then(|| name.text.clone())
            }
            _ => None,
        })
        .collect();
    for (open, close) in subqueries(tokens) {
        found.extend(named(&tokens[open + 1..close]));
    }
    found
}

/// Returns the data sets that a query reads and the data set of each of their aliases.
fn tables(tokens: &[Token]) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let mut reading = false;
    for (index, token) in tokens.iter().enumerate() {
        match token.text.as_str() {
            "from" | "join" => reading = true,
            "," if reading => {}
            "on" | "where" | "group" | "order" | "select" => reading = false,
            _ => continue,
        }
        if !reading {
            continue;
        }
        let Some(name) = tokens.get(index + 1).and_then(|next| data_set(&next.text)) else { continue };
        let skip = usize::from(tokens.get(index + 2).is_some_and(|next| next.text == "as"));
        if let Some(alias) = tokens.get(index + 2 + skip) {
            found.insert(alias.text.clone(), name.clone());
        }
        found.insert(name.clone(), name);
    }
    found
}

impl Converted {
    fn union<'a>(&self, names: impl Iterator<Item = &'a String>) -> HashSet<String> {
        names.filter_map(|name| self.0.get(name)).flatten().cloned().collect()
    }

    /// Returns the alias and the converted columns of each query that a query reads as a table.
    fn views(&self, tokens: &[Token]) -> Vec<(String, HashSet<String>)> {
        let mut found = Vec::new();
        for (open, close) in subqueries(tokens) {
            let inner = &tokens[open + 1..close];
            if open > 0 && matches!(tokens[open - 1].text.as_str(), "from" | "join" | ",") {
                let mut columns = self.union(tables(inner).values());
                columns.extend(named(inner));
                let skip = usize::from(tokens.get(close + 1).is_some_and(|token| token.text == "as"));
                let alias = tokens.get(close + 1 + skip).map_or_else(String::new, |token| token.text.clone());
                found.push((alias, columns));
            }
            found.extend(self.views(inner));
        }
        found
    }

    /// Returns true when the column of a query is converted in the table or the query that it names. An alias of the
    /// SELECT list is not a column of a table.
    fn contains(&self, query: &[Token], name: &str) -> bool {
        let (tables, views) = (tables(query), self.views(query));
        match name.rsplit_once('.') {
            Some((alias, column)) => match views.iter().find(|(view, _)| view == alias) {
                Some((_, columns)) => columns.contains(column),
                None => {
                    let table = tables.get(alias).map_or(alias, String::as_str);
                    self.0.get(table).is_some_and(|columns| columns.contains(column))
                }
            },
            None => self.union(tables.values()).contains(name) || views.iter().any(|(_, c)| c.contains(name)),
        }
    }

    /// Records the columns of the data sets that a step writes.
    pub(super) fn follow(&mut self, step: &Step) {
        match step.kind {
            Kind::Sql => {
                for statement in &step.statements {
                    let tokens = &statement.tokens;
                    if statement.word(0) == "create"
                        && let Some(name) = data_set(statement.word(2))
                    {
                        let mut columns = self.union(tables(tokens).values());
                        columns.extend(named(tokens));
                        self.0.insert(name, columns);
                    }
                }
            }
            Kind::Data => self.data(step),
            Kind::Sort => {
                let header = &step.statements[0].tokens;
                let option = |name: &str| {
                    let at = header.windows(2).position(|pair| pair[0].text == name && pair[1].text == "=")?;
                    header.get(at + 2).and_then(|token| data_set(&token.text))
                };
                if let (Some(input), Some(output)) = (option("data"), option("out")) {
                    let columns = self.union([input].iter());
                    self.0.insert(output, columns);
                }
            }
            Kind::Proc => {}
        }
    }

    fn data(&mut self, step: &Step) {
        let reads = step.statements.iter().filter(|s| matches!(s.word(0), "set" | "merge" | "update"));
        let read: Vec<String> = reads.flat_map(|s| sources(&s.tokens)).filter_map(data_set).collect();
        let mut columns = self.union(read.iter());
        // The number of open DO and SELECT blocks, in which an assignment runs under a condition.
        let mut depth = 0usize;
        for statement in &step.statements[1..] {
            let tokens = &statement.tokens;
            let conditional = depth > 0 || matches!(statement.word(0), "when" | "otherwise");
            if tokens.iter().any(|token| token.text == "do") || statement.word(0) == "select" {
                depth += 1;
            } else if statement.word(0) == "end" {
                depth = depth.saturating_sub(1);
            }
            for (index, pair) in tokens.windows(2).enumerate() {
                if pair[1].text != "=" || index > 0 && !matches!(tokens[index - 1].text.as_str(), "then" | "else") {
                    continue;
                }
                let value = &tokens[index + 2..];
                if converts(value) || plain(value).is_some_and(|source| columns.contains(source)) {
                    columns.insert(pair[0].text.clone());
                } else if index == 0 && !conditional {
                    columns.remove(&pair[0].text);
                }
            }
        }
        let header = &step.statements[0].tokens;
        for name in super::ties::output_names(header) {
            self.0.insert(name, columns.clone());
        }
    }
}

pub(super) fn check(document: &Document, step: &Step, converted: &mut Converted, found: &mut Vec<Finding>) {
    for statement in &step.statements {
        let tokens = &statement.tokens;
        for (start, token) in tokens.iter().enumerate() {
            if !matches!(token.text.as_str(), "on" | "where") {
                continue;
            }
            let condition = &tokens[start + 1..];
            let mut depth = 0i32;
            let end = condition.iter().enumerate().find(|(index, token)| {
                match token.text.as_str() {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    _ => {}
                }
                // LEFT and RIGHT are also functions.
                let function = matches!(token.text.as_str(), "left" | "right")
                    && condition.get(index + 1).is_some_and(|next| next.text == "(");
                depth < 0 || depth == 0 && !function && CLAUSE_ENDS.contains(&token.text.as_str())
            });
            let condition = &condition[..end.map_or(condition.len(), |(index, _)| index)];
            walk(document, condition, &[], &|name| converted.contains(tokens, name), found);
        }
        // Later statements of the step see the table that this one creates.
        if statement.word(0) == "create"
            && let Some(name) = data_set(statement.word(2))
        {
            let mut columns = converted.union(self::tables(tokens).values());
            columns.extend(named(tokens));
            converted.0.insert(name, columns);
        }
    }
}

/// Returns the parts of a conjunction, with the parentheses and the nested conjunctions opened.
fn conjuncts<'a>(tokens: &'a [Token], parts: &mut Vec<&'a [Token]>) {
    if split(tokens, &["or", "|"]).len() == 1 {
        let pieces = split_and(tokens);
        if pieces.len() > 1 {
            pieces.into_iter().for_each(|piece| conjuncts(piece, parts));
            return;
        }
        if tokens.first().is_some_and(|token| token.text == "(") && closing(tokens, 0) == tokens.len() - 1 {
            conjuncts(&tokens[1..tokens.len() - 1], parts);
            return;
        }
    }
    parts.push(tokens);
}

/// Splits tokens at each AND outside parentheses, except the AND of BETWEEN.
fn split_and(tokens: &[Token]) -> Vec<&[Token]> {
    let (mut parts, mut start, mut depth, mut between) = (Vec::new(), 0, 0i32, false);
    for (index, token) in tokens.iter().enumerate() {
        match token.text.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            "between" if depth == 0 => between = true,
            "and" | "&" if depth == 0 && between => between = false,
            "and" | "&" if depth == 0 => {
                parts.push(&tokens[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&tokens[start..]);
    parts
}

/// Returns the two sides of an equality.
fn equality(tokens: &[Token]) -> Option<(&[Token], &[Token])> {
    match split(tokens, &["=", "eq"]).as_slice() {
        [left, right] => Some((left, right)),
        _ => None,
    }
}

/// Returns the text of a quoted string that the tokens are.
fn quoted(tokens: &[Token]) -> Option<&str> {
    match tokens {
        [token] if token.text.starts_with(['\'', '"']) => token.text.get(1..token.text.len() - 1),
        _ => None,
    }
}

/// Returns a column and the text that an equality requires it to have.
fn discriminator(tokens: &[Token]) -> Option<(&str, &str)> {
    let (left, right) = equality(tokens)?;
    let (name, value) = match (quoted(left), quoted(right)) {
        (None, Some(value)) => (left, value),
        (Some(value), None) => (right, value),
        _ => return None,
    };
    Some((plain(name)?, value))
}

/// Looks for the comparison in a condition whose enclosing conjunctions require the given texts.
fn walk<'a>(
    document: &Document,
    condition: &'a [Token],
    outer: &[(&'a str, &'a str)],
    converted: &dyn Fn(&str) -> bool,
    found: &mut Vec<Finding>,
) {
    let mut parts = Vec::new();
    conjuncts(condition, &mut parts);
    let mut required = outer.to_vec();
    required.extend(parts.iter().filter_map(|part| discriminator(part)));
    for part in parts {
        let alternatives = split(part, &["or", "|"]);
        if alternatives.len() > 1 {
            for alternative in alternatives {
                walk(document, alternative, &required, converted, found);
            }
            continue;
        }
        let Some((left, right)) = equality(part) else { continue };
        let sides = rendered(left, false).zip(plain(right)).or_else(|| rendered(right, false).zip(plain(left)));
        let Some((number, text)) = sides else { continue };
        let named = required
            .iter()
            .any(|(name, value)| value.trim().eq_ignore_ascii_case(column(number)) && *name != number && *name != text);
        if named && !converted(text) {
            found.push(finding(
                document,
                &part[0],
                "SAS031",
                format!("{number} is written with BEST and compared as text with {text}"),
                "Convert the identifier with INPUT once, and compare the numbers with a check for missing values.",
            ));
        }
    }
}
