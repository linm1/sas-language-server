//! Document symbols, folding ranges and selection ranges, which follow the shape of the tree.

use lsp_types::{DocumentSymbol, FoldingRange, FoldingRangeKind, Position, SelectionRange, SymbolKind};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, QueryCursor, Tree};

use crate::analysis::{collapse, shorten};
use crate::document::Document;
use crate::language::Dialect;

/// Returns the outline of a document: steps, macro definitions, functions, formats and global statements, and the
/// programs, methods and functions of DS2 and CASL code.
pub fn document_symbols(document: &Document) -> Vec<DocumentSymbol> {
    let mut symbols = Vec::new();
    let view = View { text: &document.text, offset: 0 };
    outline(document, &view, document.tree.root_node(), &mut symbols);
    symbols
}

/// The text of a tree and its byte offset in the document, which is not zero for an embedded program.
struct View<'text> {
    text: &'text str,
    offset: usize,
}

impl View<'_> {
    fn text(&self, node: Node) -> String {
        self.text[node.byte_range()].to_string()
    }

    fn range(&self, document: &Document, node: Node) -> lsp_types::Range {
        document.range(self.offset + node.start_byte()..self.offset + node.end_byte())
    }
}

/// Appends the symbols of the descendants of a node.
fn outline(document: &Document, view: &View, node: Node, symbols: &mut Vec<DocumentSymbol>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(child.kind(), "ds2_code" | "casl_code") && view.offset == 0 {
            if let Some(program) = document.embedded.iter().find(|program| program.offset == child.start_byte()) {
                let embedded = View { text: &program.text, offset: program.offset };
                outline(document, &embedded, program.tree.root_node(), symbols);
            }
            continue;
        }
        match describe(view, child) {
            Some((name, detail, kind, selection)) => {
                let mut children = Vec::new();
                outline(document, view, child, &mut children);
                #[allow(deprecated)]
                symbols.push(DocumentSymbol {
                    name,
                    detail,
                    kind,
                    tags: None,
                    deprecated: None,
                    range: view.range(document, child),
                    selection_range: view.range(document, selection),
                    children: (!children.is_empty()).then_some(children),
                });
            }
            None => outline(document, view, child, symbols),
        }
    }
}

/// Returns the name, detail, kind and name node of the symbol of a node, or nothing for a node without a symbol.
fn describe<'tree>(view: &View, node: Node<'tree>) -> Option<(String, Option<String>, SymbolKind, Node<'tree>)> {
    let text = |node: Node| view.text(node);
    let field = |name: &str| node.child_by_field_name(name);
    match node.kind() {
        "data_program" | "thread_program" | "package_program" => {
            let keyword = node.kind().trim_end_matches("_program").to_uppercase();
            let name = field("name");
            let title = name.map(|name| format!("{keyword} {}", text(name))).unwrap_or(keyword);
            let kind = if node.kind() == "data_program" { SymbolKind::STRUCT } else { SymbolKind::CLASS };
            Some((title, None, kind, name.unwrap_or(node)))
        }
        "method_definition" => {
            let name = field("name")?;
            let parameters = field("parameters").map(|list| collapse(&text(list))).unwrap_or_default();
            Some((format!("{}{parameters}", text(name)), None, SymbolKind::METHOD, name))
        }
        "source_block" => {
            let name = field("name")?;
            Some((format!("SOURCE {}", text(name)), None, SymbolKind::STRING, name))
        }
        "data_step" => {
            let statement = node.named_child(0).filter(|child| child.kind() == "data_statement")?;
            let mut cursor = statement.walk();
            let names: Vec<String> = statement
                .children_by_field_name("dataset", &mut cursor)
                .map(|dataset| collapse(&text(dataset)))
                .collect();
            let name = if names.is_empty() { "DATA".to_string() } else { format!("DATA {}", names.join(" ")) };
            Some((shorten(&name), None, SymbolKind::STRUCT, statement))
        }
        "proc_step" => {
            let mut cursor = node.walk();
            let statement = node.named_children(&mut cursor).find(|child| child.kind() == "proc_statement")?;
            let name = statement.child_by_field_name("name").map(text).unwrap_or_default();
            let detail = shorten(&text(statement));
            Some((format!("PROC {}", name.to_uppercase()), Some(detail), SymbolKind::MODULE, statement))
        }
        "proc_sql" | "proc_iml" | "proc_ds2" | "proc_cas" => {
            let name = field("name").map(text).unwrap_or_default();
            Some((format!("PROC {}", name.to_uppercase()), None, SymbolKind::MODULE, field("name").unwrap_or(node)))
        }
        "macro_definition" => {
            let name = field("name")?;
            let parameters = field("parameters").map(|list| collapse(&text(list))).unwrap_or_default();
            Some((format!("%{}{}", text(name), parameters), None, SymbolKind::FUNCTION, name))
        }
        "function_definition" | "module_definition" => {
            let name = field("name")?;
            Some((text(name), None, SymbolKind::FUNCTION, name))
        }
        "compute_block" => {
            let target = field("target").map(text).unwrap_or_default();
            Some((
                format!("COMPUTE {target}").trim().to_string(),
                None,
                SymbolKind::EVENT,
                field("target").unwrap_or(node),
            ))
        }
        "value_statement" => {
            let name = field("name")?;
            let kind = field("kind").map(|kind| text(kind).to_uppercase()).unwrap_or_default();
            Some((format!("{kind} {}", text(name)), None, SymbolKind::ENUM, name))
        }
        "create_table_statement" | "create_view_statement" => {
            let name = field("name")?;
            Some((collapse(&text(name)), None, SymbolKind::STRUCT, name))
        }
        "macro_let_statement" => {
            let name = field("name")?;
            let value = field("value").map(|value| shorten(&text(value)));
            Some((format!("&{}", text(name)), value, SymbolKind::VARIABLE, name))
        }
        "libname_statement" => {
            let name = field("libref")?;
            Some((text(name), Some(shorten(&text(node))), SymbolKind::PACKAGE, name))
        }
        "filename_statement" => {
            let name = field("fileref")?;
            Some((text(name), Some(shorten(&text(node))), SymbolKind::FILE, name))
        }
        "labeled_statement" => {
            let label = field("label")?;
            Some((text(label), None, SymbolKind::KEY, label))
        }
        _ => None,
    }
}

