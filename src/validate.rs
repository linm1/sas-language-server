//! The findings in the form of `docs/validation/CONTRACT.md`, which the `check` command and the agent tools of the MCP
//! mode share, and the reading of the workspace files that a check needs.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use lsp_types::{DiagnosticSeverity, Range, Url};
use serde_json::{Value, json};

use crate::analysis::FileSymbols;
use crate::diagnostics::{Finding, LIMIT, Questions};
use crate::roots::Roots;
use crate::text::Encoding;
use crate::workspace::{Workspace, parallel, parse_symbols};

/// Returns the findings of a file that a report counts, which are without information and hints unless `include_info`
/// is true.
pub fn reported(findings: Vec<Finding>, include_info: bool) -> Vec<Finding> {
    let mut findings = findings;
    findings.retain(|finding| {
        include_info || matches!(finding.severity(), DiagnosticSeverity::ERROR | DiagnosticSeverity::WARNING)
    });
    findings
}

/// Returns at most 200 of the findings in the order of their positions, and true when some are left out. Errors are kept
/// before warnings, and warnings before the rest.
pub fn limited(findings: &[Finding]) -> (Vec<&Finding>, bool) {
    let mut kept: Vec<&Finding> = findings.iter().collect();
    let truncated = kept.len() > LIMIT;
    if truncated {
        kept.sort_by_key(|finding| (finding.severity(), finding.range.start));
        kept.truncate(LIMIT);
        kept.sort_by_key(|finding| finding.range.start);
    }
    (kept, truncated)
}

/// Reads a workspace file for the index by its real path, so that a link that changes afterwards leads nowhere else.
/// Returns the content and true for a file inside the roots, and false for a file outside them that lies directly in one
/// of the real `autocall` folders. Any other file is not read.
pub fn read_source(path: &Path, roots: &Roots, autocall: &[PathBuf]) -> Option<(Vec<u8>, bool)> {
    if let Some(real) = roots.real(path) {
        return Some((fs::read(real).ok()?, true));
    }
    let real = fs::canonicalize(path).ok()?;
    if !autocall.iter().any(|folder| real.parent() == Some(folder.as_path())) {
        return None;
    }
    Some((fs::read(real).ok()?, false))
}

/// Returns the real paths of the autocall folders that exist.
pub fn real_folders(folders: &[PathBuf]) -> Vec<PathBuf> {
    folders.iter().filter_map(|folder| fs::canonicalize(folder).ok()).collect()
}

/// Returns the URI and symbols of the content of a file. A file outside the roots gives its macro definitions only.
pub fn source_symbols(path: &Path, bytes: &[u8], inside: bool, encoding: Encoding) -> Option<(Url, FileSymbols)> {
    let (uri, symbols) = parse_symbols(path, bytes, encoding)?;
    Some((uri, if inside { symbols } else { symbols.macros_only() }))
}

/// Returns the name of a severity.
pub fn severity_name(finding: &Finding) -> &'static str {
    match finding.severity() {
        DiagnosticSeverity::ERROR => "error",
        DiagnosticSeverity::WARNING => "warning",
        DiagnosticSeverity::INFORMATION => "info",
        _ => "hint",
    }
}

/// Returns the object of a finding with 1-based lines and UTF-16 columns. The range of the finding has to be in UTF-16
/// code units.
pub fn finding_json(finding: &Finding) -> Value {
    let Range { start, end } = finding.range;
    json!({
        "rule": finding.rule,
        "severity": severity_name(finding),
        "line": start.line + 1,
        "column": start.character + 1,
        "end_line": end.line + 1,
        "end_column": end.character + 1,
        "message": finding.message,
        "hint": finding.hint,
    })
}

/// Returns the counts of findings by severity. Hints count as information.
pub fn summary<'a>(findings: impl IntoIterator<Item = &'a Finding>) -> Value {
    let (mut errors, mut warnings, mut info) = (0, 0, 0);
    for finding in findings {
        match finding.severity() {
            DiagnosticSeverity::ERROR => errors += 1,
            DiagnosticSeverity::WARNING => warnings += 1,
            _ => info += 1,
        }
    }
    json!({ "errors": errors, "warnings": warnings, "info": info })
}

