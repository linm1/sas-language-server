//! Runs every feature at many positions of the probe programs and, when it is checked out, the external corpus,
//! and checks that no feature panics and that formatting gives text that parses as before.

use std::fs;
use std::path::{Path, PathBuf};

use lsp_types::{FormattingOptions, Position, Url};
use sas_language_server::document::Document;
use sas_language_server::language::Dialect;
use sas_language_server::text::Encoding;
use sas_language_server::workspace::Workspace;
use sas_language_server::{
    completion, diagnostics, formatting, hierarchy, hover, inlay, links, navigation, semantic, signature, structure,
};

fn sas_files(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else { return };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            sas_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("sas")) {
            files.push(path);
        }
    }
}

/// Applies text edits to a text, from the last edit to the first.
fn apply(document: &Document, edits: &[lsp_types::TextEdit]) -> String {
    let mut sorted: Vec<_> = edits.iter().collect();
    sorted.sort_by_key(|edit| std::cmp::Reverse(edit.range.start));
    let mut text = document.text.clone();
    for edit in sorted {
        let start = document.offset(edit.range.start);
        let end = document.offset(edit.range.end);
        text.replace_range(start..end, &edit.new_text);
    }
    text
}

#[test]
fn runs_every_feature_on_the_corpus() {
    let fixtures = grammar_fixtures();
    let mut files = Vec::new();
    sas_files(&fixtures.join("probes"), &mut files);
    sas_files(&fixtures.join("external"), &mut files);
    files.sort();
    assert!(!files.is_empty());
    let options = FormattingOptions { tab_size: 2, insert_spaces: true, ..FormattingOptions::default() };
    for (index, path) in files.iter().enumerate() {
        let encoding = if index % 2 == 0 { Encoding::Utf16 } else { Encoding::Utf8 };
        let mut workspace = Workspace::new(encoding);
        let Ok(bytes) = fs::read(path) else { continue };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let uri = Url::from_file_path(path).unwrap();
        let document = Document::new(uri.clone(), Dialect::Sas, 1, text, encoding);
        workspace.open.insert(uri.clone(), document);
        let document = &workspace.open[&uri];
        diagnostics::diagnostics(&workspace, document);
        semantic::tokens(document, None);
        structure::document_symbols(document);
        structure::folding_ranges(document);
        links::document_links(document, None);
        let whole = lsp_types::Range::new(Position::new(0, 0), Position::new(document.lines.line_count() as u32, 0));
        inlay::inlay_hints(&workspace, document, whole);
        let lines = document.lines.line_count() as u32;
        let step = (lines / 25).max(1);
        for line in (0..lines).step_by(step as usize) {
            let length = document
                .text
                .lines()
                .nth(line as usize)
                .map(|text| if encoding == Encoding::Utf8 { text.len() } else { text.encode_utf16().count() })
                .unwrap_or(0) as u32;
            for character in [0, length / 3, length / 2, length] {
                let position = Position::new(line, character);
                completion::complete(&workspace, document, position);
                hover::hover(&workspace, document, position);
                signature::signature_help(&workspace, document, position);
                navigation::definition(&workspace, document, position);
                navigation::references(&workspace, document, position, true);
                navigation::highlights(document, position);
                let _ = navigation::prepare_rename(&workspace, document, position);
                structure::selection_ranges(document, &[position]);
                if let Some(items) = hierarchy::prepare(&workspace, document, position) {
                    hierarchy::incoming(&workspace, &items[0]);
                    hierarchy::outgoing(&workspace, &items[0]);
                }
            }
        }
        let edits = formatting::format(document, &options, None);
        if !document.tree.root_node().has_error() {
            let formatted = apply(document, &edits);
            let tree = Dialect::Sas.parse(&formatted, None);
            assert!(!tree.root_node().has_error(), "formatting {} introduced a syntax error", path.display());
            let again = Document::new(uri.clone(), Dialect::Sas, 2, formatted.clone(), encoding);
            let second = formatting::format(&again, &options, None);
            assert_eq!(apply(&again, &second), formatted, "formatting {} is not idempotent", path.display());
        }
    }
}

/// Returns the `test/fixtures` directory of the tree-sitter-sas repository, which contains the probe programs and the
/// external corpus. The repository is the directory in `TREE_SITTER_SAS_DIR`, or `../tree-sitter-sas` next to this
/// repository.
fn grammar_fixtures() -> PathBuf {
    let repository = std::env::var_os("TREE_SITTER_SAS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../tree-sitter-sas"));
    let fixtures = repository.join("test/fixtures");
    assert!(
        fixtures.is_dir(),
        "{} does not exist. Set TREE_SITTER_SAS_DIR to the tree-sitter-sas repository",
        fixtures.display()
    );
    fixtures
}
