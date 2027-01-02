//! Completion of statements, procedures, functions, macros, macro variables, data sets, formats and variables.

use std::cell::LazyCell;
use std::collections::{BTreeMap, HashSet};

use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, Documentation, InsertTextFormat, MarkupContent, MarkupKind,
    Position, Range, TextEdit,
};
use tree_sitter::Node;

use crate::analysis::SymbolKind;
use crate::builtins::{self, Keyword};
use crate::context::{CursorContext, Step, cursor_context, previous_word};
use crate::document::Document;
use crate::functions;
use crate::language::Dialect;
use crate::navigation::in_scope;
use crate::study::Catalogs;
use crate::workspace::Workspace;

/// The words after which a data set name follows.
const DATASET_WORDS: [&str; 12] =
    ["set", "merge", "update", "modify", "from", "join", "into", "table", "data=", "out=", "base=", "delete"];

/// Returns the completion items at a position.
pub fn complete(workspace: &Workspace, document: &Document, position: Position) -> Vec<CompletionItem> {
    if document.dialect != Dialect::Sas || document.embedded_at(document.offset(position)).is_some() {
        return Vec::new();
    }
    let context = cursor_context(document, position);
    let replace = Range::new(document.lines.position(context.word_start, &document.text), position);
    let mut items = Items::new(replace);
    let previous = previous_word(&context);
    if context.word.starts_with('&') {
        macro_variables(workspace, document, position, &mut items);
    } else if context.word.starts_with('%') {
        macros(workspace, &mut items);
    } else if previous == "proc" {
        items.keywords(builtins::PROCEDURES, CompletionItemKind::MODULE, "procedure");
    } else if DATASET_WORDS.contains(&previous.as_str()) || context.word.contains('.') && !context.word.starts_with('$')
    {
        datasets(workspace, &context, &mut items);
    } else if context.word.starts_with('$') || previous == "format" || previous == "informat" {
        formats(workspace, &mut items);
    } else if context.statement_start {
        statements(&context.step, &mut items);
        if context.step == Step::Data {
            variables(workspace, document, &context, &mut items);
        }
    } else {
        functions(workspace, &mut items);
        variables(workspace, document, &context, &mut items);
        if matches!(context.step, Step::Data | Step::Sql) {
            items.keywords(
                &[Keyword { name: "then", description: "" }, Keyword { name: "else", description: "" }],
                CompletionItemKind::KEYWORD,
                "keyword",
            );
        }
    }
    items.finish()
}

/// The completion items by label, so that each label appears once. A function of `functions.rs` has a key of its own.
struct Items {
    replace: Range,
    items: BTreeMap<String, CompletionItem>,
}

impl Items {
    fn new(replace: Range) -> Items {
        Items { replace, items: BTreeMap::new() }
    }

    fn add(
        &mut self,
        label: String,
        kind: CompletionItemKind,
        detail: Option<String>,
        documentation: Option<String>,
        insert: Option<String>,
    ) {
        let snippet = insert.as_ref().is_some_and(|text| text.contains('$'));
        let new_text = insert.unwrap_or_else(|| label.clone());
        let mut key = label.to_ascii_lowercase();
        // A variable with the name of a function of `functions.rs` is offered next to the function.
        if kind == CompletionItemKind::FUNCTION && functions::signature(&key).is_some() {
            key.push('(');
        }
        self.items.entry(key).or_insert(CompletionItem {
            label,
            kind: Some(kind),
            detail,
            documentation: documentation
                .filter(|text| !text.is_empty())
                .map(|value| Documentation::MarkupContent(MarkupContent { kind: MarkupKind::Markdown, value })),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(self.replace, new_text))),
            insert_text_format: Some(if snippet { InsertTextFormat::SNIPPET } else { InsertTextFormat::PLAIN_TEXT }),
            ..CompletionItem::default()
        });
    }

    fn keywords(&mut self, list: &[Keyword], kind: CompletionItemKind, detail: &str) {
        for keyword in list {
            self.add(
                keyword.name.to_string(),
                kind,
                Some(detail.to_string()),
                Some(keyword.description.to_string()),
                None,
            );
        }
    }

    fn finish(self) -> Vec<CompletionItem> {
        self.items.into_values().collect()
    }
}