/// Returns the folding ranges of the folds query of a document and of its embedded programs.
pub fn folding_ranges(document: &Document) -> Vec<FoldingRange> {
    let mut ranges = Vec::new();
    folds(document, document.dialect, &document.tree, &document.text, 0, &mut ranges);
    for program in &document.embedded {
        folds(document, program.dialect, &program.tree, &program.text, program.offset, &mut ranges);
    }
    ranges.sort_by_key(|range| (range.start_line, range.end_line));
    ranges.dedup_by_key(|range| (range.start_line, range.end_line));
    ranges
}

/// Appends the folding ranges of one tree whose text starts at a byte offset of the document.
fn folds(
    document: &Document,
    dialect: Dialect,
    tree: &Tree,
    text: &str,
    offset: usize,
    ranges: &mut Vec<FoldingRange>,
) {
    let query = &dialect.queries().folds;
    let mut cursor = QueryCursor::new();
    let mut captures = cursor.captures(query, tree.root_node(), text.as_bytes());
    while let Some((found, index)) = captures.next() {
        let node = found.captures()[*index].node;
        let start = document.lines.position(offset + node.start_byte(), &document.text);
        let mut end = document.lines.position(offset + node.end_byte(), &document.text);
        if end.character == 0 && end.line > start.line {
            end.line -= 1;
        }
        if end.line > start.line {
            ranges.push(FoldingRange {
                start_line: start.line,
                start_character: None,
                end_line: end.line,
                end_character: None,
                kind: (node.kind() == "comment").then_some(FoldingRangeKind::Comment),
                collapsed_text: None,
            });
        }
    }
}

/// Returns, for each position, the chain of enclosing node ranges from the innermost node outwards.
pub fn selection_ranges(document: &Document, positions: &[Position]) -> Vec<SelectionRange> {
    positions
        .iter()
        .map(|position| {
            let offset = document.offset(*position);
            let mut node = Some(document.leaf_at(offset));
            let mut ranges = Vec::new();
            while let Some(current) = node {
                let range = document.node_range(current);
                if ranges.last() != Some(&range) {
                    ranges.push(range);
                }
                node = current.parent();
            }
            let mut selection: Option<SelectionRange> = None;
            for range in ranges.into_iter().rev() {
                selection = Some(SelectionRange { range, parent: selection.map(Box::new) });
            }
            selection.unwrap_or(SelectionRange { range: lsp_types::Range::new(*position, *position), parent: None })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{document_symbols, folding_ranges, selection_ranges};
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::{Position, Url};

    fn document(text: &str) -> Document {
        Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16)
    }

    #[test]
    fn outlines_steps_and_macros() {
        let document =
            document("%macro m(x);\n  data out;\n    set in;\n  run;\n%mend;\nproc sort data=a; by x; run;\n");
        let symbols = document_symbols(&document);
        let names: Vec<_> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
        assert_eq!(names, ["%m(x)", "PROC SORT"]);
        assert_eq!(symbols[0].children.as_ref().unwrap()[0].name, "DATA out");
    }

    #[test]
    fn outlines_ds2_and_casl_programs() {
        let document = document(
            "proc ds2;\n  data out;\n    method run(); end;\n  enddata;\nrun;\nquit;\nproc cas;\n  function f(x); return x; end;\nquit;\n",
        );
        let symbols = document_symbols(&document);
        let names: Vec<_> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
        assert_eq!(names, ["PROC DS2", "PROC CAS"]);
        let ds2 = symbols[0].children.as_ref().unwrap();
        assert_eq!(ds2[0].name, "DATA out");
        assert_eq!(ds2[0].children.as_ref().unwrap()[0].name, "run()");
        assert_eq!(ds2[0].selection_range.start, Position::new(1, 7));
        assert_eq!(symbols[1].children.as_ref().unwrap()[0].name, "f");
    }

    #[test]
    fn folds_steps_and_embedded_programs() {
        let document = document("data a;\n  x = 1;\nrun;\nproc cas;\n  do i = 1 to 3;\n    print i;\n  end;\nquit;\n");
        let ranges: Vec<_> = folding_ranges(&document).iter().map(|range| (range.start_line, range.end_line)).collect();
        assert!(ranges.contains(&(0, 2)));
        assert!(ranges.contains(&(4, 6)));
    }

    #[test]
    fn nests_selection_ranges() {
        let document = document("data a;\n  x = 1 + y;\nrun;\n");
        let selection = &selection_ranges(&document, &[Position::new(1, 10)])[0];
        assert_eq!(selection.range.start, Position::new(1, 10));
        assert!(selection.parent.is_some());
    }
}
