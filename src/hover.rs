//! Hover text for macros, macro variables, functions, procedures, statements, formats and data sets.

use lsp_types::{Hover, HoverContents, MarkupContent, MarkupKind, Position};
use tree_sitter::Node;

use crate::analysis::{Occurrence, SymbolKind, format_name};
use crate::builtins;
use crate::document::Document;
use crate::functions;
use crate::navigation::{display_name, occurrence_at};
use crate::study::Catalogs;
use crate::workspace::Workspace;

/// Returns the hover text at a position.
pub fn hover(workspace: &Workspace, document: &Document, position: Position) -> Option<Hover> {
    let offset = document.offset(position);
    let leaf = document.leaf_at(offset);
    let (value, node) = if let Some(occurrence) = occurrence_at(document, position) {
        (entity(workspace, document, occurrence)?, None)
    } else {
        keyword(document, leaf).map(|value| (value, Some(leaf)))?
    };
    Some(Hover {
        contents: HoverContents::Markup(MarkupContent { kind: MarkupKind::Markdown, value }),
        range: node.map(|node| document.node_range(node)),
    })
}

/// Returns the hover text of a named entity from its definitions or from the built-in descriptions.
fn entity(workspace: &Workspace, document: &Document, occurrence: &Occurrence) -> Option<String> {
    let definitions: Vec<(&lsp_types::Url, &Occurrence)> = workspace
        .files()
        .flat_map(|(uri, file)| file.named(occurrence.kind, &occurrence.name).map(move |definition| (uri, definition)))
        .filter(|(uri, definition)| {
            definition.definition
                && (definition.scope.is_none() && occurrence.scope.is_none()
                    || definition.scope == occurrence.scope && **uri == document.uri)
        })
        .collect();
    let columns =
        if occurrence.kind == SymbolKind::Dataset { columns(workspace, &occurrence.name) } else { String::new() };
    if let Some((uri, definition)) = definitions.iter().find(|(uri, _)| **uri == document.uri).or(definitions.first()) {
        let mut text =
            format!("```sas\n{}\n```\n", definition.detail.clone().unwrap_or_else(|| display_name(definition)));
        if let Some(documentation) = &definition.documentation {
            text.push_str(&format!("\n{documentation}\n"));
        }
        let file = uri.path_segments().and_then(|mut segments| segments.next_back()).unwrap_or("");
        text.push_str(&format!(
            "\n{} defined in `{file}` line {}",
            capitalise(definition.kind.describe()),
            definition.range.start.line + 1
        ));
        if definitions.len() > 1 {
            text.push_str(&format!(", and {} more definitions", definitions.len() - 1));
        }
        text.push_str(&columns);
        return Some(text);
    }
    let name = occurrence.name.as_str();
    match occurrence.kind {
        SymbolKind::Macro => builtins::macro_function(&format!("%{name}"))
            .map(|function| format!("```sas\n{}\n```\n{}", function.signature(), function.description))
            .or_else(|| {
                builtins::keyword(builtins::MACRO_STATEMENTS, &format!("%{name}"))
                    .map(|keyword| keyword.description.to_string())
            })
            .or_else(|| catalog_macro(workspace, name))
            .or_else(|| {
                Some(format!(
                    "Macro `%{}`, not defined in the workspace. It may be an autocall macro.",
                    occurrence.display
                ))
            }),
        SymbolKind::MacroVariable => builtins::keyword(builtins::AUTOMATIC_MACRO_VARIABLES, name)
            .map(|keyword| format!("Automatic macro variable `&{}`\n\n{}", name.to_uppercase(), keyword.description)),
        SymbolKind::Function => builtins::function(name)
            .or_else(|| builtins::call_routine(name))
            .map(|function| format!("```sas\n{}\n```\n{}", function.signature(), function.description))
            .or_else(|| {
                // A CALL routine with the name of a function has other parameters, as RANNOR.
                let leaf = document.leaf_at(document.offset(occurrence.range.start));
                let routine = leaf.parent().is_some_and(|parent| parent.kind() == "call_statement");
                functions::signature(name).filter(|_| !routine).map(|signature| format!("```sas\n{signature}\n```"))
            }),
        SymbolKind::Format => builtins::keyword(builtins::FORMATS, &format_name(name))
            .map(|format| format!("Format `{}`\n\n{}", occurrence.display.to_uppercase(), format.description)),
        SymbolKind::Dataset => {
            Some(format!("Data set `{}`, not created in the workspace.{columns}", occurrence.name.to_uppercase()))
        }
        _ => None,
    }
}

