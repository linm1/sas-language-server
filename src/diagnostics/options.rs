//! SAS034, the unknown option of a PROC statement, as `docs/validation/PROCEDURE_OPTIONS.md` describes it.

use tree_sitter::Node;

use super::Finding;
use crate::document::Document;
use crate::procedures;
use crate::settings::Settings;
use crate::workspace::Workspace;

/// Appends a warning for each name directly in a PROC statement that is no option of its procedure.
pub(super) fn unknown_options(workspace: &Workspace, document: &Document, statement: Node, found: &mut Vec<Finding>) {
    if !workspace.settings.diagnostics.procedure_options || statement.has_error() {
        return;
    }
    let Some(name) = statement.child_by_field_name("name") else { return };
    let name = document.node_text(name);
    let Some(procedure) = procedures::find(name).filter(|procedure| procedure.reviewed) else { return };
    let known = |option: &str| procedure.has_option(option) || is_accepted(&workspace.settings, name, option);
    let mut report = |node: Node| {
        let option = document.node_text(node);
        found.push(Finding::new(
            "SAS034",
            document.node_range(node),
            format!("PROC {} has no option {option}", name.to_ascii_uppercase()),
            "Correct the option name, or add it to the procedureOptions setting when SAS accepts it.",
        ));
    };

    let mut cursor = statement.walk();
    // The children after PROC and the name of the procedure, which a comment can separate.
    let mut children: Vec<Node> =
        statement.children(&mut cursor).filter(|child| child.kind() != "comment").skip(2).collect();
    // The grammar reads the `%*` of a macro comment as two operators, and no name from there on is checked.
    let macro_comment = children.windows(2).position(|pair| {
        pair[0].end_byte() == pair[1].start_byte()
            && document.node_text(pair[0]) == "%"
            && document.node_text(pair[1]) == "*"
    });
    children.truncate(macro_comment.unwrap_or(children.len()));
    let value_parts = value_parts(document, &children);
    // Macro code of the statement can end with the start of a value, so a bare name after it can be a value.
    let mut after_macro = false;
    // A bare name after a reported name can belong to the reported name.
    let mut after_reported = false;
    for (index, &node) in children.iter().enumerate() {
        let text = document.node_text(node);
        let previous = index.checked_sub(1).map(|index| children[index]);
        let next = children.get(index + 1).copied();
        match node.kind() {
            // The names after a slash are not checked.
            "operator" if text == "/" => break,
            "option" => {
                let Some(name) = node.child_by_field_name("name") else { continue };
                let text = document.node_text(name);
                after_reported = false;
                // A quoted name is not checked, and a `%` or `&` in it is not macro code.
                if name.kind() == "string" {
                    continue;
                }
                if text.contains(['&', '%']) {
                    after_macro = true;
                } else if !known(text) {
                    report(name);
                    after_reported = true;
                }
            }
            // A bare word that is a keyword of the grammar has the word as its kind.
            "identifier" | "data" | "out" | "base" | "dupout" | "outest" | "outstat" => {
                if known(text) {
                    after_reported = false;
                } else if !(after_macro || after_reported || is_part_of_value(document, node, previous, next)) {
                    report(node);
                    after_reported = true;
                }
            }
            "macro_if_statement" | "macro_do_statement" => after_macro = true,
            // Macro code in a value, as in `0 to &last`, is not macro code of the statement.
            "macro_variable" | "macro_call" | "compound_name" | "qualified_name" => {
                after_macro |= text.contains(['&', '%']) && !value_parts[index];
            }
            _ => {}
        }
    }
}

/// Returns true when the procedureOptions setting has an option for a procedure, without letter case and without the `=`
/// at the end of a name of the setting.
fn is_accepted(settings: &Settings, procedure: &str, option: &str) -> bool {
    let mut lists = settings.procedure_options.iter().filter(|(name, _)| name.eq_ignore_ascii_case(procedure));
    lists.any(|(_, names)| names.iter().any(|name| name.strip_suffix('=').unwrap_or(name).eq_ignore_ascii_case(option)))
}

/// Returns true for a bare name that the nodes around it show to be a part of a value, such as `G` in `sortsize=25G`,
/// `to` in `timelist=0 to 20` and the names of `a*b`.
fn is_part_of_value(document: &Document, node: Node, previous: Option<Node>, next: Option<Node>) -> bool {
    let operator = |node: Node| is_joining_operator(document, node);
    let in_list = |node_after: Node| {
        is_list_word(document, node) && (node_after.kind() == "number" || is_macro_reference(document, node_after))
    };
    previous.is_some_and(|before| operator(before) || splits_from(before, node))
        || next.is_some_and(|after| operator(after) || in_list(after))
}

/// Returns for each node whether the nodes before it show it to be a part of a value, such as `&unit` in
/// `sortsize=25&unit`, `&last` in `timelist=0 to &last` and `&x` in `maxtime=2*&x`. Each node is read once, because a
/// list can be long.
fn value_parts(document: &Document, nodes: &[Node]) -> Vec<bool> {
    let mut parts = Vec::with_capacity(nodes.len());
    for (index, &node) in nodes.iter().enumerate() {
        let part = match &nodes[..index] {
            [.., last] if splits_from(*last, node) => true,
            // An operator other than a slash continues the value or the list that stands before it.
            [.., value, operator] if is_joining_operator(document, *operator) => {
                is_value(document, *value, parts[index - 2])
            }
            // Such an operator is itself a part of it, which a second operator reads, as in `0 , -&x`.
            [.., value] if is_joining_operator(document, node) => is_value(document, *value, parts[index - 1]),
            [.., word] => is_macro_reference(document, node) && is_list_word(document, *word),
            [] => false,
        };
        parts.push(part);
    }
    parts
}

/// Returns true for an operator other than a slash.
fn is_joining_operator(document: &Document, node: Node) -> bool {
    node.kind() == "operator" && document.node_text(node) != "/"
}

/// Returns true for a node that an operator after it continues, which is a value, `to`, `by` or a part of a value.
fn is_value(document: &Document, node: Node, part: bool) -> bool {
    part || matches!(node.kind(), "option" | "number" | "string") || is_list_word(document, node)
}

/// Returns true when a node starts directly after an option with a value, a number or a string, so that it is the rest
/// of a value that the grammar splits.
fn splits_from(before: Node, node: Node) -> bool {
    matches!(before.kind(), "option" | "number" | "string") && before.end_byte() == node.start_byte()
}

/// Returns true for `to` and `by`, which join the elements of a list.
fn is_list_word(document: &Document, node: Node) -> bool {
    ["to", "by"].iter().any(|word| document.node_text(node).eq_ignore_ascii_case(word))
}

/// Returns true for a macro variable reference or a macro call, also one that text follows, such as `&n.00`.
fn is_macro_reference(document: &Document, node: Node) -> bool {
    matches!(node.kind(), "macro_variable" | "macro_call" | "compound_name" | "qualified_name")
        && document.node_text(node).starts_with(['&', '%'])
}
