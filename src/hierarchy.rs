//! The call hierarchy of macros, FCMP functions, DS2 methods and CASL functions.

use std::collections::BTreeMap;

use lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyItem, CallHierarchyOutgoingCall, Position, Range, SymbolKind as LspKind,
    Url,
};
use serde_json::json;

use crate::analysis::{FileSymbols, Occurrence, SymbolKind};
use crate::document::Document;
use crate::navigation::{display_name, lsp_kind, occurrence_at};
use crate::text::within;
use crate::workspace::Workspace;

/// The callers of an entity by file, name and position of the caller, with the caller item and the call ranges.
type Callers = BTreeMap<(String, String, u32, u32), (CallHierarchyItem, Vec<Range>)>;

/// The kinds of entities that are called.
const CALLABLE: [SymbolKind; 4] =
    [SymbolKind::Macro, SymbolKind::Function, SymbolKind::Method, SymbolKind::CaslFunction];

/// Returns the call hierarchy item of the definition of the callable entity at a position.
pub fn prepare(workspace: &Workspace, document: &Document, position: Position) -> Option<Vec<CallHierarchyItem>> {
    let target = occurrence_at(document, position).filter(|occurrence| CALLABLE.contains(&occurrence.kind))?;
    let (uri, definition) = definition(workspace, target.kind, &target.name, &document.uri, target.scope)?;
    Some(vec![hierarchy_item(uri, definition)])
}

/// Returns the callers of an item, grouped by the definition that contains the calls or by the file for calls
/// outside any definition.
pub fn incoming(workspace: &Workspace, item: &CallHierarchyItem) -> Vec<CallHierarchyIncomingCall> {
    let Some((kind, name, scope)) = key(item) else { return Vec::new() };
    let mut calls: Callers = BTreeMap::new();
    for (uri, file) in workspace.files() {
        if scope.is_some() && *uri != item.uri {
            continue;
        }
        for call in file.named(kind, &name).filter(|occurrence| !occurrence.definition && occurrence.scope == scope) {
            let caller = file
                .definitions()
                .filter(|definition| CALLABLE.contains(&definition.kind) && within(&call.range, &definition.full_range))
                .min_by_key(|definition| definition.full_range.end.line - definition.full_range.start.line);
            if caller.is_some_and(|caller| caller.kind == kind && caller.name == name) {
                continue;
            }
            let from = match caller {
                Some(caller) => hierarchy_item(uri, caller),
                None => file_item(uri),
            };
            let key = (uri.to_string(), from.name.clone(), from.range.start.line, from.range.start.character);
            calls.entry(key).or_insert_with(|| (from, Vec::new())).1.push(call.range);
        }
    }
    calls.into_values().map(|(from, from_ranges)| CallHierarchyIncomingCall { from, from_ranges }).collect()
}

/// Returns the entities that the definition of an item calls and that the workspace defines.
pub fn outgoing(workspace: &Workspace, item: &CallHierarchyItem) -> Vec<CallHierarchyOutgoingCall> {
    let Some((kind, name, _)) = key(item) else { return Vec::new() };
    let Some((_, file)) = workspace.files().find(|(uri, _)| **uri == item.uri) else { return Vec::new() };
    let Some(caller) =
        file.named(kind, &name).find(|occurrence| occurrence.definition && occurrence.range == item.selection_range)
    else {
        return Vec::new();
    };
    let mut calls: Callees = BTreeMap::new();
    for call in &file.occurrences {
        let own_name = call.kind == kind && call.name == name;
        if CALLABLE.contains(&call.kind) && !call.definition && !own_name && within(&call.range, &caller.full_range) {
            let entry = calls.entry((call.kind, call.name.clone(), call.scope.map(range_key)));
            entry.or_insert_with(|| (call.scope, Vec::new())).1.push(call.range);
        }
    }
    calls
        .into_iter()
        .filter_map(|((kind, name, _), (scope, from_ranges))| {
            let (uri, definition) = definition(workspace, kind, &name, &item.uri, scope)?;
            Some(CallHierarchyOutgoingCall { to: hierarchy_item(uri, definition), from_ranges })
        })
        .collect()
}

/// The start and end of a range as a sortable key.
type RangeKey = (u32, u32, u32, u32);

/// The callees of a definition by kind, name and scope, with the scope and the call ranges.
type Callees = BTreeMap<(SymbolKind, String, Option<RangeKey>), (Option<Range>, Vec<Range>)>;

fn range_key(range: Range) -> RangeKey {
    (range.start.line, range.start.character, range.end.line, range.end.character)
}

