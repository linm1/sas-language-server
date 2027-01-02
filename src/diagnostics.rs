//! The findings of a program, which are its syntax errors and the checks of `docs/validation/CONTRACT.md`, and the
//! quick fixes for them.

mod options;
mod recovery;
#[cfg(test)]
mod rule_tests;
#[cfg(test)]
mod rule_tests_decision26;
#[cfg(test)]
mod rule_tests_text;
#[cfg(test)]
mod rule_tests_wave1b;
#[cfg(test)]
mod rule_tests_workspace;
mod rules;
pub(crate) mod semantic;

use std::collections::{HashMap, HashSet};

use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Diagnostic, DiagnosticSeverity, DiagnosticTag, NumberOrString,
    Position, Range, TextEdit, WorkspaceEdit,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tree_sitter::{Node, Tree};

use crate::analysis::SymbolKind;
use crate::builtins;
use crate::document::Document;
use crate::language::Dialect;
use crate::study;
use crate::workspace::Workspace;
use recovery::{Program, Syntax};

pub use rules::{Questions, includes, missing, questions};

/// The largest number of findings of a file.
pub const LIMIT: usize = 200;

/// The source name of the diagnostics.
const SOURCE: &str = "sas";

/// A finding of a rule.
#[derive(Clone, Debug)]
pub struct Finding {
    /// The rule ID, such as `SAS001`.
    pub rule: &'static str,
    pub range: Range,
    pub message: String,
    /// How to fix the finding.
    pub hint: String,
    /// The data of the quick fix of the finding.
    pub data: Option<Value>,
}