/// Adds the statements that can start a statement in a step.
fn statements(step: &Step, items: &mut Items) {
    match step {
        Step::Data => {
            items.keywords(builtins::DATA_STEP_STATEMENTS, CompletionItemKind::KEYWORD, "DATA step statement")
        }
        Step::Proc(_) => {
            items.keywords(builtins::PROCEDURE_STATEMENTS, CompletionItemKind::KEYWORD, "procedure statement")
        }
        Step::Sql => {
            for word in [
                "select",
                "create table",
                "create view",
                "insert into",
                "update",
                "delete from",
                "alter table",
                "drop table",
                "connect to",
                "disconnect from",
                "execute",
            ] {
                items.add(word.to_string(), CompletionItemKind::KEYWORD, Some("SQL statement".to_string()), None, None);
            }
        }
        Step::Program => {}
    }
    items.keywords(builtins::GLOBAL_STATEMENTS, CompletionItemKind::KEYWORD, "global statement");
    items.keywords(builtins::MACRO_STATEMENTS, CompletionItemKind::KEYWORD, "macro statement");
}

/// Adds the DATA step functions, the CALL routines and the FCMP functions of the workspace.
fn functions(workspace: &Workspace, items: &mut Items) {
    for function in builtins::FUNCTIONS {
        let insert = format!("{}($0)", function.name);
        items.add(
            function.name.to_string(),
            CompletionItemKind::FUNCTION,
            Some(function.signature()),
            Some(function.description.to_string()),
            Some(insert),
        );
    }
    for (_, file) in workspace.files() {
        for occurrence in file.definitions().filter(|occurrence| occurrence.kind == SymbolKind::Function) {
            let insert = format!("{}($0)", occurrence.display);
            items.add(
                occurrence.display.clone(),
                CompletionItemKind::FUNCTION,
                occurrence.detail.clone(),
                occurrence.documentation.clone(),
                Some(insert),
            );
        }
    }
    // A function of the workspace with the same name was added before and is kept.
    for (name, signature) in functions::SIGNATURES.iter() {
        let insert = format!("{name}($0)");
        items.add(name.to_string(), CompletionItemKind::FUNCTION, Some(signature.to_string()), None, Some(insert));
    }
}

/// Adds the macro statements, the macro functions and the macros of the workspace and of the catalogues.
fn macros(workspace: &Workspace, items: &mut Items) {
    items.keywords(builtins::MACRO_STATEMENTS, CompletionItemKind::KEYWORD, "macro statement");
    for function in builtins::MACRO_FUNCTIONS {
        let insert = format!("{}($0)", function.name);
        items.add(
            function.name.to_string(),
            CompletionItemKind::FUNCTION,
            Some(function.signature()),
            Some(function.description.to_string()),
            Some(insert),
        );
    }
    for (_, file) in workspace.files() {
        for occurrence in file.definitions().filter(|occurrence| occurrence.kind == SymbolKind::Macro) {
            let has_parameters = occurrence.detail.as_deref().is_some_and(|detail| detail.contains('('));
            let insert = if has_parameters {
                format!("%{}($0)", occurrence.display)
            } else {
                format!("%{}", occurrence.display)
            };
            items.add(
                format!("%{}", occurrence.display),
                CompletionItemKind::SNIPPET,
                occurrence.detail.clone(),
                occurrence.documentation.clone(),
                Some(insert),
            );
        }
    }
    let catalogs = Catalogs::of_settings(&workspace.settings, &workspace.roots);
    for entry in catalogs.macros() {
        let label = format!("%{}", entry.name);
        let insert = if entry.parameters.is_empty() { label.clone() } else { format!("{label}($0)") };
        let detail = Some(entry.signature());
        items.add(label, CompletionItemKind::SNIPPET, detail, entry.description.clone(), Some(insert));
    }
}

/// Adds the macro variables that are visible at a position and the automatic macro variables.
fn macro_variables(workspace: &Workspace, document: &Document, position: Position, items: &mut Items) {
    for keyword in builtins::AUTOMATIC_MACRO_VARIABLES {
        items.add(
            format!("&{}", keyword.name),
            CompletionItemKind::CONSTANT,
            Some("automatic macro variable".to_string()),
            Some(keyword.description.to_string()),
            None,
        );
    }
    for (uri, file) in workspace.files() {
        for occurrence in file.definitions().filter(|occurrence| occurrence.kind == SymbolKind::MacroVariable) {
            let visible = if *uri == document.uri {
                in_scope(occurrence.scope.as_ref(), position)
            } else {
                occurrence.scope.is_none()
            };
            if visible {
                items.add(
                    format!("&{}", occurrence.display),
                    CompletionItemKind::VARIABLE,
                    occurrence.detail.clone(),
                    None,
                    None,
                );
            }
        }
    }
}

