//! Study mode of `docs/study/SPEC.md`, which checks programs against the specification workbooks of a study and
//! against catalogues of macros whose source is not in the workspace.
//!
//! Workbooks and catalogues are read once for each change of their files, which the modification time and the size
//! tell. Every user of the process shares what was read, so a file that cannot be used is warned about once for each of
//! its changes.

pub mod catalog;
mod program;
pub mod rules;
pub mod tools;
pub mod workbook;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::logging;
use crate::roots::Roots;
use crate::settings::{Settings, SpecWorkbook};
use crate::workspace::Stamp;
use catalog::{Catalog, CatalogMacro};
use workbook::{Dataset, Workbook};

/// True when this process writes no warnings about workbooks and catalogues.
static QUIET: AtomicBool = AtomicBool::new(false);

/// Stops the warnings about workbooks and catalogues, for a hook that writes nothing but findings.
pub fn silence() {
    QUIET.store(true, Ordering::Relaxed);
}

/// What was read from a file, or why it cannot be used, with the state of the file at the time of reading.
struct Entry<T> {
    stamp: Option<Stamp>,
    value: Result<Arc<T>, String>,
}

struct Cache<T>(Mutex<Option<HashMap<PathBuf, Entry<T>>>>);

static WORKBOOKS: Cache<Workbook> = Cache(Mutex::new(None));
static CATALOGS: Cache<Catalog> = Cache(Mutex::new(None));

impl<T> Cache<T> {
    /// Returns the content of a file, which `parse` reads again only when the file has changed.
    fn get(&self, path: &Path, parse: impl FnOnce(&[u8]) -> Result<T, String>) -> Result<Arc<T>, String> {
        let stamp = stamp(path);
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let entries = entries.get_or_insert_default();
        if let Some(entry) = entries.get(path)
            && entry.stamp == stamp
        {
            return entry.value.clone();
        }
        let value = fs::read(path).map_err(|error| error.to_string()).and_then(|bytes| parse(&bytes)).map(Arc::new);
        if let Err(reason) = &value
            && !QUIET.load(Ordering::Relaxed)
        {
            logging::warn(format_args!("{} is not used: {reason}", path.display()));
        }
        entries.insert(path.to_path_buf(), Entry { stamp, value: value.clone() });
        value
    }
}

fn stamp(path: &Path) -> Option<Stamp> {
    fs::metadata(path).ok().map(|metadata| Stamp::of(&metadata))
}

/// Returns the path of a setting, with a relative path below the first workspace root.
fn resolve(roots: &Roots, path: &str) -> PathBuf {
    let path = Path::new(path);
    match roots.directories().first() {
        Some(root) if path.is_relative() => root.join(path),
        _ => path.to_path_buf(),
    }
}

/// The state of every workbook and catalogue file of the settings, which differs when one of them has changed.
pub fn revision(settings: &Settings, roots: &Roots) -> Vec<(PathBuf, Option<Stamp>)> {
    let workbooks = settings.spec_workbooks.iter().map(SpecWorkbook::path);
    let files = workbooks.chain(settings.macro_catalogs.iter().map(String::as_str));
    files
        .map(|file| resolve(roots, file))
        .map(|path| {
            let stamp = stamp(&path);
            (path, stamp)
        })
        .collect()
}

/// A workbook with the librefs that limit the reads of its datasets.
pub struct Book {
    pub workbook: Arc<Workbook>,
    pub librefs: Vec<String>,
}

/// The usable workbooks, in the order in which they were named.
#[derive(Default)]
pub struct Specs {
    pub books: Vec<Book>,
    /// The workbooks that cannot be used, each with the reason.
    pub not_checked: Vec<String>,
}

impl Specs {
    /// Returns the workbooks of the setting `specWorkbooks`.
    pub fn of_settings(settings: &Settings, roots: &Roots) -> Specs {
        let mut specs = Specs::default();
        for book in &settings.spec_workbooks {
            specs.read(&resolve(roots, book.path()), book.path(), book.librefs());
        }
        specs
    }

    /// Returns the workbooks of paths that are already resolved, each with the text that names it.
    pub fn of_paths(paths: &[(PathBuf, String)]) -> Specs {
        let mut specs = Specs::default();
        for (path, given) in paths {
            specs.read(path, given, &[]);
        }
        specs
    }

    fn read(&mut self, path: &Path, given: &str, librefs: &[String]) {
        match WORKBOOKS.get(path, workbook::read) {
            Ok(workbook) => self.books.push(Book { workbook, librefs: librefs.to_vec() }),
            Err(reason) => self.not_checked.push(format!("{given}: {reason}")),
        }
    }

    /// Returns a dataset from the first workbook that defines it, with that workbook.
    pub fn dataset(&self, name: &str) -> Option<(&Dataset, &Book)> {
        self.books.iter().find_map(|book| Some((book.workbook.dataset(name)?, book)))
    }

    /// Returns every dataset once, first those of the `Dataset Metadata` sheets and then the others, each group in the
    /// order of the workbooks.
    pub fn datasets(&self) -> Vec<&Dataset> {
        let all = || self.books.iter().flat_map(|book| book.workbook.datasets.iter());
        let ordered = all().filter(|dataset| dataset.listed).chain(all().filter(|dataset| !dataset.listed));
        let mut seen = std::collections::HashSet::new();
        ordered
            .filter(|dataset| seen.insert(dataset.name.as_str()))
            .filter_map(|dataset| Some(self.dataset(&dataset.name)?.0))
            .collect()
    }
}

/// The usable macro catalogues, in the order in which they were named.
#[derive(Default)]
pub struct Catalogs {
    catalogs: Vec<Arc<Catalog>>,
    /// The catalogues that cannot be used, each with the reason.
    pub not_checked: Vec<String>,
}

impl Catalogs {
    /// Returns the catalogues of the setting `macroCatalogs`.
    pub fn of_settings(settings: &Settings, roots: &Roots) -> Catalogs {
        let mut catalogs = Catalogs::default();
        for given in &settings.macro_catalogs {
            match CATALOGS.get(&resolve(roots, given), catalog::read) {
                Ok(catalog) => catalogs.catalogs.push(catalog),
                Err(reason) => catalogs.not_checked.push(format!("{given}: {reason}")),
            }
        }
        catalogs
    }

    /// Returns every macro description, the first one of a name first.
    pub fn macros(&self) -> impl Iterator<Item = &CatalogMacro> {
        self.catalogs.iter().flat_map(|catalog| catalog.macros.iter())
    }

    /// Returns the first description of a macro, whose name is compared without letter case.
    pub fn find(&self, name: &str) -> Option<&CatalogMacro> {
        self.macros().find(|entry| entry.name.eq_ignore_ascii_case(name))
    }

    pub fn is_empty(&self) -> bool {
        self.catalogs.is_empty()
    }
}
