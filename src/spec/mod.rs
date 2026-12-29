//! `sas-language-server spec` and the check_spec tool, which compare a QC program with the spec data of a folder.

mod compare;
pub mod data;
pub mod json;
mod program;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value as Json, json};

pub use compare::Difference;

/// The result of a comparison.
pub struct Report {
    pub differences: Vec<Difference>,
    pub not_checked: Vec<&'static str>,
}

impl Report {
    pub fn json(&self, program: &str, spec: &str) -> Json {
        json!({
            "program": program,
            "spec": spec,
            "differences": self.differences.iter().map(Difference::json).collect::<Vec<_>>(),
            "not_checked": self.not_checked,
            "count": self.differences.len(),
        })
    }

    fn text(&self) -> String {
        let mut text: String = self.differences.iter().map(|difference| difference.text() + "\n").collect();
        for name in &self.not_checked {
            text += &format!("NOTE {name} not checked: no {name}.json\n");
        }
        text + &format!("{} difference(s)\n", self.differences.len())
    }
}

/// Compares a program with the spec data of a folder, whose files are read with `read`. The error is the lines that
/// say why the spec data or the input cannot be used.
pub fn report(text: &str, folder: &Path, read: &data::Read) -> Result<Report, Vec<String>> {
    let spec = data::load(folder, read)?;
    let unusable = |error: String| vec![format!("SPEC or input unusable: {error}")];
    let errors = data::check(&spec).map_err(unusable)?;
    if !errors.is_empty() {
        return Err(errors);
    }
    let (differences, not_checked) = compare::compare(&spec, &program::parse(text)).map_err(unusable)?;
    Ok(Report { differences, not_checked })
}

/// Writes to standard output and ignores a reader that has gone away.
fn write_out(text: &str) {
    let _ = io::stdout().write_all(text.as_bytes());
}

/// Runs `spec` with its arguments. The error is the message of a usage error.
pub fn run(arguments: Vec<OsString>) -> Result<ExitCode, String> {
    let mut arguments = arguments.into_iter();
    let (mut json, mut paths) = (false, Vec::new());
    while let Some(argument) = arguments.next() {
        match argument.to_string_lossy().as_ref() {
            "--format" => match arguments.next().as_ref().and_then(|format| format.to_str()) {
                Some("text") => json = false,
                Some("json") => json = true,
                _ => return Err("--format needs text or json".to_string()),
            },
            option if option.starts_with('-') => return Err(format!("unknown argument {option}")),
            _ => paths.push(argument),
        }
    }
    let [program, folder] = paths.as_slice() else { return Err("spec needs PROGRAM and SPECDIR".to_string()) };
    // A pipe or a device can block or never end.
    let bytes = std::fs::metadata(program).and_then(|metadata| {
        if metadata.is_file() { std::fs::read(program) } else { Err(io::Error::other("not a regular file")) }
    });
    let result = match bytes {
        Ok(bytes) => report(&String::from_utf8_lossy(&bytes), Path::new(folder), &data::read_file),
        Err(error) => Err(vec![format!("SPEC or input unusable: OSError: {}: {error}", program.to_string_lossy())]),
    };
    Ok(match result {
        Ok(report) => {
            if json {
                write_out(&format!("{}\n", report.json(&program.to_string_lossy(), &folder.to_string_lossy())));
            } else {
                write_out(&report.text());
            }
            ExitCode::from(u8::from(!report.differences.is_empty()))
        }
        Err(lines) => {
            write_out(&(lines.join("\n") + "\n"));
            ExitCode::from(2)
        }
    })
}