/// Returns the hover text of a macro of a catalogue.
fn catalog_macro(workspace: &Workspace, name: &str) -> Option<String> {
    let catalogs = Catalogs::of_settings(&workspace.settings, &workspace.roots);
    let entry = catalogs.find(name)?;
    let description = entry.description.as_ref().map(|text| format!("\n{text}\n")).unwrap_or_default();
    Some(format!("```sas\n{}\n```\n{description}\nMacro of a macro catalogue", entry.signature()))
}

/// The largest number of variables that the hover text of a data set lists.
const SHOWN_COLUMNS: usize = 40;

/// Returns a paragraph that lists the variables of a data set, or an empty text when none are known.
fn columns(workspace: &Workspace, name: &str) -> String {
    let columns = workspace.columns(name);
    if columns.is_empty() {
        return String::new();
    }
    let shown: Vec<&str> = columns.iter().take(SHOWN_COLUMNS).map(String::as_str).collect();
    let more = columns.len().saturating_sub(SHOWN_COLUMNS);
    let tail = if more > 0 { format!(" and {more} more") } else { String::new() };
    format!("\n\nVariables: {}{tail}", shown.join(", "))
}

/// Returns the hover text of a statement keyword or procedure name under the cursor.
fn keyword(document: &Document, leaf: Node) -> Option<String> {
    let text = document.node_text(leaf).to_ascii_lowercase();
    let parent = leaf.parent()?;
    if parent.kind() == "proc_statement" && parent.child_by_field_name("name") == Some(leaf)
        || matches!(parent.kind(), "proc_sql" | "proc_iml" | "proc_ds2" | "proc_cas")
            && parent.child_by_field_name("name") == Some(leaf)
    {
        let procedure = builtins::keyword(builtins::PROCEDURES, &text)?;
        return Some(format!("**PROC {}**\n\n{}", text.to_uppercase(), procedure.description));
    }
    if leaf.is_named() && !(parent.kind() == "generic_statement" && parent.child_by_field_name("name") == Some(leaf)) {
        return None;
    }
    let lists = [
        builtins::DATA_STEP_STATEMENTS,
        builtins::GLOBAL_STATEMENTS,
        builtins::PROCEDURE_STATEMENTS,
        builtins::MACRO_STATEMENTS,
    ];
    let found = lists.iter().find_map(|list| builtins::keyword(list, &text))?;
    Some(format!("**{}**\n\n{}", text.to_uppercase(), found.description))
}

/// Returns a text with an upper case first letter.
fn capitalise(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map(|first| first.to_uppercase().chain(characters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::hover;
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use crate::workspace::Workspace;
    use lsp_types::{HoverContents, Position, Url};

    fn text_at(source: &str, position: Position) -> Option<String> {
        let mut workspace = Workspace::default();
        let uri = Url::parse("file:///a.sas").unwrap();
        workspace
            .open
            .insert(uri.clone(), Document::new(uri.clone(), Dialect::Sas, 1, source.to_string(), Encoding::Utf16));
        hover(&workspace, &workspace.open[&uri], position).map(|hover| match hover.contents {
            HoverContents::Markup(markup) => markup.value,
            _ => String::new(),
        })
    }

    #[test]
    fn describes_macros_functions_procedures_and_statements() {
        let source = "* Adds one.;\n%macro inc(x); %eval(&x + 1) %mend;\ndata a; set b; y = substr(s, 1, 2); run;\nproc sort data=a; by y; run;\n";
        let macro_text = text_at(source, Position::new(1, 8)).unwrap();
        assert!(macro_text.contains("%inc(x)") && macro_text.contains("Adds one."));
        assert!(text_at(source, Position::new(2, 21)).unwrap().contains("SUBSTR(string, position <, length>)"));
        assert!(text_at(source, Position::new(3, 6)).unwrap().contains("PROC SORT"));
        assert!(text_at(source, Position::new(2, 9)).unwrap().contains("**SET**"));
        assert!(text_at(source, Position::new(1, 17)).unwrap().contains("%EVAL"));
    }

    #[test]
    fn lists_the_variables_of_data_sets() {
        let source = "data a; set sashelp.class(keep=name age); bmi = 1; run;
proc print data=a; run;
";
        assert!(text_at(source, Position::new(1, 16)).unwrap().contains("Variables: Name, Age, bmi"));
        assert!(text_at(source, Position::new(0, 21)).unwrap().contains("Variables: Name, Sex, Age, Height, Weight"));
    }
}
