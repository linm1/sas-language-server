//! Go to definition, references, document highlights, rename and workspace symbols.

use std::collections::HashMap;

use lsp_types::{
    DocumentHighlight, DocumentHighlightKind, Location, Position, PrepareRenameResponse, Range, SymbolInformation,
    TextEdit, Url, WorkspaceEdit,
};

use crate::analysis::{Occurrence, SymbolKind};
use crate::document::Document;
use crate::text::contains;
use crate::workspace::Workspace;

/// Returns the occurrence whose name contains a position, preferring the shortest one.
pub fn occurrence_at(document: &Document, position: Position) -> Option<&Occurrence> {
    document.symbols.occurrences.iter().filter(|occurrence| contains(&occurrence.range, position)).min_by_key(
        |occurrence| (occurrence.range.end.line - occurrence.range.start.line, occurrence.range.end.character),
    )
}

/// Returns true when an occurrence in a file names the same entity as a target occurrence in the target file.
///
/// A scoped entity, such as a macro parameter or an array, matches only in the same file and the same scope.
fn same_entity(target: &Occurrence, target_uri: &Url, occurrence: &Occurrence, uri: &Url) -> bool {
    if occurrence.kind != target.kind || occurrence.name != target.name {
        return false;
    }
    match (&target.scope, &occurrence.scope) {
        (None, None) => true,
        (Some(left), Some(right)) => left == right && uri == target_uri,
        _ => false,
    }
}

/// Returns every occurrence in the workspace of the entity of a target occurrence.
fn occurrences<'workspace>(
    workspace: &'workspace Workspace,
    uri: &Url,
    target: &Occurrence,
) -> Vec<(&'workspace Url, &'workspace Occurrence)> {
    let mut found: Vec<_> = workspace
        .files()
        .flat_map(|(file, symbols)| symbols.named(target.kind, &target.name).map(move |occurrence| (file, occurrence)))
        .filter(|(file, occurrence)| same_entity(target, uri, occurrence, file))
        .collect();
    found.sort_by_key(|(file, occurrence)| (file.as_str(), occurrence.range.start));
    found
}

/// Returns the definitions of the entity at a position. Definitions in the same file come first, and a macro variable
/// resolves to the definitions of its own file when it has any.
pub fn definition(workspace: &Workspace, document: &Document, position: Position) -> Vec<Location> {
    let Some(target) = occurrence_at(document, position) else { return Vec::new() };
    let definitions: Vec<_> = occurrences(workspace, &document.uri, target)
        .into_iter()
        .filter(|(_, occurrence)| occurrence.definition)
        .collect();
    let local: Vec<_> = definitions.iter().filter(|(uri, _)| **uri == document.uri).cloned().collect();
    let chosen = if !local.is_empty() && target.kind == SymbolKind::MacroVariable { local } else { definitions };
    let mut locations: Vec<Location> =
        chosen.into_iter().map(|(uri, occurrence)| Location::new(uri.clone(), occurrence.range)).collect();
    locations.sort_by_key(|location| location.uri != document.uri);
    locations
}

/// Returns the references of the entity at a position, with or without its definitions.
pub fn references(workspace: &Workspace, document: &Document, position: Position, declarations: bool) -> Vec<Location> {
    let Some(target) = occurrence_at(document, position) else { return Vec::new() };
    occurrences(workspace, &document.uri, target)
        .into_iter()
        .filter(|(_, occurrence)| declarations || !occurrence.definition)
        .map(|(uri, occurrence)| Location::new(uri.clone(), occurrence.range))
        .collect()
}

/// Returns the occurrences in the same document of the entity at a position.
pub fn highlights(document: &Document, position: Position) -> Vec<DocumentHighlight> {
    let Some(target) = occurrence_at(document, position) else { return Vec::new() };
    document
        .symbols
        .occurrences
        .iter()
        .filter(|occurrence| same_entity(target, &document.uri, occurrence, &document.uri))
        .map(|occurrence| DocumentHighlight {
            range: occurrence.range,
            kind: Some(if occurrence.definition { DocumentHighlightKind::WRITE } else { DocumentHighlightKind::READ }),
        })
        .collect()
}

