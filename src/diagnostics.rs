//! Syntax errors and checks of the tree, and the quick fixes for them.

use std::collections::HashMap;

use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Diagnostic, DiagnosticSeverity, DiagnosticTag, Range, TextEdit,
    WorkspaceEdit,
};
use serde_json::json;
use tree_sitter::{Node, Tree};

use crate::analysis::SymbolKind;
use crate::builtins;
use crate::document::Document;
use crate::workspace::Workspace;

/// The largest number of diagnostics of a document.
const LIMIT: usize = 200;

/// The source name of the diagnostics.
const SOURCE: &str = "sas";

/// Returns the diagnostics of a document and of its embedded programs.
pub fn diagnostics(workspace: &Workspace, document: &Document) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    syntax(document, &document.tree, 0, &document.text, &mut found);
    for program in &document.embedded {
        syntax(document, &program.tree, program.offset, &program.text, &mut found);
    }
    checks(document, document.tree.root_node(), &mut found);
    if workspace.settings.diagnostics.undefined_macro_variables {
        undefined_macro_variables(workspace, document, &mut found);
    }
    if workspace.settings.diagnostics.unused_local_macro_variables {
        unused_local_macro_variables(document, &mut found);
    }
    found.sort_by_key(|diagnostic| diagnostic.range.start);
    found.truncate(LIMIT);
    found
}

/// Appends a diagnostic at the first reference of each macro variable name that no file of the workspace defines.
///
/// The severity is information because SAS Studio custom steps, autoexec files and the SAS session define macro
/// variables that the workspace does not contain.
///
/// A file that computes macro variable names, as in `call symputx(cats('v', i), x)`, gets no such warnings, because
/// its references can name variables that only exist when the program runs. Automatic macro variables, names that
/// start with SYS and the names of the macroVariables setting count as defined.
fn undefined_macro_variables(workspace: &Workspace, document: &Document, found: &mut Vec<Diagnostic>) {
    if document.symbols.dynamic_macro_variables {
        return;
    }
    let mut known: HashMap<&str, bool> = HashMap::new();
    for occurrence in &document.symbols.occurrences {
        if occurrence.kind != SymbolKind::MacroVariable || occurrence.definition {
            continue;
        }
        let name = occurrence.name.as_str();
        if known.contains_key(name) {
            continue;
        }
        let defined = *known.entry(name).or_insert_with(|| {
            name.starts_with("sys")
                || builtins::keyword(builtins::AUTOMATIC_MACRO_VARIABLES, name).is_some()
                || workspace.settings.macro_variables.iter().any(|known| known.eq_ignore_ascii_case(name))
                || std::iter::once(&document.symbols).chain(workspace.files().map(|(_, file)| file)).any(|file| {
                    file.named(SymbolKind::MacroVariable, name).any(|definition| definition.definition)
                        || file.implied_macro_variables.iter().any(|implied| implied == name)
                })
        });
        if !defined {
            found.push(Diagnostic {
                range: occurrence.range,
                severity: Some(DiagnosticSeverity::INFORMATION),
                source: Some(SOURCE.to_string()),
                message: format!("The macro variable &{} is not defined in the workspace", occurrence.display),
                ..Diagnostic::default()
            });
        }
    }
}

/// Appends a hint for each name of a %LOCAL statement that its macro does not use.
fn unused_local_macro_variables(document: &Document, found: &mut Vec<Diagnostic>) {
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
            found.push(Diagnostic {
                range: local.range,
                severity: Some(DiagnosticSeverity::HINT),
                source: Some(SOURCE.to_string()),
                message: format!("The local macro variable &{} is not used", local.display),
                tags: Some(vec![DiagnosticTag::UNNECESSARY]),
                ..Diagnostic::default()
            });
        }
    }
}