impl Finding {
    pub(crate) fn new(
        rule: &'static str,
        range: Range,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Finding {
        Finding { rule, range, message: message.into(), hint: hint.into(), data: None }
    }

    pub fn severity(&self) -> DiagnosticSeverity {
        match self.rule {
            "SAS001" | "SAS002" | "SAS003" | "SAS008" | "SAS010" | "SAS011" | "SAS012" => DiagnosticSeverity::ERROR,
            "SAS007" => DiagnosticSeverity::HINT,
            _ => DiagnosticSeverity::WARNING,
        }
    }

    fn diagnostic(&self) -> Diagnostic {
        Diagnostic {
            range: self.range,
            severity: Some(self.severity()),
            code: Some(NumberOrString::String(self.rule.to_string())),
            source: Some(SOURCE.to_string()),
            message: self.message.clone(),
            tags: (self.rule == "SAS007").then(|| vec![DiagnosticTag::UNNECESSARY]),
            data: self.data.clone(),
            ..Diagnostic::default()
        }
    }
}

/// Returns the diagnostics of a document and of its embedded programs, as the language server publishes them.
pub fn diagnostics(workspace: &Workspace, document: &Document) -> Vec<Diagnostic> {
    let findings = findings(workspace, document);
    crate::validate::limited(&findings).0.into_iter().map(Finding::diagnostic).collect()
}

/// Returns every finding of a document in the order of their positions. The workspace can hold the file of the
/// document, which the document then replaces.
pub fn findings(workspace: &Workspace, document: &Document) -> Vec<Finding> {
    findings_of(workspace, document, None)
}

/// As `findings`, with `dataset` as the only dataset of the specification that the program writes.
pub fn findings_of(workspace: &Workspace, document: &Document, dataset: Option<&str>) -> Vec<Finding> {
    let program = (document.dialect == Dialect::Sas)
        .then(|| Program::read(&document.text, document.tree.root_node().has_error()));
    let closed_macros = program.as_ref().map(|program| program.closed_macros.clone()).unwrap_or_default();
    let mut errors = Vec::new();
    syntax(document, &document.tree, 0, &document.text, &closed_macros, &mut errors);
    for embedded in &document.embedded {
        syntax(document, &embedded.tree, embedded.offset, &embedded.text, &closed_macros, &mut errors);
    }
    let mut found = Vec::new();
    if let Some(program) = program {
        rules::check(workspace, document, &mut found);
        let errors = program.recover(document, errors, &found);
        rules::lookalike_characters(document, &program.characters, &mut found);
        // A %MACRO without %MEND makes the statements of its body look like open code.
        let unclosed = errors.iter().any(|finding| finding.rule == "SAS003");
        found.retain(|finding| !(unclosed && matches!(finding.rule, "SAS011" | "SAS012")));
        found.extend(errors);
        semantic::check(document, &mut found);
        study::rules::check(workspace, document, dataset, &mut found);
    } else {
        found.extend(errors.into_iter().map(|error| error.finding));
    }
    // A syntax error can hide the definitions that follow it, so SAS006 is left out of a document that has one.
    let broken = found.iter().any(|finding| matches!(finding.rule, "SAS001" | "SAS002" | "SAS003" | "SAS008"));
    if workspace.settings.diagnostics.undefined_macro_variables && !broken {
        undefined_macro_variables(workspace, document, &mut found);
    }
    if workspace.settings.diagnostics.unused_local_macro_variables {
        unused_local_macro_variables(document, &mut found);
    }
    found.sort_by_key(|finding| finding.range.start);
    found
}

/// Appends a warning at the first reference of each macro variable name that no file of the workspace defines. A call
/// of a workspace macro defines the variables that the macro creates from the values of its parameters.
///
/// A file that computes macro variable names, as in `call symputx(cats('v', i), x)`, gets no such warnings, because
/// its references can name variables that only exist when the program runs. Automatic macro variables, names that
/// start with SYS and the names of the macroVariables setting count as defined.
fn undefined_macro_variables(workspace: &Workspace, document: &Document, found: &mut Vec<Finding>) {
    if document.symbols.dynamic_macro_variables {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    let mut created = None;
    for occurrence in &document.symbols.occurrences {
        if occurrence.kind != SymbolKind::MacroVariable || occurrence.definition {
            continue;
        }
        let name = occurrence.name.as_str();
        if !seen.insert(name) || defined_outside_programs(workspace, name) {
            continue;
        }
        if rules::files(workspace, document).any(|file| file.defined_variables.contains(name)) {
            continue;
        }
        let (exact, prefixes) = created.get_or_insert_with(|| rules::created_variables(workspace, document));
        if !exact.contains(name) && !prefixes.iter().any(|prefix| name.starts_with(prefix.as_str())) {
            found.push(Finding::new(
                "SAS006",
                occurrence.range,
                format!("The macro variable &{} is not defined in the workspace", occurrence.display),
                "Define it with %let, or add its name to the macroVariables setting when SAS defines it elsewhere.",
            ));
        }
    }
}

/// Returns true for a macro variable that needs no definition in the workspace.
fn defined_outside_programs(workspace: &Workspace, name: &str) -> bool {
    name.starts_with("sys")
        || builtins::keyword(builtins::AUTOMATIC_MACRO_VARIABLES, name).is_some()
        || workspace.settings.macro_variables.iter().any(|known| known.eq_ignore_ascii_case(name))
}

/// Appends a hint for each name of a %LOCAL statement that its macro does not use.
fn unused_local_macro_variables(document: &Document, found: &mut Vec<Finding>) {
    let declared_by_local = |detail: Option<&String>| {
        detail.is_some_and(|detail| detail.get(..6).is_some_and(|start| start.eq_ignore_ascii_case("%local")))
    };
    for local in &document.symbols.occurrences {
        if local.kind != SymbolKind::MacroVariable
            || !local.definition
            || local.scope.is_none()
            || !declared_by_local(local.detail.as_ref())
        {
            continue;
        }
        let used = document.symbols.named(SymbolKind::MacroVariable, &local.name).any(|occurrence| {
            occurrence.scope == local.scope && !(occurrence.definition && declared_by_local(occurrence.detail.as_ref()))
        });
        if !used {
            found.push(Finding::new(
                "SAS007",
                local.range,
                format!("The local macro variable &{} is not used", local.display),
                "Remove the name from the %local statement or use the variable.",
            ));
        }
    }
}

/// Appends the ERROR and MISSING nodes of a tree whose text starts at a byte offset of the document.
fn syntax(
    document: &Document,
    tree: &Tree,
    offset: usize,
    text: &str,
    closed_macros: &HashSet<usize>,
    found: &mut Vec<Syntax>,
) {
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if !node.has_error() {
            continue;
        }
        if node.is_missing() {
            let position = document.range(offset + node.start_byte()..offset + node.start_byte());
            let token = node.kind();
            let described = describe_token(token, node.is_named());
            let mut finding = Finding::new(
                "SAS002",
                position,
                format!("Missing {described}"),
                format!("Insert {described} here, or remove the text that expects it."),
            );
            finding.data = (!node.is_named()).then(|| json!({ "insert": token }));
            let at = offset + node.start_byte();
            found.push(Syntax { finding, start: at, end: at });
            continue;
        }
        if node.is_error() {
            let (start, end) = (offset + node.start_byte(), offset + node.end_byte());
            let is_macro = text[node.start_byte()..].get(..6).is_some_and(|word| word.eq_ignore_ascii_case("%macro"));
            // A definition that has its %MEND is broken inside, where the first error of the node is.
            let node = if is_macro && closed_macros.contains(&start) { first_error(node) } else { node };
            if node.is_missing() {
                stack.push(node);
                continue;
            }
            let at = offset + node.start_byte();
            let first_line_end = text[node.start_byte()..node.end_byte()]
                .find('\n')
                .map(|index| at + index)
                .unwrap_or(offset + node.end_byte());
            let mut words = text[node.start_byte()..node.end_byte()].split_whitespace();
            let unexpected = words.next().unwrap_or("");
            let shown: String = unexpected.chars().take(40).collect();
            if unexpected.get(..6).is_some_and(|start| start.eq_ignore_ascii_case("%macro"))
                && !closed_macros.contains(&at)
            {
                let name: String = unexpected[6..]
                    .chars()
                    .chain(words.next().unwrap_or("").chars())
                    .skip_while(|c| !(c.is_ascii_alphanumeric() || *c == '_'))
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                let finding = Finding::new(
                    "SAS003",
                    document.range(at..at + 6),
                    format!("%MACRO {name} has no matching %MEND statement"),
                    format!("Add `%mend {name};` after the last statement of the macro."),
                );
                found.push(Syntax { finding, start, end });
                continue;
            }
            let finding = Finding::new(
                "SAS001",
                document.range(at..first_line_end.max(at)),
                if shown.is_empty() { "Syntax error".to_string() } else { format!("Syntax error at `{shown}`") },
                "Check this statement and the one before it for a missing semicolon, quote or parenthesis.",
            );
            found.push(Syntax { finding, start, end });
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
}

/// Returns the first ERROR or MISSING node inside a node, or the node itself.
fn first_error(node: Node) -> Node {
    let mut cursor = node.walk();
    let inside = node.children(&mut cursor).find(|child| child.has_error() || child.is_missing());
    match inside {
        Some(child) if child.is_error() || child.is_missing() => child,
        Some(child) => first_error(child),
        None => node,
    }
}

/// Returns the description of a token in a message, such as `;` or a node kind with spaces.
fn describe_token(kind: &str, named: bool) -> String {
    if named { kind.replace('_', " ") } else { format!("`{kind}`") }
}

/// Returns the quick fixes of the diagnostics of a code action request that this server published.
pub fn code_actions(document: &Document, range: Range, diagnostics: &[Diagnostic]) -> Vec<CodeActionOrCommand> {
    let mut actions = Vec::new();
    for diagnostic in diagnostics.iter().filter(|diagnostic| diagnostic.source.as_deref() == Some(SOURCE)) {
        if diagnostic.range.end < range.start || diagnostic.range.start > range.end {
            continue;
        }
        let data = diagnostic.data.as_ref();
        let (title, edit) =
            if let Some(token) = data.and_then(|data| data.get("insert")).and_then(|value| value.as_str()) {
                // The token can be missing far from the reported range, at the position in `at`.
                let at = data
                    .and_then(|data| data.get("at"))
                    .and_then(|at| Position::deserialize(at).ok())
                    .unwrap_or(diagnostic.range.start);
                (format!("Insert `{token}`"), TextEdit::new(Range::new(at, at), token.to_string()))
            } else if let Some(name) = data.and_then(|data| data.get("replace")).and_then(|value| value.as_str()) {
                (format!("Change the %MEND name to {name}"), TextEdit::new(diagnostic.range, name.to_string()))
            } else {
                continue;
            };
        let changes = HashMap::from([(document.uri.clone(), vec![edit])]);
        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
            title,
            kind: Some(CodeActionKind::QUICKFIX),
            diagnostics: Some(vec![diagnostic.clone()]),
            edit: Some(WorkspaceEdit { changes: Some(changes), ..WorkspaceEdit::default() }),
            is_preferred: Some(true),
            ..CodeAction::default()
        }));
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::code_actions;
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use crate::workspace::Workspace;
    use lsp_types::{CodeActionOrCommand, Diagnostic, DiagnosticSeverity, Position, Range, Url};

    fn document(text: &str) -> Document {
        Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16)
    }

