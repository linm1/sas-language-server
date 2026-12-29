//! The table aliases of the queries of PROC SQL, and the names that the text does not resolve.

use std::collections::{HashMap, HashSet};

use super::sql::Block;
use super::{Constant, Table};

/// The names that the `RENAME=` options of one table hide or give.
#[derive(Default)]
pub(super) struct Renames {
    /// The old and new names.
    pub(super) names: Vec<String>,
    /// True when the `RENAME=` does not show its names.
    pub(super) hidden: bool,
}

/// What the aliases of one query stand for.
#[derive(Default)]
pub(super) struct Aliases {
    /// The table of each alias, or none for a subquery, an alias that is bound twice or a table whose names are hidden.
    pub(super) bound: HashMap<String, Option<Table>>,
    /// The bytes at which the table names of FROM and JOIN start.
    pub(super) places: Vec<usize>,
    /// The new names of the `RENAME=` options of the tables.
    pub(super) new_names: Vec<String>,
    /// True when a `RENAME=` of the tables does not show its new names.
    pub(super) hides_names: bool,
    /// True when FROM holds tables in parentheses, whose aliases are not resolved.
    pub(super) opaque: bool,
    /// True when the tables of FROM are not all read, so an alias that is not bound here can be one of them.
    pub(super) partial: bool,
    /// The old and new names of the `RENAME=` options of each alias.
    renamed: HashMap<String, Vec<String>>,
    /// The aliases whose `RENAME=` does not show its names.
    hidden: HashSet<String>,
}

impl Aliases {
    pub(super) fn bind(&mut self, alias: &str, table: Option<Table>, renames: &Renames) {
        self.renamed.entry(alias.to_string()).or_default().extend_from_slice(&renames.names);
        if renames.hidden {
            self.hidden.insert(alias.to_string());
        }
        self.bound
            .entry(alias.to_string())
            .and_modify(|known| {
                if *known != table {
                    *known = None;
                }
            })
            .or_insert(table);
    }

    /// Returns the table of an alias, when the text shows it.
    pub(super) fn table(&self, alias: &str) -> Option<&Table> {
        self.bound.get(alias)?.as_ref()
    }

    /// Returns true when a `RENAME=` of the table of an alias renames a column, or can rename it.
    pub(super) fn renames(&self, alias: &str, column: &str) -> bool {
        self.hidden.contains(alias) || self.renamed.get(alias).is_some_and(|names| names.iter().any(|n| n == column))
    }
}

/// What the text shows of an alias.
pub(super) enum Scope<'a> {
    /// The query or an outer one binds the alias.
    Found(&'a Aliases),
    /// The alias can stand for a table in parentheses.
    Unresolved,
    /// The alias can stand for a table of FROM that is not read.
    Unread,
    /// No query binds the alias.
    Unbound,
}

/// Looks an alias up in a query and in the queries around it.
pub(super) fn resolve<'a>(alias: &str, index: usize, blocks: &[Block], aliases: &'a [Aliases]) -> Scope<'a> {
    let mut query = Some(index);
    while let Some(current) = query {
        let names = &aliases[current];
        if names.opaque {
            return Scope::Unresolved;
        }
        if names.bound.contains_key(alias) {
            return Scope::Found(names);
        }
        if names.partial {
            return Scope::Unread;
        }
        query = blocks[current].parent;
    }
    Scope::Unbound
}

/// Returns true when `RENAME=` gives the name, or can give it, in a query, in one around it or in one inside it. The
/// names of a subquery can pass to the query around it.
fn is_renamed(name: &str, index: usize, blocks: &[Block], aliases: &[Aliases]) -> bool {
    let around = |from: usize| std::iter::successors(Some(from), |&current| blocks[current].parent);
    let inside = (0..blocks.len()).filter(|&other| around(other).any(|current| current == index));
    around(index)
        .chain(inside)
        .any(|query| aliases[query].hides_names || aliases[query].new_names.iter().any(|new| new == name))
}

/// Leaves the constants of a statement unchecked when their variable is a name that the text does not resolve, or a
/// name that `RENAME=` changes.
pub(super) fn unchecked_constants(constants: &mut [Constant], blocks: &[Block], aliases: &[Aliases]) {
    let queries: HashMap<usize, usize> = blocks
        .iter()
        .enumerate()
        .flat_map(|(index, block)| block.tokens.iter().map(move |token| (token.start, index)))
        .collect();
    for constant in constants {
        let Some(&index) = queries.get(&constant.variable_start) else { continue };
        constant.unchecked = match &constant.qualifier {
            Some(alias) => match resolve(alias, index, blocks, aliases) {
                // An alias without a table can be that of a subquery, which passes the names of its tables on.
                Scope::Found(names) => {
                    names.renames(alias, &constant.variable)
                        || names.table(alias).is_none() && is_renamed(&constant.variable, index, blocks, aliases)
                }
                Scope::Unresolved => true,
                // The alias can stand for a table that `RENAME=` gives the name.
                Scope::Unread | Scope::Unbound => is_renamed(&constant.variable, index, blocks, aliases),
            },
            None => is_renamed(&constant.variable, index, blocks, aliases),
        };
    }
}