/// Appends the ERROR and MISSING nodes of a tree whose text starts at a byte offset of the document.
fn syntax(document: &Document, tree: &Tree, offset: usize, text: &str, found: &mut Vec<Diagnostic>) {
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if found.len() >= LIMIT {
            return;
        }
        if !node.has_error() {
            continue;
        }
        if node.is_missing() {
            let position = document.range(offset + node.start_byte()..offset + node.start_byte());
            let token = node.kind();
            found.push(Diagnostic {
                range: position,
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some(SOURCE.to_string()),
                message: format!("Missing {}", describe_token(token, node.is_named())),
                data: (!node.is_named()).then(|| json!({ "insert": token })),
                ..Diagnostic::default()
            });
            continue;
        }
        if node.is_error() {
            let start = offset + node.start_byte();
            let end = offset + node.end_byte();
            let first_line_end =
                text[node.start_byte()..node.end_byte()].find('\n').map(|index| start + index).unwrap_or(end);
            let mut words = text[node.start_byte()..node.end_byte()].split_whitespace();
            let unexpected = words.next().unwrap_or("");
            let shown: String = unexpected.chars().take(40).collect();
            if unexpected.get(..6).is_some_and(|start| start.eq_ignore_ascii_case("%macro")) {
                let name: String = unexpected[6..]
                    .chars()
                    .chain(words.next().unwrap_or("").chars())
                    .skip_while(|c| !(c.is_ascii_alphanumeric() || *c == '_'))
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                found.push(Diagnostic {
                    range: document.range(start..start + 6),
                    severity: Some(DiagnosticSeverity::ERROR),
                    source: Some(SOURCE.to_string()),
                    message: format!("%MACRO {name} has no matching %MEND statement"),
                    ..Diagnostic::default()
                });
                continue;
            }
            found.push(Diagnostic {
                range: document.range(start..first_line_end.max(start)),
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some(SOURCE.to_string()),
                message: if shown.is_empty() {
                    "Syntax error".to_string()
                } else {
                    format!("Syntax error at `{shown}`")
                },
                ..Diagnostic::default()
            });
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    found.sort_by_key(|diagnostic| diagnostic.range.start);
}

/// Returns the description of a token in a message, such as `;` or a node kind with spaces.
fn describe_token(kind: &str, named: bool) -> String {
    if named { kind.replace('_', " ") } else { format!("`{kind}`") }
}

/// Appends the warnings of checks that the grammar does not make.
fn checks(document: &Document, root: Node, found: &mut Vec<Diagnostic>) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "macro_definition"
            && let (Some(name), Some(end)) = (node.child_by_field_name("name"), node.child_by_field_name("end_name"))
            && !document.node_text(name).eq_ignore_ascii_case(document.node_text(end))
        {
            found.push(Diagnostic {
                range: document.node_range(end),
                severity: Some(DiagnosticSeverity::WARNING),
                source: Some(SOURCE.to_string()),
                message: format!(
                    "%MEND names {} but the macro is {}",
                    document.node_text(end),
                    document.node_text(name)
                ),
                data: Some(json!({ "replace": document.node_text(name) })),
                ..Diagnostic::default()
            });
        }
        if node.kind() == "data_step" {
            undefined_labels(document, node, found);
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
}

/// Appends a warning for each GOTO or LINK statement of a DATA step whose label is not in the step.
fn undefined_labels(document: &Document, step: Node, found: &mut Vec<Diagnostic>) {
    let mut labels = Vec::new();
    let mut jumps = Vec::new();
    let mut stack = vec![step];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "labeled_statement" => labels
                .extend(node.child_by_field_name("label").map(|label| document.node_text(label).to_ascii_lowercase())),
            "goto_statement" | "link_statement" => jumps.extend(node.child_by_field_name("label")),
            "macro_definition" | "macro_if_statement" | "macro_do_statement" => return,
            _ => {}
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    for jump in jumps {
        let name = document.node_text(jump);
        if !labels.contains(&name.to_ascii_lowercase()) {
            found.push(Diagnostic {
                range: document.node_range(jump),
                severity: Some(DiagnosticSeverity::WARNING),
                source: Some(SOURCE.to_string()),
                message: format!("The label {name} is not defined in this DATA step"),
                ..Diagnostic::default()
            });
        }
    }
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
                (
                    format!("Insert `{token}`"),
                    TextEdit::new(Range::new(diagnostic.range.start, diagnostic.range.start), token.to_string()),
                )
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
