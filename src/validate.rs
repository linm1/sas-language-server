//! The findings in the form of `docs/validation/CONTRACT.md`, which the `check` command and the agent tools of the MCP
//! mode share, and the reading of the workspace files that a check needs.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use lsp_types::{DiagnosticSeverity, Range};
use serde_json::{Value, json};

use crate::diagnostics::{Finding, LIMIT, Questions};
use crate::text::Encoding;
use crate::workspace::{Workspace, parallel, read_symbols};

/// Returns the findings of a file that a report shows, which are at most 200 and without information and hints unless
/// `include_info` is true.
pub fn reported(findings: Vec<Finding>, include_info: bool) -> Vec<Finding> {
    let mut findings = findings;
    findings.retain(|finding| {
        include_info || matches!(finding.severity(), DiagnosticSeverity::ERROR | DiagnosticSeverity::WARNING)
    });
    findings.truncate(LIMIT);
    findings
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
/// asked for is read and not parsed.
pub fn index_answers(workspace: &mut Workspace, files: &[PathBuf], questions: &Questions) {
    if questions.is_empty() {
        return;
    }
    let encoding = workspace.encoding;
    let found = parallel(files, |path| answering(path, questions, encoding));
    workspace.indexed.extend(found.into_iter().flatten());
}

fn answering(
    path: &Path,
    questions: &Questions,
    encoding: Encoding,
) -> Option<(lsp_types::Url, crate::analysis::FileSymbols)> {
    let text = fs::read(path).ok()?;
    if !could_answer(&String::from_utf8_lossy(&text), questions) {
        return None;
    }
    read_symbols(path, encoding)
}

/// Returns true when a text can define one of the names that are asked for.
///
/// A definition writes the name without `&` or `%` directly before it. A macro is defined by `%macro`, and a numbered
/// range such as `into :v1-:v3` defines `v2` without writing it.
fn could_answer(text: &str, questions: &Questions) -> bool {
    let text = text.to_ascii_lowercase();
    let prefix = |name: &str| {
        let prefix = name.trim_end_matches(|c: char| c.is_ascii_digit());
        (prefix.len() < name.len()).then(|| prefix.to_string())
    };
    let numbered: HashSet<String> = if text.contains("into") {
        questions.variables.iter().filter_map(|name| prefix(name)).collect()
    } else {
        HashSet::new()
    };
    let defines_macros = text.contains("%macro");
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
        if !reference
            && (questions.variables.contains(name)
                || defines_macros && questions.macros.contains(name)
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
