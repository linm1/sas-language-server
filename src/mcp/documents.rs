//! Keeps the workspace of a language server state equal to the files on disk. The files of the roots and of the
//! autocall directories are indexed, and the files that tool calls name are open documents. A file is read again
//! when its modification time or its length differs from the last read.
//!
//! On Windows paths are compared without letter case. The first spelling of a path that the state meets is kept,
//! and every later spelling of the same path is replaced by it, so a file has one URI.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use lsp_types::Url;

use crate::document::Document;
use crate::language::Dialect;
use crate::server::Server;
use crate::workspace::{read_symbols, source_files};

/// The modification time and the length of a regular file at its last read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    length: u64,
}

/// Returns the stamp of a path, or nothing when it is not a regular file.
fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok().filter(|metadata| metadata.is_file())?;
    Some(Stamp { modified: metadata.modified().ok(), length: metadata.len() })
}

/// Returns the key under which two spellings of the same path are equal. On Windows the key ignores letter case and
/// the kind of slash. On other systems it is the path itself.
fn spelling_key(path: &Path) -> OsString {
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

/// The stamps of the files that a language server state has read.
#[derive(Default)]
pub struct Documents {
    /// The indexed files of the roots and the autocall directories.
    indexed: HashMap<PathBuf, Stamp>,
    /// The open documents, with nothing for a document whose last read failed and that is read again at the next
    /// call.
    open: HashMap<Url, Option<Stamp>>,
    /// The first spelling of each path that the state met, by the key of `spelling_key`.
    spellings: HashMap<OsString, PathBuf>,
}

impl Documents {
    /// Reads the files of the roots and of the autocall directories that are new or changed, removes the files that
    /// no longer exist, and reads or closes the open documents whose files changed or no longer exist.
    pub fn refresh(&mut self, server: &mut Server) {
        self.refresh_index(server);
        self.refresh_open(server);
    }

    /// Opens a file as a document when it is not open or when it changed since its last read, and returns its URI.
    /// A path that is not a regular file gives the message `File not found: ` with the path, and so does a file whose
    /// content cannot be read unless it is open with the text of an earlier read.
    pub fn open(&mut self, server: &mut Server, path: &Path) -> Result<Url, String> {
        let missing = || format!("File not found: {}", path.display());
        let current = stamp(path).ok_or_else(missing)?;
        let spelling = self.spelling(path);
        let uri = Url::from_file_path(&spelling).map_err(|()| missing())?;
        let is_open = server.workspace().open.contains_key(&uri);
        let loaded = is_open && self.open.get(&uri) == Some(&Some(current));
        if !loaded && !self.load(server, &spelling, &uri, current) && !is_open {
            return Err(missing());
        }
        Ok(uri)
    }

    /// Opens the file of a `file:` URI when it is a regular file. Any other URI is left alone.
    pub fn open_uri(&mut self, server: &mut Server, uri: &str) {
        let path = Url::parse(uri).ok().filter(|uri| uri.scheme() == "file").and_then(|uri| uri.to_file_path().ok());
        if let Some(path) = path {
            let _ = self.open(server, &path);
        }
    }

    /// Returns the first spelling of a path that the state met, and records the path as the first spelling when the
    /// state has not met it.
    fn spelling(&mut self, path: &Path) -> PathBuf {
        self.spellings.entry(spelling_key(path)).or_insert_with(|| path.to_path_buf()).clone()
    }

    /// Indexes the source files that are new or changed and removes the indexed files that are gone. A file whose
    /// content cannot be read is removed from the index and gets no stamp, so the next call reads it again.
    fn refresh_index(&mut self, server: &mut Server) {
        let mut paths = Vec::new();
        for root in server.roots() {
            paths.extend(source_files(root, true));
        }
        for directory in server.autocall_directories() {
            paths.extend(source_files(directory, false));
        }
        let listed: BTreeSet<PathBuf> = paths.iter().map(|path| self.spelling(path)).collect();
        let encoding = server.workspace().encoding;
        let mut current = HashMap::new();
        for path in listed {
            let Some(found) = stamp(&path) else { continue };
            if self.indexed.get(&path) == Some(&found) {
                current.insert(path, found);
                continue;
            }
            match read_symbols(&path, encoding) {
                Some((uri, symbols)) => {
                    server.workspace_mut().indexed.insert(uri, symbols);
                    current.insert(path, found);
                }
                None => forget_indexed(server, &path),
            }
        }
        for path in self.indexed.keys().filter(|path| !current.contains_key(*path)) {
            forget_indexed(server, path);
        }
        self.indexed = current;
    }

    /// Reads the open documents whose files changed or whose last read failed, and closes those whose files are
    /// gone. A document whose file cannot be read keeps its text.
    fn refresh_open(&mut self, server: &mut Server) {
        let open: Vec<(Url, Option<Stamp>)> = self.open.iter().map(|(uri, found)| (uri.clone(), *found)).collect();
        for (uri, previous) in open {
            let path = uri.to_file_path().ok();
            let current = path.as_deref().and_then(stamp);
            match (path, current) {
                (Some(path), Some(current)) => {
                    if previous != Some(current) {
                        self.load(server, &path, &uri, current);
                    }
                }
                _ => {
                    server.close_document(&uri);
                    self.open.remove(&uri);
                }
            }
        }
    }

    /// Reads a file into an open document and records its stamp. It returns false when the file cannot be read, and
    /// then an open document of the file keeps its text and gets no stamp, so the next call reads it again.
    fn load(&mut self, server: &mut Server, path: &Path, uri: &Url, found: Stamp) -> bool {
        let Ok(bytes) = fs::read(path) else {
            if let Some(previous) = self.open.get_mut(uri) {
                *previous = None;
            }
            return false;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let encoding = server.workspace().encoding;
        let document = Document::new(uri.clone(), Dialect::from_path(path), 1, text, encoding);
        server.workspace_mut().open.insert(uri.clone(), document);
        self.open.insert(uri.clone(), Some(found));
        true
    }
}

/// Removes the symbols of a path from the index.
fn forget_indexed(server: &mut Server, path: &Path) {
    if let Ok(uri) = Url::from_file_path(path) {
        server.workspace_mut().indexed.remove(&uri);
    }
}