/// Returns the range of the name at a position when the entity has a definition in the workspace.
pub fn prepare_rename(
    workspace: &Workspace,
    document: &Document,
    position: Position,
) -> Result<PrepareRenameResponse, String> {
    let target = occurrence_at(document, position).ok_or("There is no symbol at the cursor.")?;
    let defined = occurrences(workspace, &document.uri, target).iter().any(|(_, occurrence)| occurrence.definition);
    if !defined {
        return Err(format!("The {} {} has no definition in the workspace.", target.kind.describe(), target.display));
    }
    Ok(PrepareRenameResponse::RangeWithPlaceholder { range: target.range, placeholder: target.display.clone() })
}

/// Returns the edits that rename every occurrence of the entity at a position.
pub fn rename(
    workspace: &Workspace,
    document: &Document,
    position: Position,
    new_name: &str,
) -> Result<WorkspaceEdit, String> {
    prepare_rename(workspace, document, position)?;
    let target = occurrence_at(document, position).ok_or("There is no symbol at the cursor.")?;
    validate_name(target.kind, new_name)?;
    let mut changes: HashMap<Url, Vec<TextEdit>> = HashMap::new();
    for (uri, occurrence) in occurrences(workspace, &document.uri, target) {
        let text = match (target.kind, occurrence.display.split_once('.'), new_name.contains('.')) {
            (SymbolKind::Dataset, Some((library, _)), false) => format!("{library}.{new_name}"),
            _ => new_name.to_string(),
        };
        changes.entry(uri.clone()).or_default().push(TextEdit::new(occurrence.range, text));
    }
    Ok(WorkspaceEdit { changes: Some(changes), ..WorkspaceEdit::default() })
}

/// Checks that a new name is a valid name for an entity kind.
fn validate_name(kind: SymbolKind, name: &str) -> Result<(), String> {
    let valid_part = |part: &str| {
        let mut characters = part.chars();
        characters.next().is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
            && part.len() <= 32
    };
    let valid = match kind {
        SymbolKind::Dataset => match name.split_once('.') {
            Some((library, member)) => valid_part(library) && library.len() <= 8 && valid_part(member),
            None => valid_part(name),
        },
        SymbolKind::Format => {
            valid_part(name.strip_prefix('$').unwrap_or(name)) && !name.ends_with(|c: char| c.is_ascii_digit())
        }
        SymbolKind::Library | SymbolKind::Fileref => valid_part(name) && name.len() <= 8,
        _ => valid_part(name),
    };
    if valid { Ok(()) } else { Err(format!("{name} is not a valid name for a {}.", kind.describe())) }
}

/// Returns the global definitions of the workspace whose names contain a query, ignoring letter case.
pub fn workspace_symbols(workspace: &Workspace, query: &str) -> Vec<SymbolInformation> {
    let query = query.to_ascii_lowercase();
    let mut symbols = Vec::new();
    for (uri, file) in workspace.files() {
        for occurrence in file.definitions().filter(|occurrence| occurrence.scope.is_none()) {
            if !occurrence.name.contains(&query) {
                continue;
            }
            #[allow(deprecated)]
            symbols.push(SymbolInformation {
                name: display_name(occurrence),
                kind: lsp_kind(occurrence.kind),
                tags: None,
                deprecated: None,
                location: Location::new(uri.clone(), occurrence.range),
                container_name: Some(occurrence.kind.describe().to_string()),
            });
        }
    }
    symbols.sort_by(|left, right| left.name.cmp(&right.name));
    symbols.truncate(500);
    symbols
}

