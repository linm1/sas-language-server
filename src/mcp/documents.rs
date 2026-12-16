//! Keeps the workspace of a language server state equal to the files on disk. The files of the roots and of the
//! autocall directories are indexed, and the files that tool calls name are open documents. A file is read again
//! when its modification time or its length differs from the last read.
//!
//! On Windows paths are compared without letter case. The first spelling of a path that the state meets is kept,
//! and every later spelling of the same path is replaced by it, so a file has one URI.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use lsp_types::Url;

use crate::document::Document;
use crate::language::Dialect;
use crate::roots::{self, Roots};
use crate::server::Server;
use crate::validate::{read_source, real_folders, source_symbols};
use crate::workspace::{Stamp, list_sources, parallel, spelling_key};

/// Returns the stamp of a path, or nothing when it is not a regular file inside the roots.
fn stamp(roots: &Roots, path: &Path) -> Option<Stamp> {
    fs::metadata(roots.real(path)?).ok().filter(|metadata| metadata.is_file()).map(|metadata| Stamp::of(&metadata))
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
    /// The number of refreshes that changed the index.
    generation: u64,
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
        let current = stamp(&server.workspace().roots, path).ok_or_else(missing)?;
        let spelling = self.spelling(path);
        let uri = Url::from_file_path(&spelling).map_err(|()| missing())?;
        let is_open = server.workspace().open.contains_key(&uri);
        let loaded = is_open && self.open.get(&uri) == Some(&Some(current));
        if !loaded && !self.load(server, &spelling, &uri, current) && !is_open {
            return Err(missing());
        }
        Ok(uri)
    }

    /// Opens the file of a `file:` URI when it is a regular file inside the roots. A file of an autocall directory
    /// outside the roots is not opened, because the index holds its definitions. Another path outside the roots is an
    /// error, and any other URI is left alone.
    pub fn open_uri(&mut self, server: &mut Server, uri: &str, roots: &Roots) -> Result<(), String> {
        let path = Url::parse(uri).ok().filter(|uri| uri.scheme() == "file").and_then(|uri| uri.to_file_path().ok());
        let Some(path) = path else { return Ok(()) };
        if roots.contains(&path) {
            let _ = self.open(server, &path);
            return Ok(());
        }
        let parent = path.parent().map(spelling_key);
        if server.autocall_directories().iter().any(|directory| parent == Some(spelling_key(directory))) {
            return Ok(());
        }
        Err(roots::outside(uri))
    }

    /// Returns the first spelling of a path that the state met, and records the path as the first spelling when the
    /// state has not met it.
    pub fn spelling(&mut self, path: &Path) -> PathBuf {
        self.spellings.entry(spelling_key(path)).or_insert_with(|| path.to_path_buf()).clone()
    }

    /// Indexes the source files that are new or changed and removes the indexed files that are gone. A file whose
    /// content cannot be read is removed from the index and gets no stamp, so the next call reads it again. An open
    /// document replaces its file, which is not indexed.
    pub fn refresh_index(&mut self, server: &mut Server) {
        let mut listed = Vec::new();
        for root in server.roots() {
            listed.extend(list_sources(root, true));
        }
        for directory in server.autocall_directories() {
            listed.extend(list_sources(directory, false));
        }
        let mut current = HashMap::with_capacity(listed.len());
        let mut changed = Vec::new();
        for (path, found) in listed {
            let path = if self.indexed.contains_key(&path) { path } else { self.spelling(&path) };
            if !server.workspace().open.is_empty()
                && Url::from_file_path(&path).is_ok_and(|uri| server.workspace().open.contains_key(&uri))
            {
                continue;
            }
            if self.indexed.get(&path) == Some(&found) {
                current.insert(path, found);
            } else if current.insert(path.clone(), found).is_none() {
                changed.push(path);
            }
        }
        let encoding = server.workspace().encoding;
        let roots = server.workspace().roots.clone();
        let autocall = real_folders(server.autocall_directories());
        let found = parallel(&changed, |path| {
            let (bytes, inside) = read_source(path, &roots, &autocall)?;
            source_symbols(path, &bytes, inside, encoding)
        });
        for (path, read) in changed.iter().zip(found) {
            match read {
                Some((uri, symbols)) => {
                    server.workspace_mut().indexed.insert(uri, symbols);
                }
                None => {
                    current.remove(path);
                    forget_indexed(server, path);
                }
            }
        }
        for path in self.indexed.keys().filter(|path| !current.contains_key(*path)) {
            forget_indexed(server, path);
        }
        if self.indexed != current {
            self.generation += 1;
        }
        self.indexed = current;
    }

    /// Returns a number that grows with every refresh that changes the index.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns the files of the last refresh of the index.
    pub fn indexed_files(&self) -> impl Iterator<Item = &PathBuf> {
        self.indexed.keys()
    }

    /// Reads the open documents whose files changed or whose last read failed, and closes those whose files are
    /// gone or now lead outside the roots. A document whose file cannot be read keeps its text.
    fn refresh_open(&mut self, server: &mut Server) {
        let open: Vec<(Url, Option<Stamp>)> = self.open.iter().map(|(uri, found)| (uri.clone(), *found)).collect();
        for (uri, previous) in open {
            let path = uri.to_file_path().ok();
            let current = path.as_deref().and_then(|path| stamp(&server.workspace().roots, path));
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
        let real = server.workspace().roots.real(path);
        let Some(bytes) = real.and_then(|real| fs::read(real).ok()) else {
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
