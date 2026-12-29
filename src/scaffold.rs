//! `sas-language-server scaffold`, which prints the mechanical SAS of a dataset from its spec data.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use crate::spec::data::{self, Spec, sas_type};
use crate::spec::json::Value;

/// Returns a text as a SAS string. Single quotes keep `&` and `%` as they are.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace(['\r', '\n'], " ").replace('\'', "''"))
}

/// The largest number of bytes of a SAS name.
const NAME_BYTES: usize = 32;
/// The largest length of a character variable.
const TEXT_LENGTH: u64 = 32767;
/// The pairs of one data line of spec_var.
const PAIRS: usize = 6;

/// Returns a name of the spec that is a SAS name.
fn sas_name(name: &str) -> Result<&str, String> {
    let valid = !name.is_empty()
        && name.len() <= NAME_BYTES
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid { Ok(name) } else { Err(format!("SPEC name {name:?} is not a SAS name of at most {NAME_BYTES} bytes")) }
}

/// Returns a format as SAS writes it, such as `date9.` or `$40.` or `8.2`.
fn sas_format(format: &str) -> Result<String, String> {
    let full = if format.contains('.') { format.to_string() } else { format!("{format}.") };
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let valid = full.strip_prefix('$').unwrap_or(&full).split_once('.').is_some_and(|(name, decimals)| {
        let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        name.len() <= NAME_BYTES && (named || digits(name) && !name.is_empty() || full == "$.") && digits(decimals)
    });
    if valid { Ok(full) } else { Err(format!("SPEC format {format:?} cannot be written as SAS")) }
}

fn optional(item: &Value, name: &str) -> String {
    item.get(name).filter(|value| value.truthy()).map(Value::to_string).unwrap_or_default()
}

/// Returns the length of an item when it is a whole number. A text such as ~ASDATA comes from the data.
fn length(item: &Value) -> Option<u64> {
    match item.get("length")? {
        number @ Value::Number(_) => {
            let number = number.number().ok()?;
            (number >= 1.0 && number.fract() == 0.0).then_some(number as u64)
        }
        Value::Text(text) => text.parse().ok().filter(|length| *length > 0),
        _ => None,
    }
}

/// A variable of the spec as the code declares it.
struct Variable<'a> {
    name: &'a str,
    kind: &'static str,
}

/// Returns the ATTRIB statement with the comments on the lengths, and the variables.
fn attributes(items: &[Value]) -> Result<(String, Vec<Variable<'_>>), String> {
    let mut variables = Vec::new();
    let (mut entries, mut notes, mut unresolved) = (String::new(), String::new(), Vec::new());
    for item in items {
        let name = sas_name(item.member("name")?.text()?)?;
        let kind = item.member("type")?;
        let kind = sas_type(kind).ok_or_else(|| format!("SPEC unknown type {}", kind.repr()))?;
        variables.push(Variable { name, kind });
        let mut entry = String::new();
        match length(item) {
            Some(length) if kind == "char" && length <= TEXT_LENGTH => entry += &format!(" length=${length}"),
            Some(length) if kind == "num" && length > 8 => {
                entry += " length=8";
                notes += &format!("/* {name}: the spec gives length {length}, a number has at most 8 bytes. */\n");
            }
            Some(length) if kind == "num" && length >= 3 => entry += &format!(" length={length}"),
            Some(length) => return Err(format!("SPEC length {length} of {name} is not a SAS length")),
            None if kind == "char" => unresolved.push(name),
            None => {}
        }
        let label = optional(item, "label");
        if !label.is_empty() {
            entry += &format!(" label={}", quoted(&label));
        }
        let format = optional(item, "format");
        if !format.is_empty() {
            let format = sas_format(&format)?;
            if format.starts_with('$') != (kind == "char") {
                return Err(format!("SPEC format {format} of {name} does not fit its type"));
            }
            entry += &format!(" format={format}");
        }
        if !entry.is_empty() {
            entries += &format!("    {name}{entry}\n");
        }
    }
    let mut code = if entries.is_empty() { String::new() } else { format!("attrib\n{entries}    ;\n") };
    code += &notes;
    if !unresolved.is_empty() {
        code += &format!("/* length to resolve: {} */\n", unresolved.join(" "));
    }
    Ok((code, variables))
}

