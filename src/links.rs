//! Document links for the files of %INCLUDE statements and the paths of LIBNAME and FILENAME statements.

use std::path::{Path, PathBuf};

use lsp_types::{DocumentLink, Url};
use tree_sitter::Node;

use crate::document::Document;

/// Returns a link for each quoted path of a %INCLUDE, LIBNAME or FILENAME statement that names an existing file or
/// directory. A relative path is resolved against the directory of the document.
pub fn document_links(document: &Document) -> Vec<DocumentLink> {
    let base = document.uri.to_file_path().ok().and_then(|path| path.parent().map(Path::to_path_buf));
    let mut links = Vec::new();
    let mut stack = vec![document.tree.root_node()];
    while let Some(node) = stack.pop() {
        let field = match node.kind() {
            "include_statement" => Some("file"),
            "libname_statement" | "filename_statement" => Some("path"),
            _ => None,
        };
        if let Some(field) = field {
            let mut cursor = node.walk();
            let strings: Vec<Node> =
                node.children_by_field_name(field, &mut cursor).filter(|child| child.kind() == "string").collect();
            for string in strings {
                if let Some(link) = link(document, string, base.as_deref()) {
                    links.push(link);
                }
            }
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    links.sort_by_key(|link| link.range.start);
    links
}

/// Returns the link of a quoted path, or nothing when the path contains a macro reference or does not exist.
fn link(document: &Document, string: Node, base: Option<&Path>) -> Option<DocumentLink> {
    let text = document.node_text(string);
    let inner = text.get(1..text.len().checked_sub(1)?)?;
    if inner.is_empty() || inner.contains('&') || inner.contains('%') {
        return None;
    }
    let path = PathBuf::from(inner);
    let resolved = if path.is_absolute() { path } else { base?.join(path) };
    if !resolved.exists() {
        return None;
    }
    let start = string.start_byte() + 1;
    Some(DocumentLink {
        range: document.range(start..start + inner.len()),
        target: Some(Url::from_file_path(&resolved).ok()?),
        tooltip: Some(resolved.display().to_string()),
        data: None,
    })
}

#[cfg(test)]
mod tests {
    use super::document_links;
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::Url;
    use std::fs;

    #[test]
    fn links_existing_include_files() {
        let directory = std::env::temp_dir().join(format!("sas-links-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("setup.sas"), "%let x = 1;\n").unwrap();
        let uri = Url::from_file_path(directory.join("main.sas")).unwrap();
        let text = "%include 'setup.sas';\n%include 'missing.sas';\nlibname out '.';\n";
        let document = Document::new(uri, Dialect::Sas, 1, text.to_string(), Encoding::Utf16);
        let links = document_links(&document);
        assert_eq!(links.len(), 2);
        assert!(links[0].target.as_ref().unwrap().path().ends_with("setup.sas"));
        assert_eq!(links[0].range.start.character, 10);
        fs::remove_dir_all(directory).unwrap();
    }
}
