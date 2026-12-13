//! Inlay hints with the parameter names of positional arguments in calls of the macros of the workspace.

use lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Range};
use tree_sitter::Node;

use crate::document::Document;
use crate::signature::macro_parameters;
use crate::workspace::Workspace;

/// Returns a hint before each positional argument of a macro call in a range, with the name of its parameter. An
/// argument whose text is the parameter name gets no hint.
pub fn inlay_hints(workspace: &Workspace, document: &Document, range: Range) -> Vec<InlayHint> {
    let start = document.offset(range.start);
    let end = document.offset(range.end);
    let mut hints = Vec::new();
    let mut stack = vec![document.tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.end_byte() < start || node.start_byte() > end {
            continue;
        }
        if node.kind() == "macro_call" {
            call_hints(workspace, document, node, &mut hints);
        }
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
    }
    hints.sort_by_key(|hint| hint.position);
    hints
}

fn call_hints(workspace: &Workspace, document: &Document, call: Node, hints: &mut Vec<InlayHint>) {
    let (Some(name), Some(arguments)) = (call.child_by_field_name("name"), call.child_by_field_name("arguments"))
    else {
        return;
    };
    let name = document.node_text(name).trim_start_matches('%');
    let Some(parameters) = macro_parameters(workspace, name) else { return };
    let positional: Vec<&String> = parameters.iter().filter(|parameter| !parameter.contains('=')).collect();
    let mut cursor = arguments.walk();
    let values = arguments
        .named_children(&mut cursor)
        .filter(|argument| argument.kind() == "macro_argument" && argument.child_by_field_name("name").is_none());
    for (argument, parameter) in values.zip(positional) {
        if document.node_text(argument).trim().eq_ignore_ascii_case(parameter) {
            continue;
        }
        hints.push(InlayHint {
            position: document.lines.position(argument.start_byte(), &document.text),
            label: InlayHintLabel::String(format!("{parameter}:")),
            kind: Some(InlayHintKind::PARAMETER),
            text_edits: None,
            tooltip: None,
            padding_left: None,
            padding_right: Some(true),
            data: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::inlay_hints;
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use crate::workspace::Workspace;
    use lsp_types::{InlayHintLabel, Position, Range, Url};

    #[test]
    fn names_positional_macro_arguments() {
        let mut workspace = Workspace::default();
        let uri = Url::parse("file:///a.sas").unwrap();
        let text = "%macro rpt(ds, title, by=); %mend;\n%rpt(sales, title, by=region)\n";
        workspace
            .open
            .insert(uri.clone(), Document::new(uri.clone(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16));
        let hints =
            inlay_hints(&workspace, &workspace.open[&uri], Range::new(Position::new(0, 0), Position::new(3, 0)));
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].position, Position::new(1, 5));
        assert!(matches!(&hints[0].label, InlayHintLabel::String(label) if label == "ds:"));
    }
}