/// Indexes the files that can answer the questions of a check. A file that cannot hold a definition of a name that is
/// asked for is read and not parsed. The data sets that an asked data set is made from are asked in turn. When macro
/// variables are asked, the calls of the indexed macros that create macro variables from their parameters are asked
/// in turn.
pub fn index_answers(workspace: &mut Workspace, files: &[PathBuf], questions: &Questions) {
    let mut asked = questions.tables.clone();
    let mut calls_asked = questions.variables.is_empty();
    let mut questions = questions.clone();
    while !questions.is_empty() {
        let encoding = workspace.encoding;
        let roots = &workspace.roots;
        let autocall = real_folders(&workspace.settings.autocall_directories(roots.directories()));
        let indexed = &workspace.indexed;
        let found = parallel(files, |path| {
            if Url::from_file_path(path).is_ok_and(|uri| indexed.contains_key(&uri)) {
                return None;
            }
            let (bytes, inside) = read_source(path, roots, &autocall)?;
            if !could_answer(&String::from_utf8_lossy(&bytes), &questions) {
                return None;
            }
            source_symbols(path, &bytes, inside, encoding)
        });
        workspace.indexed.extend(found.into_iter().flatten());
        let sources = workspace
            .indexed
            .values()
            .flat_map(|file| file.tables.iter())
            .filter(|table| questions.tables.contains(&table.name))
            .flat_map(|table| table.sources.iter().map(|source| source.name.clone()));
        let tables: HashSet<String> = sources.filter(|name| !asked.contains(name)).collect();
        asked.extend(tables.iter().cloned());
        questions = Questions { tables, ..Questions::default() };
        if !calls_asked {
            calls_asked = true;
            let creators = workspace.indexed.values().flat_map(|file| file.macros.iter());
            let creators = creators.filter(|signature| !signature.creates.is_empty());
            questions.calls = creators.map(|signature| signature.name.clone()).collect();
        }
    }
}

/// Returns true when a text can define one of the names that are asked for.
///
/// A definition writes the name without `&` or `%` directly before it. A macro is defined by `%macro`, a numbered
/// range such as `into :v1-:v3` defines `v2` without writing it, and a data set is written with its member name. A
/// macro definition with a statement that can create macro variables from a parameter can define any asked macro
/// variable, and a call of an asked macro is written with `%` and its name.
fn could_answer(text: &str, questions: &Questions) -> bool {
    let text = text.to_ascii_lowercase();
    let defines_macros = text.contains("%macro");
    let creates = ["%let", "%global", "into", "symput"].iter().any(|word| text.contains(word));
    if !questions.variables.is_empty() && defines_macros && creates {
        return true;
    }
    let prefix = |name: &str| {
        let prefix = name.trim_end_matches(|c: char| c.is_ascii_digit());
        (prefix.len() < name.len()).then(|| prefix.to_string())
    };
    let numbered: HashSet<String> = if text.contains("into") {
        questions.variables.iter().filter_map(|name| prefix(name)).collect()
    } else {
        HashSet::new()
    };
    let members: HashSet<&str> =
        questions.tables.iter().filter_map(|table| table.split_once('.')).map(|(_, member)| member).collect();
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let bytes = text.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if !is_name(bytes[start]) {
            start += 1;
            continue;
        }
        let end = start + bytes[start..].iter().take_while(|byte| is_name(**byte)).count();
        let name = &text[start..end];
        let reference = start > 0 && matches!(bytes[start - 1], b'&' | b'%');
        if start > 0 && bytes[start - 1] == b'%' && questions.calls.contains(name) {
            return true;
        }
        if !reference
            && (questions.variables.contains(name)
                || defines_macros && questions.macros.contains(name)
                || members.contains(name)
                || !numbered.is_empty() && prefix(name).is_some_and(|prefix| numbered.contains(&prefix)))
        {
            return true;
        }
        start = end;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::could_answer;
    use crate::diagnostics::Questions;

    #[test]
    fn finds_every_way_to_define_a_name_and_passes_over_uses() {
        let ask = |variable: &str, name: &str| Questions {
            variables: [variable.to_string()].into_iter().filter(|name| !name.is_empty()).collect(),
            macros: [name.to_string()].into_iter().filter(|name| !name.is_empty()).collect(),
            ..Questions::default()
        };
        for text in [
            "%LET Study = 1;",
            "%global a study;",
            "%local/**/study;",
            "%macro m(study=1); %mend;",
            "%do study = 1 %to 2;",
            "select x into :study from t;",
            "call symputx('study', 1);",
        ] {
            assert!(could_answer(text, &ask("study", "")), "{text}");
        }
        assert!(could_answer("select x into :v1 - :v3 from t;", &ask("v2", "")));
        assert!(could_answer("%macro  Tbl(a); %mend;", &ask("", "tbl")));
        assert!(!could_answer("title \"&study\"; %study x = studyid;", &ask("study", "")));
        assert!(!could_answer("%tbl(a) data tbl; run;", &ask("", "tbl")));
    }
}
