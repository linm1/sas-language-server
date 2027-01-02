//! The signatures of `data/functions/signatures.json`, which are the functions that `builtins::FUNCTIONS` lacks. They
//! have no description, and a function whose parameters are not known has its name only.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;

#[derive(Deserialize)]
struct Table {
    #[serde(borrow)]
    functions: BTreeMap<&'static str, &'static str>,
}

/// The signatures, such as `ROUNDZ(argument <, rounding-unit>)` or `AVG`, by the lower-case names of the functions.
pub static SIGNATURES: LazyLock<BTreeMap<&'static str, &'static str>> = LazyLock::new(|| {
    serde_json::from_str::<Table>(include_str!("../data/functions/signatures.json"))
        .expect("the signatures are valid JSON")
        .functions
});

/// Returns the signature of a function, ignoring letter case.
pub fn signature(name: &str) -> Option<&'static str> {
    SIGNATURES.get(name.to_ascii_lowercase().as_str()).copied()
}

/// Returns the parameters of a signature, and `None` for a name without parentheses.
pub fn parameters(signature: &str) -> Option<Vec<String>> {
    let (_, list) = signature.strip_suffix(')')?.split_once('(')?;
    let names = list.split(',').map(|name| name.trim_matches([' ', '<', '>'])).filter(|name| !name.is_empty());
    Some(names.map(str::to_string).collect())
}