/// Returns a value that a data line of param_lk holds as it is.
fn data_value(text: &str) -> Result<&str, String> {
    // SAS ends data lines at a semicolon, and the delimiter separates the values.
    let valid = !text.is_empty() && !text.contains(['|', ';', '\r', '\n']) && text.trim() == text;
    if valid { Ok(text) } else { Err(format!("SPEC parameter value {text:?} cannot be written in data lines")) }
}

/// Returns the parameter assignments and the data step of param_lk.
fn parameters(spec: &Spec) -> Result<(String, String), String> {
    let groups = data::alias(spec, "param_group");
    let (mut code, mut rows, mut widths) = (String::new(), Vec::new(), [1, 1, 1]);
    let mut grouped = true;
    let mut unnumbered = false;
    for (index, item) in data::items(&spec.params)?.iter().enumerate() {
        let parameter = item.member("paramcd")?.to_string();
        let label = item.member("param")?.to_string();
        let otherwise = if index == 0 { "" } else { "else " };
        code += &format!("{otherwise}if PARAMCD = {} then do;\n    PARAM = {};\n", quoted(&parameter), quoted(&label));
        match item.get("paramn").filter(|number| !matches!(number, Value::Null)) {
            Some(number) => code += &format!("    PARAMN = {};\n", number.number()?),
            None => unnumbered = true,
        }
        code += "end;\n";
        match groups.and_then(|groups| groups.get(&parameter)) {
            Some(group) => {
                let group = group.to_string();
                let row = [data_value(&parameter)?, data_value(&group)?, data_value(&label)?];
                for (width, value) in widths.iter_mut().zip(row) {
                    *width = value.len().max(*width);
                }
                rows.push(row.join("|"));
            }
            None => grouped = false,
        }
    }
    if code.is_empty() {
        return Ok((code, String::new()));
    }
    if unnumbered {
        code = format!("/* params.json gives no PARAMN for every parameter. */\n{code}");
    }
    let block = if grouped {
        let [code_width, group_width, label_width] = widths;
        format!(
            "data param_lk;\ninfile datalines dlm='|';\ninput PARAMCD :${code_width}. GRP :${group_width}. PARAM \
             :${label_width}.;\ndatalines;\n{}\n;\nrun;\n",
            rows.join("\n")
        )
    } else {
        "/* param_lk is left out because aliases.json gives no param_group for every parameter. */\n".to_string()
    };
    Ok((format!("\n{code}"), block))
}

fn scaffold(spec: &Spec) -> Result<String, String> {
    let items = match &spec.variables {
        Some(variables) if variables.truthy() => variables.list()?,
        _ => return Err("SPEC variables.json is missing or empty".to_string()),
    };
    let (mut code, variables) = attributes(items)?;
    let (assignments, parameter_block) = parameters(spec)?;
    code += &assignments;
    let names: Vec<&str> = variables.iter().map(|variable| variable.name).collect();
    code += &format!("\nkeep {};\n", names.join("\n    "));
    let pairs: Vec<String> = variables.iter().map(|variable| format!("{} {}", variable.name, variable.kind)).collect();
    let lines: Vec<String> = pairs.chunks(PAIRS).map(|line| line.join(" ")).collect();
    code += &format!(
        "\ndata spec_var;\nlength NAME ${NAME_BYTES} TYPE $4;\ninput NAME $ TYPE $ @@;\ndatalines;\n{}\n;\nrun;\n",
        lines.join("\n")
    );
    code += &parameter_block;
    Ok(code)
}

/// Runs `scaffold` with its arguments. The error is the message of a usage error.
pub fn run(arguments: Vec<OsString>) -> Result<ExitCode, String> {
    if let Some(option) = arguments.iter().map(|a| a.to_string_lossy()).find(|a| a.starts_with('-')) {
        return Err(format!("unknown argument {option}"));
    }
    let [folder] = arguments.as_slice() else { return Err("scaffold needs SPECDIR".to_string()) };
    let code = data::load(Path::new(folder), &data::read_file)
        .map_err(|lines| lines.join("\n"))
        .and_then(|spec| scaffold(&spec));
    Ok(match code {
        Ok(code) => {
            let _ = io::stdout().write_all(code.as_bytes());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    })
}