/// Adds the data sets of the workspace and the librefs, or the members of a library after `lib.`.
fn datasets(workspace: &Workspace, context: &CursorContext, items: &mut Items) {
    let library = context.word.split_once('.').map(|(library, _)| library.to_ascii_lowercase());
    for (_, file) in workspace.files() {
        for occurrence in file.definitions() {
            match occurrence.kind {
                SymbolKind::Dataset => {
                    let (member_library, member) =
                        occurrence.name.split_once('.').unwrap_or(("work", &occurrence.name));
                    let label = match &library {
                        Some(library) if library == member_library => format!("{library}.{member}"),
                        Some(_) => continue,
                        None if member_library == "work" => member.to_string(),
                        None => occurrence.name.clone(),
                    };
                    items.add(label, CompletionItemKind::STRUCT, occurrence.detail.clone(), None, None);
                }
                SymbolKind::Library if library.is_none() => {
                    items.add(
                        occurrence.display.clone(),
                        CompletionItemKind::MODULE,
                        occurrence.detail.clone(),
                        None,
                        None,
                    );
                }
                _ => {}
            }
        }
    }
    if library.is_none() {
        for libref in ["work", "sashelp", "sasuser"] {
            items.add(libref.to_string(), CompletionItemKind::MODULE, Some("library".to_string()), None, None);
        }
    }
}

/// Adds the built-in formats and the formats of PROC FORMAT in the workspace.
fn formats(workspace: &Workspace, items: &mut Items) {
    for format in builtins::FORMATS {
        items.add(
            format!("{}.", format.name),
            CompletionItemKind::ENUM_MEMBER,
            Some("format".to_string()),
            Some(format.description.to_string()),
            None,
        );
    }
    for (_, file) in workspace.files() {
        for occurrence in file.definitions().filter(|occurrence| occurrence.kind == SymbolKind::Format) {
            items.add(
                format!("{}.", occurrence.display),
                CompletionItemKind::ENUM_MEMBER,
                occurrence.detail.clone(),
                None,
                None,
            );
        }
    }
}

/// Adds the variables of the data sets that the step around the cursor reads and the identifiers of the step.
fn variables(workspace: &Workspace, document: &Document, context: &CursorContext, items: &mut Items) {
    let mut node = Some(document.leaf_at(context.offset.saturating_sub(1)));
    while let Some(current) = node {
        if matches!(current.kind(), "data_step" | "proc_step" | "proc_sql" | "macro_definition") {
            break;
        }
        node = current.parent();
    }
    let Some(step) = node else { return };
    let step_range = document.node_range(step);
    let read: Vec<&str> = document
        .symbols
        .occurrences
        .iter()
        .filter(|occurrence| {
            occurrence.kind == SymbolKind::Dataset
                && !occurrence.definition
                && step_range.start <= occurrence.range.start
                && occurrence.range.end <= step_range.end
        })
        .map(|occurrence| occurrence.name.as_str())
        .collect();
    // A step can read a data set many times, and its columns are searched in the workspace once.
    let mut searched = HashSet::new();
    for dataset in read.into_iter().filter(|dataset| searched.insert(*dataset)) {
        for column in workspace.columns(dataset) {
            items.add(
                column,
                CompletionItemKind::FIELD,
                Some(format!("variable of {}", dataset.to_uppercase())),
                None,
                None,
            );
        }
    }
    let mut names = HashSet::new();
    // The names of the PROC FCMP functions of the workspace, which are read once and only for a step with a call.
    let fcmp_names = LazyCell::new(|| -> HashSet<&str> {
        let definitions = workspace.files().flat_map(|(_, file)| file.definitions());
        definitions
            .filter(|occurrence| occurrence.kind == SymbolKind::Function)
            .map(|occurrence| occurrence.name.as_str())
            .collect()
    });
    let is_defined = |name: &str| fcmp_names.contains(name.to_ascii_lowercase().as_str());
    collect_identifiers(document, step, None, context, &is_defined, &mut names);
    for name in names {
        items.add(name, CompletionItemKind::VARIABLE, Some("variable".to_string()), None, None);
    }
}

