//! Tests of decision 26. SAS006 is not reported in a document that has a SAS001, SAS002, SAS003 or SAS008 finding,
//! and the other files of the workspace still report it.

use lsp_types::Url;

use super::{Finding, findings};
use crate::document::Document;
use crate::language::Dialect;
use crate::text::Encoding;
use crate::workspace::Workspace;

const ERRORS: [&str; 4] = ["SAS001", "SAS002", "SAS003", "SAS008"];

fn parse(uri: &str, text: &str) -> Document {
    Document::new(Url::parse(uri).unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16)
}

/// The findings of a program in a workspace without other files.
fn all(text: &str) -> Vec<Finding> {
    findings(&Workspace::default(), &parse("file:///a.sas", text))
}

/// The rule and 1-based line of each SAS001, SAS002, SAS003 and SAS008 finding.
fn errors(found: &[Finding]) -> Vec<(&'static str, u32)> {
    found.iter().filter(|f| ERRORS.contains(&f.rule)).map(|f| (f.rule, f.range.start.line + 1)).collect()
}

/// The 1-based start line, start column, end line and end column of each SAS006 finding.
fn sas006(found: &[Finding]) -> Vec<(u32, u32, u32, u32)> {
    found
        .iter()
        .filter(|f| f.rule == "SAS006")
        .map(|f| (f.range.start.line + 1, f.range.start.character + 1, f.range.end.line + 1, f.range.end.character + 1))
        .collect()
}

#[test]
fn a_document_without_errors_reports_sas006() {
    let found = all("%put &undef;\n");
    assert_eq!(errors(&found), []);
    assert_eq!(sas006(&found), [(1, 7, 1, 12)]);
}

#[test]
fn a_broken_macro_header_drops_sas006() {
    // The example of the decision. `&undef` is undefined in any reading of the file.
    let text = "%macro m(dt=, flg= ;\n  %let x = &dt;\n  %put &undef;\n%mend;\n";
    let found = all(text);
    let rules: Vec<&str> = errors(&found).iter().map(|(rule, _)| *rule).collect();
    assert!(!rules.is_empty() && rules.iter().all(|rule| matches!(*rule, "SAS001" | "SAS002")), "{rules:?}");
    assert_eq!(sas006(&found), []);
}

#[test]
fn an_unbalanced_quotation_mark_drops_sas006() {
    let text = "%put &undef;\ndata a;\n  x = \"Y ;\n  z = 1;\nrun;\ndata b;\n  w = \"q\";\nrun;\n";
    let found = all(text);
    assert_eq!(errors(&found), [("SAS008", 3)]);
    assert_eq!(sas006(&found), []);
}

#[test]
fn a_macro_without_mend_drops_sas006() {
    let text = "%put &undef;\n%macro report(ds);\n  %put &ds &other;\n";
    let found = all(text);
    let sas003: Vec<_> = errors(&found).into_iter().filter(|(rule, _)| *rule == "SAS003").collect();
    assert_eq!(sas003, [("SAS003", 2)]);
    assert_eq!(sas006(&found), []);
}

#[test]
fn a_syntax_error_after_the_reference_drops_sas006() {
    let text = "%put &undef;\ndata a;\n  x = ) ;\nrun;\n";
    let found = all(text);
    let lines: Vec<u32> = errors(&found).iter().map(|(_, line)| *line).collect();
    assert_eq!(lines, [3], "{:?}", errors(&found));
    assert_eq!(sas006(&found), []);
}

#[test]
fn a_syntax_error_before_the_reference_drops_sas006() {
    let text = "data a;\n  x = ) ;\nrun;\n%put &undef;\n";
    let found = all(text);
    let lines: Vec<u32> = errors(&found).iter().map(|(_, line)| *line).collect();
    assert_eq!(lines, [2], "{:?}", errors(&found));
    assert_eq!(sas006(&found), []);
}

#[test]
fn fixing_the_error_brings_sas006_back() {
    let found = all("data a;\n  x = 1 ;\nrun;\n%put &undef;\n");
    assert_eq!(errors(&found), []);
    assert_eq!(sas006(&found), [(4, 7, 4, 12)]);
}

#[test]
fn an_error_in_another_file_does_not_drop_sas006_of_a_file_without_errors() {
    let broken = "%put &undef;\ndata a;\n  x = ) ;\nrun;\n";
    let clean = "/* é😀 */ %put &undef;\n";
    for open in [false, true] {
        let mut workspace = Workspace::default();
        let other = parse("file:///broken.sas", broken);
        assert!(!errors(&findings(&workspace, &other)).is_empty());
        assert_eq!(sas006(&findings(&workspace, &other)), []);
        if open {
            workspace.open.insert(other.uri.clone(), other);
        } else {
            workspace.indexed.insert(other.uri, other.symbols);
        }
        let found = findings(&workspace, &parse("file:///clean.sas", clean));
        assert_eq!(errors(&found), []);
        // `/* é😀 */ %put &` is 16 UTF-16 code units, so `undef` is at columns 17 to 22.
        assert_eq!(sas006(&found), [(1, 17, 1, 22)], "open: {open}");
    }
}