/// Returns the name of a definition as an editor shows it, with `%` before a macro and `&` before a macro variable.
pub fn display_name(occurrence: &Occurrence) -> String {
    match occurrence.kind {
        SymbolKind::Macro => format!("%{}", occurrence.display),
        SymbolKind::MacroVariable => format!("&{}", occurrence.display),
        _ => occurrence.display.clone(),
    }
}

/// Returns the LSP symbol kind of an entity kind.
pub fn lsp_kind(kind: SymbolKind) -> lsp_types::SymbolKind {
    match kind {
        SymbolKind::Macro => lsp_types::SymbolKind::FUNCTION,
        SymbolKind::MacroVariable => lsp_types::SymbolKind::VARIABLE,
        SymbolKind::Dataset => lsp_types::SymbolKind::STRUCT,
        SymbolKind::Library => lsp_types::SymbolKind::PACKAGE,
        SymbolKind::Fileref => lsp_types::SymbolKind::FILE,
        SymbolKind::Format => lsp_types::SymbolKind::ENUM,
        SymbolKind::Function => lsp_types::SymbolKind::FUNCTION,
        SymbolKind::Label => lsp_types::SymbolKind::KEY,
        SymbolKind::Array => lsp_types::SymbolKind::ARRAY,
        SymbolKind::Method => lsp_types::SymbolKind::METHOD,
        SymbolKind::Package => lsp_types::SymbolKind::PACKAGE,
        SymbolKind::Thread => lsp_types::SymbolKind::CLASS,
        SymbolKind::Variable => lsp_types::SymbolKind::VARIABLE,
        SymbolKind::CaslFunction => lsp_types::SymbolKind::FUNCTION,
    }
}

/// Returns true when a range lies inside a scope, or when there is no scope.
pub fn in_scope(scope: Option<&Range>, position: Position) -> bool {
    scope.is_none_or(|scope| contains(scope, position))
}

#[cfg(test)]
mod tests {
    use super::{definition, highlights, references, rename};
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use crate::workspace::Workspace;
    use lsp_types::{Position, Url};

    fn workspace(files: &[(&str, &str)]) -> Workspace {
        let mut workspace = Workspace::default();
        for (name, text) in files {
            let uri = Url::parse(&format!("file:///{name}")).unwrap();
            let document = Document::new(uri.clone(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16);
            workspace.open.insert(uri, document);
        }
        workspace
    }

    #[test]
    fn finds_definitions_and_references_across_files() {
        let workspace = workspace(&[
            ("lib.sas", "%macro report(ds);\n  proc print data=&ds; run;\n%mend report;\n"),
            ("main.sas", "%report(a)\n%report(b)\n"),
        ]);
        let main = &workspace.open[&Url::parse("file:///main.sas").unwrap()];
        let found = definition(&workspace, main, Position::new(1, 3));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].uri.path(), "/lib.sas");
        assert_eq!(found[0].range.start, Position::new(0, 7));
        assert_eq!(references(&workspace, main, Position::new(0, 2), false).len(), 3);
        assert_eq!(references(&workspace, main, Position::new(0, 2), true).len(), 4);
    }

    #[test]
    fn renames_scoped_macro_parameters_only_inside_their_macro() {
        let workspace = workspace(&[("a.sas", "%let ds = x;\n%macro m(ds);\n  %put &ds;\n%mend;\n%put &ds;\n")]);
        let document = &workspace.open[&Url::parse("file:///a.sas").unwrap()];
        assert_eq!(highlights(document, Position::new(2, 9)).len(), 2);
        let edit = rename(&workspace, document, Position::new(2, 9), "table").unwrap();
        let edits = &edit.changes.unwrap()[&document.uri];
        assert_eq!(edits.len(), 2);
        assert!(edits.iter().all(|edit| edit.range.start.line == 1 || edit.range.start.line == 2));
        assert!(rename(&workspace, document, Position::new(2, 9), "1x").is_err());
    }
}
