//! The specdata folder of a dataset, and the checks of its internal consistency.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use super::json::{Value, repr_text};
use super::program::is_space;

/// The largest schema number of a specdata folder that is understood.
const SCHEMA: f64 = 1.0;

/// The files of a specdata folder. A file that does not exist is nothing.
pub struct Spec {
    pub variables: Option<Value>,
    pub windows: Option<Value>,
    pub params: Option<Value>,
    pub rules: Option<Value>,
    pub aliases: Option<Value>,
}

/// Reads a file of a specdata folder. A file that does not exist is nothing.
pub type Read<'a> = dyn Fn(&Path) -> Result<Option<Vec<u8>>, String> + 'a;

/// The row numbers of the windows of each group, with their bounds.
type Groups<'a> = Vec<(String, Vec<(f64, f64, &'a Value)>)>;

/// Reads a file of the disk. A file that does not exist is nothing.
pub fn read_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    // A FIFO or a device can block a read without end.
    if fs::metadata(path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(format!("OSError: {}: not a regular file", path.display()));
    }
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(None),
        Err(error) => Err(format!("OSError: {}: {error}", path.display())),
    }
}

/// Loads a specdata folder through a reader of files. The error is the lines that say why it cannot be used.
pub fn load(folder: &Path, read: &Read) -> Result<Spec, Vec<String>> {
    let parse = |name: &str| -> Result<Option<Value>, Vec<String>> {
        let unusable = |error: String| vec![format!("SPEC or input unusable: {error}")];
        let Some(bytes) = read(&folder.join(format!("{name}.json"))).map_err(unusable)? else { return Ok(None) };
        serde_json::from_slice(&bytes).map(Some).map_err(|error| unusable(format!("ValueError: {name}.json: {error}")))
    };
    if let Some(info) = parse("specdata")?
        && !matches!(info.get("schema"), Some(schema @ Value::Number(_)) if schema.number() == Ok(SCHEMA))
    {
        let shown = info.get("schema").map_or_else(|| "None".to_string(), Value::repr);
        return Err(vec![format!("SPEC specdata.json: unknown schema {shown}")]);
    }
    Ok(Spec {
        variables: parse("variables")?,
        windows: parse("windows")?,
        params: parse("params")?,
        rules: parse("rules")?,
        aliases: parse("aliases")?,
    })
}

pub fn sas_type(kind: &Value) -> Option<&'static str> {
    match kind {
        Value::Text(kind) if kind == "text" => Some("char"),
        Value::Text(kind) if kind == "integer" || kind == "float" => Some("num"),
        _ => None,
    }
}

/// Returns the items of an optional file.
pub fn items(file: &Option<Value>) -> Result<&[Value], String> {
    file.as_ref().map_or(Ok(&[]), Value::list)
}

/// Returns the member of aliases.json with a name, which is empty when it does not exist.
pub fn alias<'a>(spec: &'a Spec, name: &str) -> Option<&'a Value> {
    spec.aliases.as_ref().and_then(|aliases| aliases.get(name))
}

/// Returns the error lines of the internal consistency of the spec data.
pub fn check(spec: &Spec) -> Result<Vec<String>, String> {
    let variables = match &spec.variables {
        Some(variables) if variables.truthy() => variables.list()?,
        _ => return Ok(vec!["SPEC variables.json is missing or empty".to_string()]),
    };
    let mut errors = Vec::new();
    for (index, item) in variables.iter().enumerate() {
        let (order, position) = (item.member("order")?, index + 1);
        if order.number().ok() != Some(position as f64) {
            errors.push(format!("SPEC row {}: order {order}, expected {position}", item.member("row")?));
        }
        let kind = item.member("type")?;
        if sas_type(kind).is_none() {
            errors.push(format!("SPEC row {}: unknown type {}", item.member("row")?, kind.repr()));
        }
    }
    for (file, key) in [(variables, "name"), (items(&spec.params)?, "paramcd")] {
        let mut seen = HashSet::new();
        for item in file {
            let value = item.member(key)?;
            // SAS names do not differ by case.
            let same = if key == "name" { value.key().to_uppercase() } else { value.key() };
            if !seen.insert(same) {
                errors.push(format!("SPEC row {}: duplicate {key} {value}", item.member("row")?));
            }
        }
    }
    check_windows(spec, &mut errors)?;
    let aliases = alias(spec, "param_group");
    for item in items(&spec.params)? {
        let code = item.member("paramcd")?;
        // The names of a JSON object are strings, so a number matches none of them.
        if code.text().ok().and_then(|code| aliases?.get(code)).is_none() {
            errors.push(format!("SPEC row {}: no param_group alias for {code}", item.member("row")?));
        }
    }
    for item in items(&spec.rules)? {
        let row = item.get("row").is_some_and(Value::truthy);
        let text = match item.get("text") {
            Some(text) => !text.text()?.trim_matches(is_space).is_empty(),
            None => false,
        };
        let count = item.get("count").map_or(Ok(1.0), Value::number)?;
        if !row || !text || count < 1.0 {
            errors.push(format!("SPEC rule needs row, text and count >= 1: {}", item.repr()));
        }
    }
    Ok(errors)
}

/// The number of a visit name of the form `Week N`.
fn week(visit: &str) -> Option<f64> {
    let number = visit.strip_prefix("Week ")?;
    let digits = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| number.parse().ok()).flatten()
}

fn check_windows(spec: &Spec, errors: &mut Vec<String>) -> Result<(), String> {
    let aliases = alias(spec, "groups");
    let mut groups: Groups = Vec::new();
    for item in items(&spec.windows)? {
        let row = item.member("row")?;
        let value = item.member("group")?;
        let group = value.to_string();
        if value.text().ok().and_then(|group| aliases?.get(group)).is_none() {
            errors.push(format!("SPEC row {row}: no group alias for {}", repr_text(&group)));
        }
        let visit = item.member("avisit")?.text()?;
        let code = item.member("avisitn")?;
        if week(visit).is_none_or(|week| code.number().ok() != Some(10000.0 + 10.0 * week)) {
            errors.push(format!("SPEC row {row}: AVISITN {code} is not 10000+10*week of {}", repr_text(visit)));
        }
        let (target, low, high) = (item.member("target")?, item.member("lo")?, item.member("hi")?);
        let (from, to) = (low.number()?, high.number()?);
        if !(from <= target.number()? && target.number()? <= to) {
            errors.push(format!("SPEC row {row}: target {target} outside {low}-{high}"));
        }
        match groups.iter_mut().find(|(name, _)| *name == group) {
            Some((_, windows)) => windows.push((from, to, row)),
            None => groups.push((group, vec![(from, to, row)])),
        }
    }
    for (_, mut windows) in groups {
        windows.sort_by(|left, right| left.0.total_cmp(&right.0));
        for pair in windows.windows(2) {
            let (before, after) = (pair[0], pair[1]);
            if after.0 != before.1 + 1.0 {
                let kind = if after.0 <= before.1 { "overlap" } else { "gap" };
                errors.push(format!("SPEC row {}: window {kind} after row {}", after.2, before.2));
            }
        }
    }
    Ok(())
}