/// Returns a definition of an entity, preferring one in a given file.
///
/// A definition with a scope matches only when `scope` is the same scope and the definition is in the preferred file.
fn definition<'workspace>(
    workspace: &'workspace Workspace,
    kind: SymbolKind,
    name: &str,
    preferred: &Url,
    scope: Option<Range>,
) -> Option<(&'workspace Url, &'workspace Occurrence)> {
    let mut found: Vec<(&Url, &Occurrence)> = workspace
        .files()
        .flat_map(|(uri, file): (&Url, &FileSymbols)| file.named(kind, name).map(move |occurrence| (uri, occurrence)))
        .filter(|(uri, occurrence)| {
            occurrence.definition && (occurrence.scope.is_none() || occurrence.scope == scope && *uri == preferred)
        })
        .collect();
    found.sort_by_key(|(uri, occurrence)| (*uri != preferred, uri.as_str().to_string(), occurrence.range.start));
    found.into_iter().next()
}

fn hierarchy_item(uri: &Url, definition: &Occurrence) -> CallHierarchyItem {
    CallHierarchyItem {
        name: display_name(definition),
        kind: lsp_kind(definition.kind),
        tags: None,
        detail: definition.detail.clone(),
        uri: uri.clone(),
        range: definition.full_range,
        selection_range: definition.range,
        data: Some(
            json!({ "kind": format!("{:?}", definition.kind), "name": definition.name, "scope": definition.scope }),
        ),
    }
}

fn file_item(uri: &Url) -> CallHierarchyItem {
    let name = uri.path_segments().and_then(|mut segments| segments.next_back()).unwrap_or("").to_string();
    let start = Range::new(Position::new(0, 0), Position::new(0, 0));
    CallHierarchyItem {
        name,
        kind: LspKind::FILE,
        tags: None,
        detail: None,
        uri: uri.clone(),
        range: start,
        selection_range: start,
        data: None,
    }
}

/// Returns the kind, name and scope that the data of an item records.
fn key(item: &CallHierarchyItem) -> Option<(SymbolKind, String, Option<Range>)> {
    let data = item.data.as_ref()?;
    let kind = match data.get("kind")?.as_str()? {
        "Macro" => SymbolKind::Macro,
        "Function" => SymbolKind::Function,
        "Method" => SymbolKind::Method,
        "CaslFunction" => SymbolKind::CaslFunction,
        _ => return None,
    };
    let scope = data.get("scope").and_then(|scope| serde_json::from_value(scope.clone()).ok());
    Some((kind, data.get("name")?.as_str()?.to_string(), scope))
}

#[cfg(test)]
mod tests {
    use super::{incoming, outgoing, prepare};
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use crate::workspace::Workspace;
    use lsp_types::{Position, Url};

    #[test]
    fn finds_callers_and_callees_of_macros() {
        let mut workspace = Workspace::default();
        let uri = Url::parse("file:///a.sas").unwrap();
        let text = "%macro inner; %mend inner;\n%macro outer;\n  %inner\n  %inner\n%mend outer;\n%outer\n";
        workspace
            .open
            .insert(uri.clone(), Document::new(uri.clone(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16));
        let document = &workspace.open[&uri];
        let inner = prepare(&workspace, document, Position::new(2, 4)).unwrap().remove(0);
        assert_eq!(inner.name, "%inner");
        let callers = incoming(&workspace, &inner);
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].from.name, "%outer");
        assert_eq!(callers[0].from_ranges.len(), 2);
        let outer = prepare(&workspace, document, Position::new(5, 2)).unwrap().remove(0);
        let callees = outgoing(&workspace, &outer);
        assert_eq!(callees.len(), 1);
        assert_eq!(callees[0].to.name, "%inner");
        assert_eq!(incoming(&workspace, &outer)[0].from.name, "a.sas");
    }

    #[test]
    fn finds_calls_of_ds2_methods_inside_their_program() {
        let mut workspace = Workspace::default();
        let text = "data out;\n  method run(); z = twice(1); end;\n  method twice(double v) returns double; return v * 2; end;\nenddata;\nrun;\n";
        for name in ["a.ds2", "b.ds2"] {
            let uri = Url::parse(&format!("file:///{name}")).unwrap();
            let document = Document::new(uri.clone(), Dialect::Ds2, 1, text.to_string(), Encoding::Utf16);
            workspace.open.insert(uri, document);
        }
        let document = &workspace.open[&Url::parse("file:///a.ds2").unwrap()];
        let run = prepare(&workspace, document, Position::new(1, 10)).unwrap().remove(0);
        let callees = outgoing(&workspace, &run);
        assert_eq!(callees.len(), 1);
        assert_eq!(callees[0].to.uri, document.uri);
        let twice = callees[0].to.clone();
        let callers = incoming(&workspace, &twice);
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].from.uri, document.uri);
    }
}