    fn diagnostics(document: &Document) -> Vec<Diagnostic> {
        super::diagnostics(&Workspace::default(), document)
    }

    #[test]
    fn reports_missing_semicolons_with_a_quick_fix() {
        let document = document("data a;\n  x = (1 + 2;\nrun;\n");
        let found = diagnostics(&document);
        assert!(!found.is_empty());
        let actions = code_actions(&document, Range::new(Position::new(0, 0), Position::new(3, 0)), &found);
        assert!(
            actions.iter().any(
                |action| matches!(action, CodeActionOrCommand::CodeAction(action) if action.title == "Insert `)`")
            )
        );
    }

    #[test]
    fn reports_mismatched_mend_names_and_unknown_labels() {
        let document = document("%macro a;\n%mend b;\ndata x;\n  goto nowhere;\nrun;\n");
        let warnings: Vec<_> =
            diagnostics(&document).into_iter().filter(|d| d.severity == Some(DiagnosticSeverity::WARNING)).collect();
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn reports_errors_in_embedded_programs() {
        let document = document("proc ds2;\n  data _null_; method init(); x = ; end; enddata;\nrun;\nquit;\n");
        assert!(diagnostics(&document).iter().any(|d| d.range.start.line == 1));
    }

    #[test]
    fn reports_undefined_and_unused_macro_variables() {
        let text = "%macro m(a);\n  %local used unused;\n  %let used = &a;\n  %put &used &missing &sysdate9;\n%mend m;\ndata _null_; call symputx('late', 1); run;\nproc sql noprint; select x into :v1 - :v3 from t; quit;\n%put &late &v2 &v3;\n";
        let found = diagnostics(&document(text));
        let messages: Vec<&str> = found.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "The local macro variable &unused is not used",
                "The macro variable &missing is not defined in the workspace"
            ]
        );
    }

    #[test]
    fn skips_undefined_checks_in_files_with_computed_names() {
        let text = "data _null_; call symputx(cats('v', 1), 1); run;\n%put &v1;\n";
        assert!(diagnostics(&document(text)).is_empty());
    }

    #[test]
    fn names_the_macro_without_mend() {
        let found = diagnostics(&document("%macro report(ds);\n  %put x;\n"));
        assert_eq!(found[0].message, "%MACRO report has no matching %MEND statement");
    }

    #[test]
    fn accepts_valid_programs() {
        assert!(diagnostics(&document("data a; set b; x = 1; run;\n")).is_empty());
    }
}