/// Collects the identifiers of a subtree except the word under the cursor and the names of functions, routines and
/// methods. `skipped` is such a name in a node above, which can stand further down the tree.
fn collect_identifiers<'tree>(
    document: &Document,
    node: Node<'tree>,
    skipped: Option<Node<'tree>>,
    context: &CursorContext,
    is_defined: &dyn Fn(&str) -> bool,
    names: &mut HashSet<String>,
) {
    if Some(node) == skipped {
        return;
    }
    if node.kind() == "identifier" && node.end_byte() != context.offset {
        let text = document.node_text(node);
        if text.len() > 1 && builtins::function(text).is_none() {
            names.insert(text.to_string());
        }
    }
    let skipped = function_name(document, node, is_defined).or(skipped);
    // The name that can follow FINISH is the name of a PROC IML module.
    let end_name = node.child_by_field_name("end_name").filter(|_| node.kind() == "module_definition");
    let mut cursor = node.walk();
    for child in node.children(&mut cursor).filter(|child| Some(*child) != end_name) {
        collect_identifiers(document, child, skipped, context, is_defined, names);
    }
}

/// Returns the node below a PROC FCMP or PROC IML declaration, a CALL statement or a call that names a function, a
/// routine, a module or a method and is therefore no variable. A call names a function when `functions.rs` or PROC FCMP
/// has it, because any other name before parentheses can be an array.
fn function_name<'tree>(
    document: &Document,
    node: Node<'tree>,
    is_defined: &dyn Fn(&str) -> bool,
) -> Option<Node<'tree>> {
    match node.kind() {
        "function_definition" | "module_definition" => node.child_by_field_name("name"),
        "call_statement" => node.child_by_field_name("routine"),
        // The word after RUN is a PROC IML module.
        "run_statement" => node.named_children(&mut node.walk()).find(|child| child.kind() != "comment"),
        // The module= option of STORE, LOAD and REMOVE names PROC IML modules.
        "option" => {
            let name = node.child_by_field_name("name")?;
            node.child_by_field_name("value").filter(|_| document.node_text(name).eq_ignore_ascii_case("module"))
        }
        "call_expression" => {
            let function = node.child_by_field_name("function")?;
            if function.kind() == "member_expression" {
                return function.child_by_field_name("member");
            }
            let name = document.node_text(function);
            (functions::signature(name).is_some() || is_defined(name)).then_some(function)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::complete;
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use crate::workspace::Workspace;
    use lsp_types::{Position, Url};

    fn labels(text: &str, position: Position) -> Vec<String> {
        let mut workspace = Workspace::default();
        let uri = Url::parse("file:///a.sas").unwrap();
        workspace
            .open
            .insert(uri.clone(), Document::new(uri.clone(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16));
        complete(&workspace, &workspace.open[&uri], position).into_iter().map(|item| item.label).collect()
    }

    #[test]
    fn completes_procedures_after_proc() {
        assert!(labels("proc so", Position::new(0, 7)).contains(&"sort".to_string()));
    }

    #[test]
    fn completes_macros_and_macro_variables() {
        let text = "%macro report(ds); %mend;\n%let year = 2024;\n%rep\n&ye";
        assert!(labels(text, Position::new(2, 4)).contains(&"%report".to_string()));
        let variables = labels(text, Position::new(3, 3));
        assert!(variables.contains(&"&year".to_string()));
        assert!(variables.contains(&"&sysdate9".to_string()));
    }

    #[test]
    fn completes_datasets_statements_and_functions() {
        let text = "data out.sales; x = 1; run;\ndata b;\n  set out.\n  y = su\n";
        assert!(labels(text, Position::new(2, 10)).contains(&"out.sales".to_string()));
        let expression = labels(text, Position::new(3, 8));
        assert!(expression.contains(&"sum".to_string()));
        assert!(labels("data a;\n  \nrun;\n", Position::new(1, 2)).contains(&"retain".to_string()));
    }

    #[test]
    fn completes_the_variables_of_data_sets_that_the_step_reads() {
        let text = "data a; set sashelp.class; bmi = weight / height**2; run;
data b;
  set a;
  x = 
run;
";
        let found = labels(text, Position::new(3, 6));
        for name in ["Name", "Age", "bmi"] {
            assert!(found.contains(&name.to_string()), "{name} in {found:?}");
        }
    }
}
