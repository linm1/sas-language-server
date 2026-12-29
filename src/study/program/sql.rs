//! The queries of PROC SQL, their table aliases, their `alias.column` names and the constants of their select lists.

use std::collections::HashMap;

use super::macro_code::{after_name, attached, skipped_clauses};
use super::{Column, Name, Parser, Read, Table, after_group, closing, identifier, is, quoted};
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

/// What the aliases of one query stand for.
#[derive(Default)]
struct Aliases {
    /// The table of each alias, or none for a subquery or an alias that is bound twice.
    bound: HashMap<String, Option<Table>>,
    /// The bytes at which the table names of FROM and JOIN start.
    places: Vec<usize>,
}

impl Aliases {
    fn bind(&mut self, alias: &str, table: Option<Table>) {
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
        self.comparisons(tokens);
        let mut blocks = Vec::new();
        query_blocks(tokens, None, &mut blocks);
        let mut aliases: Vec<Aliases> = Vec::new();
        for block in &blocks {
            let bound = self.tables_of_query(&block.tokens);
            aliases.push(bound);
        }
        // The name that a statement creates or inserts into is a table and no `alias.column`.
        if (creates_table || starts("create", "view") || starts("insert", "into"))
            && let Some(token) = tokens.get(2)
            && let Some(first) = aliases.first_mut()
        {
            first.places.push(token.start);
        }
        for (index, block) in blocks.iter().enumerate() {
            self.columns(index, block, &blocks, &aliases);
            self.selected_constants(&block.tokens);
        }
        let skipped = skipped_clauses(tokens);
        if !skipped.is_empty() {
            let kept = |byte: usize| !skipped.iter().any(|clause| clause.contains(&byte));
            self.program.columns.retain(|column| kept(column.name.start));
            self.program.constants.retain(|constant| kept(constant.start));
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
                    let (options, next) = self.options(tokens, at + 1, false);
                    at = next;
                    if let Some(table) = table.clone() {
                        self.program.reads.push(Read { table, options });
                    }
                }
                let explicit = is(tokens.get(at), "as");
                at += usize::from(explicit);
                let alias =
                    tokens.get(at).filter(|token| identifier(&token.text) && !NOT_ALIAS.contains(&token.text.as_str()));
                match (alias, &table) {
                    (Some(alias), _) => {
                        aliases.bind(&alias.text, table.clone());
                        at += 1;
                    }
                    (None, Some(found)) => aliases.bind(&found.member, table.clone()),
                    (None, None) => {}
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
                || is(block.tokens.get(place + 1), "(")
            {
                continue;
            }
            let mut query = Some(index);
            while let Some(current) = query {
                if let Some(bound) = aliases[current].bound.get(alias) {
                    if let Some(table) = bound {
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
                matches!(token.text.as_str(), "," | "format" | "from" | "informat" | "label" | "length")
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

    #[test]
    fn takes_a_constant_after_unique_as_after_distinct() {
        for word in ["distinct", "unique"] {
            let program = read(&format!("proc sql; select {word} 'a' as v from lib.t; quit;"));
            assert_eq!(program.constants.len(), 1, "{word}");
        }
    }
}
