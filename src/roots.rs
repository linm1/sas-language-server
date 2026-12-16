//! The workspace roots and the check that a path is inside one of them.
//!
//! A path is inside a root when its real path, with `..`, symbolic links and junctions resolved, starts with the real
//! path of the root. The part of a path that does not exist is resolved lexically against its nearest existing
//! ancestor. Paths are compared and never rewritten, so callers keep the spelling that they were given.

use std::fs;
use std::path::{Component, Path, PathBuf, Prefix};

/// The largest number of dangling links that one path follows.
const LINKS: usize = 32;

/// The roots of a workspace.
#[derive(Clone, Debug, Default)]
pub struct Roots {
    given: Vec<PathBuf>,
    real: Vec<PathBuf>,
}

impl Roots {
    /// Returns the roots of directories. A directory that does not exist contains no path.
    pub fn new(directories: &[PathBuf]) -> Roots {
        let real = directories.iter().filter_map(|directory| fs::canonicalize(directory).ok()).collect();
        Roots { given: directories.to_vec(), real }
    }

    /// Returns the directories as they were given, which are the bases of relative paths.
    pub fn directories(&self) -> &[PathBuf] {
        &self.given
    }

    /// Returns true when a path is inside a root, whether it exists or not. A relative path is relative to the
    /// current directory.
    pub fn contains(&self, path: &Path) -> bool {
        self.real(path).is_some()
    }

    /// Returns the real path of a path that `contains`. Reading the real path keeps a link that changes after the check
    /// from leading elsewhere.
    pub fn real(&self, path: &Path) -> Option<PathBuf> {
        let path = std::path::absolute(path).ok()?;
        // Asking the file system about a network share contacts its server, so a share or device that holds no root
        // is outside without a look.
        if is_remote(&path) && !self.shares_prefix(&path) {
            return None;
        }
        // A real path on a share or device that holds no root starts with no real root, so it is left out here too.
        real_path(&path, 0).filter(|real| self.real.iter().any(|root| real.starts_with(root)))
    }

    fn shares_prefix(&self, path: &Path) -> bool {
        let prefix = prefix_key(path);
        self.given.iter().chain(&self.real).any(|root| prefix_key(root) == prefix)
    }
}

/// Returns the message of a path outside the roots, which is the same whether the path exists or not.
pub fn outside(given: &str) -> String {
    format!("Path is outside the workspace roots: {given}")
}

/// Returns true for the paths of network shares and devices.
fn is_remote(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(prefix))
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}

/// Returns the share or device of a path in lower case, without the `\\?\` of a verbatim path.
fn prefix_key(path: &Path) -> String {
    let Some(Component::Prefix(prefix)) = path.components().next() else { return String::new() };
    match prefix.kind() {
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            format!("{}\\{}", server.to_string_lossy(), share.to_string_lossy()).to_lowercase()
        }
        _ => prefix.as_os_str().to_string_lossy().to_lowercase(),
    }
}

/// Returns the real path of an absolute path, or nothing when it cannot be told.
fn real_path(path: &Path, links: usize) -> Option<PathBuf> {
    if let Ok(real) = fs::canonicalize(path) {
        return Some(real);
    }
    if links >= LINKS {
        return None;
    }
    let parent = path.parent()?;
    // A link whose target does not exist is followed, so that it does not count as being where the link is.
    if let Ok(target) = fs::read_link(path) {
        return real_path(&parent.join(target), links + 1);
    }
    match path.components().next_back()? {
        Component::Normal(name) => Some(real_path(parent, links)?.join(name)),
        Component::ParentDir => {
            let mut real = real_path(parent, links)?;
            real.pop();
            Some(real)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::Roots;
    use std::fs;
    use std::path::PathBuf;

    fn directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("sas-roots-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn contains_existing_and_missing_paths_below_a_root_only() {
        let base = directory("plain");
        let root = base.join("root");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(base.join("secret.sas"), "").unwrap();
        let roots = Roots::new(std::slice::from_ref(&root));
        assert!(roots.contains(&root));
        assert!(roots.contains(&root.join("sub").join("new.sas")));
        assert!(roots.contains(&root.join("no").join("such").join("file.sas")));
        assert!(roots.contains(&root.join("sub").join("..").join("a.sas")));
        assert!(!roots.contains(&base.join("secret.sas")));
        assert!(!roots.contains(&base.join("missing.sas")));
        assert!(!roots.contains(&root.join("..").join("secret.sas")));
        assert!(!roots.contains(&root.join("none").join("..").join("..").join("secret.sas")));
        assert!(!roots.contains(&base.join("root-sibling").join("a.sas")));
        assert!(!Roots::default().contains(&root));
        #[cfg(windows)]
        assert!(!roots.contains(std::path::Path::new(r"\\no-such-server\share\a.sas")));
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn follows_junctions_also_when_their_target_is_gone() {
        let base = directory("junction");
        let (root, target) = (base.join("root"), base.join("target"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&target).unwrap();
        let link = root.join("link");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&target).output();
        assert!(made.unwrap().status.success());
        let roots = Roots::new(std::slice::from_ref(&root));
        assert!(!roots.contains(&link.join("a.sas")));
        fs::remove_dir(&target).unwrap();
        assert!(!roots.contains(&link.join("a.sas")));
        assert!(!roots.contains(&link));
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn follows_symbolic_links_also_when_their_target_is_gone() {
        let base = directory("symlink");
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(base.join("gone.sas"), root.join("link.sas")).unwrap();
        let roots = Roots::new(std::slice::from_ref(&root));
        assert!(!roots.contains(&root.join("link.sas")));
        fs::remove_dir_all(base).unwrap();
    }
}
