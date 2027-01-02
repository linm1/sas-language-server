//! The procedures of `data/procedures/options.json` and the options of their PROC statements.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

/// The number of letters from which the start of an option name stands for the option.
const SHORTEST_PREFIX: usize = 3;

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/procedures/options.json")).expect("the option table is valid JSON")
});

#[derive(Deserialize)]
struct Table {
    #[serde(borrow)]
    procedures: HashMap<&'static str, Procedure>,
}

/// A procedure of the option table.
#[derive(Deserialize)]
pub struct Procedure {
    /// True when the options were compared with the SAS 9.4 documentation, so that an unknown name can be reported.
    pub reviewed: bool,
    /// The options and aliases of the PROC statement in lower case and in alphabetical order.
    #[serde(borrow)]
    options: Vec<&'static str>,
}

impl Procedure {
    /// Returns true when the PROC statement has an option or alias with a name or with a name that starts with it,
    /// ignoring letter case. A start has at least three letters.
    pub fn has_option(&self, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        // The first option that does not come before the name is the name or starts with it when any option does.
        let at = self.options.partition_point(|option| *option < name.as_str());
        self.options
            .get(at)
            .is_some_and(|option| *option == name || name.len() >= SHORTEST_PREFIX && option.starts_with(&name))
    }
}

/// Returns the procedure with a name, ignoring letter case.
pub fn find(name: &str) -> Option<&'static Procedure> {
    TABLE.procedures.get(name.to_ascii_lowercase().as_str())
}
