//! The open documents and the symbols of the SAS, DS2 and CASL files in the workspace folders.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use lsp_types::Url;

use crate::analysis::FileSymbols;
use crate::analysis::tables::unique;
use crate::builtins;
use crate::document::Document;
use crate::language::Dialect;
use crate::settings::Settings;
use crate::text::Encoding;

/// The directories that the workspace scan skips.
const SKIPPED_DIRECTORIES: [&str; 4] = ["node_modules", "target", "build", "dist"];

/// The files that the server knows.
#[derive(Default)]
pub struct Workspace {
    /// The documents that the client opened.
    pub open: HashMap<Url, Document>,
    /// The symbols of the files on disk, by URI.
    pub indexed: HashMap<Url, FileSymbols>,
    pub encoding: Encoding,
    pub settings: Settings,
}

impl Workspace {
    pub fn new(encoding: Encoding) -> Workspace {
        Workspace { encoding, ..Workspace::default() }
    }

    /// Returns the symbols of every known file. An open document replaces the file on disk.
    pub fn files(&self) -> impl Iterator<Item = (&Url, &FileSymbols)> {
        let open = self.open.iter().map(|(uri, document)| (uri, &document.symbols));
        let indexed = self.indexed.iter().filter(|(uri, _)| !self.open.contains_key(*uri));
        open.chain(indexed)
    }

    /// Returns the variables of a data set from its lower-case two-level name, from the steps of the workspace that
    /// create it and the data sets that those steps read.
    pub fn columns(&self, name: &str) -> Vec<String> {
        self.resolve_columns(name, &mut HashMap::new())
    }

    /// Returns the variables of a data set. `resolved` contains the variables of the data sets resolved so far, and
    /// nothing for the data sets that are being resolved, so that a data set that reads itself gets no variables from
    /// the cycle.
    fn resolve_columns(&self, name: &str, resolved: &mut HashMap<String, Option<Vec<String>>>) -> Vec<String> {
        match resolved.get(name) {
            Some(Some(columns)) => return columns.clone(),
            Some(None) => return Vec::new(),
            None if resolved.len() > 256 => return Vec::new(),
            None => {}
        }
        resolved.insert(name.to_string(), None);
        let mut columns: Vec<String> =
            builtins::sashelp_columns(name).unwrap_or_default().iter().map(|column| column.to_string()).collect();
        for (_, file) in self.files() {
            for table in file.tables.iter().filter(|table| table.name == name) {
                let mut own = Vec::new();
                for source in &table.sources {
                    own.extend(source.filter.apply(self.resolve_columns(&source.name, resolved)));
                }
                own.extend(table.columns.iter().cloned());
                for filter in &table.filters {
                    own = filter.apply(own);
                }
                columns.extend(own);
            }
        }
        let columns = unique(columns);
        resolved.insert(name.to_string(), Some(columns.clone()));
        columns
    }

    /// Indexes the source files of a directory, and of its subdirectories when `recursive` is true, and returns the
    /// number of files.
    pub fn index_directory(&mut self, directory: &Path, recursive: bool) -> usize {
        let paths = source_files(directory, recursive);
        let count = paths.len();
        for path in paths {
            self.index_file(&path);
        }
        count
    }

    /// Indexes one file, or removes it from the index when it cannot be read.
    pub fn index_file(&mut self, path: &Path) {
        match read_symbols(path, self.encoding) {
            Some((uri, symbols)) => {
                self.indexed.insert(uri, symbols);
            }
            None => {
                if let Ok(uri) = Url::from_file_path(path) {
                    self.indexed.remove(&uri);
                }
            }
        }
    }
}

/// Reads and parses a file and returns its URI and symbols, or nothing when it cannot be read.
pub fn read_symbols(path: &Path, encoding: Encoding) -> Option<(Url, FileSymbols)> {
    let uri = Url::from_file_path(path).ok()?;
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let document = Document::new(uri.clone(), Dialect::from_path(path), 0, text, encoding);
    Some((uri, document.symbols))
}

/// Returns true when a path below a root is inside a directory that the scan of the root skips, a hidden directory
/// or one of `SKIPPED_DIRECTORIES`.
pub fn is_skipped(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else { return false };
    let directories = relative.parent().into_iter().flat_map(|parent| parent.components());
    directories
        .map(|component| component.as_os_str().to_string_lossy())
        .any(|name| name.starts_with('.') || SKIPPED_DIRECTORIES.contains(&name.as_ref()))
}

/// Returns true when a path has the extension of a SAS, DS2 or CASL file.
pub fn is_source_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| ["sas", "ds2", "casl"].iter().any(|known| extension.eq_ignore_ascii_case(known)))
}

/// Returns the SAS, DS2 and CASL files of a directory, and of its subdirectories when `recursive` is true, without
/// hidden directories and build output.
pub fn source_files(directory: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    collect_source_files(directory, recursive, &mut paths);
    paths.sort();
    paths
}

fn collect_source_files(directory: &Path, recursive: bool, paths: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else { return };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if recursive && !name.starts_with('.') && !SKIPPED_DIRECTORIES.contains(&name.as_str()) {
                collect_source_files(&path, recursive, paths);
            }
        } else if kind.is_file() && is_source_file(&path) {
            paths.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Workspace, is_skipped};
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::Url;
    use std::path::Path;

    #[test]
    fn combines_the_variables_of_two_subsets_of_one_data_set() {
        let mut workspace = Workspace::default();
        let uri = Url::parse("file:///a.sas").unwrap();
        let text = "data p; set sashelp.class(keep=name); run;\ndata q; set sashelp.class(keep=age); run;\ndata c; merge p q; run;\n";
        workspace.open.insert(uri.clone(), Document::new(uri, Dialect::Sas, 1, text.to_string(), Encoding::Utf16));
        assert_eq!(workspace.columns("work.c"), ["Name", "Age"]);
    }

    #[test]
    fn skips_hidden_and_build_directories() {
        let root = Path::new("/w");
        assert!(is_skipped(root, Path::new("/w/node_modules/a.sas")));
        assert!(is_skipped(root, Path::new("/w/src/.cache/a.sas")));
        assert!(!is_skipped(root, Path::new("/w/src/a.sas")));
        assert!(!is_skipped(root, Path::new("/w/.a.sas")));
        assert!(!is_skipped(root, Path::new("/elsewhere/target/a.sas")));
    }
}
