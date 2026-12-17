//! Applies random edits to the probe programs and, when it is checked out, the external corpus through incremental
//! parsing and checks that every tree equals the tree of a fresh parse of the same text, with UTF-8 and UTF-16
//! positions.

use std::fs;
use std::path::{Path, PathBuf};

use lsp_types::{Range, TextDocumentContentChangeEvent, Url};
use sas_language_server::document::Document;
use sas_language_server::language::Dialect;
use sas_language_server::text::Encoding;
use sas_language_server::workspace::source_files;
use tree_sitter::Node;

/// The texts that the edits insert, which include statement ends, block keywords, quotes, comments and
/// characters of more than one byte.
const INSERTIONS: [&str; 22] = [
    ";",
    "run;",
    "data x;",
    "%macro m;",
    "%mend;",
    "'",
    "\"",
    "/*",
    "*/",
    "(",
    ")",
    "é",
    "日本",
    "\n",
    " ",
    "end;",
    "datalines;\n1 2\n;\n",
    "proc sql;",
    "&x.",
    "%let a=1;",
    "proc ds2; data _null_; method init(); end; enddata; run; quit;",
    "",
];

/// The number of edits per file.
const EDITS: usize = 25;

/// The largest file that the test edits, in bytes.
const LARGEST: usize = 40_000;

/// A xorshift generator, so that a failure repeats on every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound.max(1) as u64) as usize
    }
}

/// Returns the first difference between two trees, comparing node kinds, byte ranges and MISSING flags.
fn difference(left: Node, right: Node) -> Option<String> {
    if left.kind() != right.kind() || left.byte_range() != right.byte_range() || left.is_missing() != right.is_missing()
    {
        return Some(format!(
            "{} {:?} against {} {:?}",
            left.kind(),
            left.byte_range(),
            right.kind(),
            right.byte_range()
        ));
    }
    if left.child_count() != right.child_count() {
        return Some(format!(
            "{} {:?} has {} and {} children",
            left.kind(),
            left.byte_range(),
            left.child_count(),
            right.child_count()
        ));
    }
    let mut left_cursor = left.walk();
    let mut right_cursor = right.walk();
    left.children(&mut left_cursor)
        .zip(right.children(&mut right_cursor))
        .find_map(|(left, right)| difference(left, right))
}

/// Returns the largest character boundary of a text at or before a byte offset that is not between the two
/// characters of a `\r\n` line break, which LSP positions cannot address.
fn boundary(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while !text.is_char_boundary(offset)
        || offset > 0 && text[..offset].ends_with('\r') && text[offset..].starts_with('\n')
    {
        offset -= 1;
    }
    offset
}

fn files() -> Vec<PathBuf> {
    let fixtures = grammar_fixtures();
    let mut files = source_files(&fixtures.join("probes"), true);
    let external: Vec<PathBuf> = source_files(&fixtures.join("external"), true);
    files.extend(external.into_iter().step_by(5));
    files.retain(|path| fs::metadata(path).is_ok_and(|metadata| metadata.len() as usize <= LARGEST));
    files
}

/// An edit as a byte range of the text before the edit and the text that replaces it.
struct Edit {
    start: usize,
    end: usize,
    insertion: String,
}

/// Applies an edit to the document through its LSP range and checks the text.
fn apply(document: &mut Document, expected: &mut String, edit: &Edit, version: i32) {
    let range = Range::new(
        document.lines.position(edit.start, &document.text),
        document.lines.position(edit.end, &document.text),
    );
    document.apply_changes(
        version,
        vec![TextDocumentContentChangeEvent { range: Some(range), range_length: None, text: edit.insertion.clone() }],
    );
    expected.replace_range(edit.start..edit.end, &edit.insertion);
    assert_eq!(document.text, *expected, "an edit changed the wrong text");
}

#[test]
fn incremental_trees_equal_fresh_trees() {
    let mut random = Random(0x5a5_1a46);
    let files = files();
    assert!(!files.is_empty());
    let mut compared = 0;
    for (index, path) in files.iter().enumerate() {
        let encoding = if index % 2 == 0 { Encoding::Utf8 } else { Encoding::Utf16 };
        let text = String::from_utf8_lossy(&fs::read(path).unwrap()).into_owned();
        let dialect = Dialect::from_path(path);
        let original = dialect.parse(&text, None);
        let mut document = Document::new(Url::parse("file:///edited.sas").unwrap(), dialect, 1, text.clone(), encoding);
        let mut expected = text.clone();
        let mut undo = Vec::new();
        for number in 0..EDITS {
            let start = boundary(&expected, random.below(expected.len() + 1));
            let end = boundary(&expected, start + random.below(12).saturating_sub(4)).max(start);
            let edit = Edit { start, end, insertion: INSERTIONS[random.below(INSERTIONS.len())].to_string() };
            undo.push(Edit { start, end: start + edit.insertion.len(), insertion: expected[start..end].to_string() });
            let clean_before = !document.tree.root_node().has_error();
            apply(&mut document, &mut expected, &edit, number as i32 + 2);
            let fresh = dialect.parse(&expected, None);
            if clean_before && !fresh.root_node().has_error() {
                compared += 1;
                if let Some(found) = difference(document.tree.root_node(), fresh.root_node()) {
                    panic!(
                        "edit {number} of {} ({encoding:?}), replacing {}..{} with {:?}, gives a different tree: {found}",
                        path.display(),
                        edit.start,
                        edit.end,
                        edit.insertion
                    );
                }
            }
        }
        for (number, edit) in undo.iter().rev().enumerate() {
            apply(&mut document, &mut expected, edit, (EDITS + number) as i32 + 2);
        }
        assert_eq!(expected, text);
        if let Some(found) = difference(document.tree.root_node(), original.root_node()) {
            panic!("undoing the edits of {} ({encoding:?}) gives a different tree: {found}", path.display());
        }
    }
    // The short probe programs alone keep about 30 edits free of errors, so the minimum is lower when no file of the
    // external corpus is edited.
    let external = grammar_fixtures().join("external");
    let minimum = if files.iter().any(|path| path.starts_with(&external)) { 100 } else { 20 };
    assert!(compared > minimum, "only {compared} edits kept the tree free of errors");
}

/// Returns the directory of the probe programs and, when it is checked out, the external corpus. It is
/// `tests/fixtures/grammar` of this repository, or `test/fixtures` of the tree-sitter-sas repository that
/// `TREE_SITTER_SAS_DIR` names.
fn grammar_fixtures() -> PathBuf {
    let fixtures = std::env::var_os("TREE_SITTER_SAS_DIR")
        .map(|repository| PathBuf::from(repository).join("test/fixtures"))
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/grammar"));
    assert!(
        fixtures.is_dir(),
        "{} does not exist. Set TREE_SITTER_SAS_DIR to the tree-sitter-sas repository",
        fixtures.display()
    );
    fixtures
}
