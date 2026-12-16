//! The open documents and the symbols of the SAS, DS2 and CASL files in the workspace folders.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use lsp_types::Url;

use crate::analysis::FileSymbols;
use crate::analysis::tables::unique;
use crate::builtins;
use crate::document::Document;
use crate::language::Dialect;
use crate::roots::Roots;
use crate::settings::Settings;
use crate::text::Encoding;

/// The directories that the workspace scan skips.
const SKIPPED_DIRECTORIES: [&str; 4] = ["node_modules", "target", "build", "dist"];

/// Returns the key under which two spellings of the same path are equal. On Windows the key ignores letter case and
/// the kind of slash. On other systems it is the path itself.
pub fn spelling_key(path: &Path) -> OsString {
    if cfg!(windows) {
        let key: String = path.to_string_lossy().chars().map(simple_uppercase).map(slash_to_backslash).collect();
        OsString::from(key)
    } else {
        path.as_os_str().to_os_string()
    }
}

/// Returns the simple uppercase form of a character when it is one character, and the character otherwise. The
/// mapping does not depend on the neighbouring characters.
fn simple_uppercase(character: char) -> char {
    let mut upper = character.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single,
        _ => character,
    }
}

/// Returns a backslash for a slash and the character otherwise.
fn slash_to_backslash(character: char) -> char {
    if character == '/' { '\\' } else { character }
}

/// The files that the server knows.
#[derive(Default)]
pub struct Workspace {
    /// The documents that the client opened.
    pub open: HashMap<Url, Document>,
    /// The symbols of the files on disk, by URI.
    pub indexed: HashMap<Url, FileSymbols>,
    pub encoding: Encoding,
    pub settings: Settings,
    /// The workspace folders, outside of which no check looks for a file.
    pub roots: Roots,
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
    parse_symbols(path, &fs::read(path).ok()?, encoding)
}

/// Parses the content of a file and returns its URI and symbols.
pub fn parse_symbols(path: &Path, bytes: &[u8], encoding: Encoding) -> Option<(Url, FileSymbols)> {
    let uri = Url::from_file_path(path).ok()?;
    let text = String::from_utf8_lossy(bytes).into_owned();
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

/// The modification time and the length of a file as the listing of its directory reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub modified: Option<SystemTime>,
    pub length: u64,
}

impl Stamp {
    pub fn of(metadata: &fs::Metadata) -> Stamp {
        Stamp { modified: metadata.modified().ok(), length: metadata.len() }
    }
}

/// The number of directories that are waiting at which the listing continues on several threads.
const SPREAD: usize = 64;

/// Returns the SAS, DS2 and CASL files of a directory, and of its subdirectories when `recursive` is true, without
/// hidden directories and build output.
pub fn source_files(directory: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = list_sources(directory, recursive).into_iter().map(|(path, _)| path).collect();
    paths.sort();
    paths
}

/// Returns the files of `source_files` with their stamps, in no order.
///
/// The stamps come from the directory listing, which on Windows costs no access to the file.
// shortcut: NTFS updates the listing of a file when its writer closes it, and only under the name that was written,
// so a file that is still open or was changed through another hard link can keep its old stamp. Ask each file for its
// metadata when that matters more than the time it takes.
pub fn list_sources(directory: &Path, recursive: bool) -> Vec<(PathBuf, Stamp)> {
    let mut files = Vec::new();
    let mut waiting = VecDeque::from([directory.to_path_buf()]);
    while let Some(next) = waiting.pop_front() {
        list_directory(&next, recursive, &mut waiting, &mut files);
        if waiting.len() >= SPREAD {
            let subtrees: Vec<PathBuf> = waiting.drain(..).collect();
            let found = parallel(&subtrees, |subtree| {
                let mut found = Vec::new();
                let mut waiting = VecDeque::from([subtree.clone()]);
                while let Some(next) = waiting.pop_front() {
                    list_directory(&next, recursive, &mut waiting, &mut found);
                }
                found
            });
            files.extend(found.into_iter().flatten());
        }
    }
    files
}

fn list_directory(
    directory: &Path,
    recursive: bool,
    directories: &mut VecDeque<PathBuf>,
    files: &mut Vec<(PathBuf, Stamp)>,
) {
    let Ok(entries) = fs::read_dir(directory) else { return };
    for entry in entries.filter_map(Result::ok) {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if recursive && !name.starts_with('.') && !SKIPPED_DIRECTORIES.contains(&name.as_ref()) {
                directories.push_back(entry.path());
            }
        } else if kind.is_file()
            && is_source_file(Path::new(&entry.file_name()))
            && let Ok(metadata) = entry.metadata()
        {
            files.push((entry.path(), Stamp::of(&metadata)));
        }
    }
}

/// Returns the results of a function on each item, computed on as many threads as the computer has processors.
pub fn parallel<T: Sync, R: Send>(items: &[T], function: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get()).min(8).min(items.len());
    if threads <= 1 {
        return items.iter().map(function).collect();
    }
    let next = AtomicUsize::new(0);
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else { break done };
                        done.push((index, function(item)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
            .collect()
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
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
