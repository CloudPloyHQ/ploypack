//! Read-only access to the app's files. Detection only ever reads a few small files by their
//! path relative to the app root, so a source can be a folder on disk or a map in a test.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// Files larger than this are treated as missing content (a lockfile can be big, but nothing
/// detection parses should be).
pub const MAX_READ: u64 = 2 * 1024 * 1024;

pub trait Source {
    /// Whether `path` (relative, `/`-separated) exists as a file or folder.
    fn exists(&self, path: &str) -> bool;
    /// The UTF-8 contents of the file at `path`, or `None` when it is missing, a folder, a
    /// symlink, too large or not UTF-8.
    fn read(&self, path: &str) -> Option<String>;
    /// The names in folder `dir` (`""` is the app root), sorted, folders ending in `/`.
    /// Symlinks and names that are not UTF-8 are left out; at most [`MAX_LIST`] entries.
    fn list(&self, dir: &str) -> Vec<String>;
}

pub const MAX_LIST: usize = 2000;

/// A folder on disk. Symlinks are never followed, so a repository cannot point detection at
/// files outside itself.
pub struct DirSource {
    root: PathBuf,
}

impl DirSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn resolve(&self, path: &str) -> Option<PathBuf> {
        let rel = Path::new(path);
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        // Refuse a symlink anywhere along the path.
        let mut at = self.root.clone();
        for c in rel.components() {
            at.push(c);
            if at.symlink_metadata().ok()?.file_type().is_symlink() {
                return None;
            }
        }
        Some(at)
    }
}

impl Source for DirSource {
    fn list(&self, dir: &str) -> Vec<String> {
        let at = if dir.is_empty() {
            Some(self.root.clone())
        } else {
            self.resolve(dir)
        };
        let Some(Ok(rd)) = at.map(std::fs::read_dir) else {
            return Vec::new();
        };
        let mut out: Vec<String> = rd
            .filter_map(Result::ok)
            .take(MAX_LIST)
            .filter_map(|e| {
                let ft = e.file_type().ok()?;
                if ft.is_symlink() {
                    return None;
                }
                let name = e.file_name().into_string().ok()?;
                Some(if ft.is_dir() {
                    format!("{name}/")
                } else {
                    name
                })
            })
            .collect();
        out.sort();
        out
    }

    fn exists(&self, path: &str) -> bool {
        self.resolve(path).is_some()
    }

    fn read(&self, path: &str) -> Option<String> {
        let p = self.resolve(path)?;
        let meta = p.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_READ {
            return None;
        }
        String::from_utf8(std::fs::read(p).ok()?).ok()
    }
}

/// An in-memory source for tests and for callers that already hold the files (brain reads a
/// file list over SSH). A path ending in `/` is a folder.
#[derive(Default, Clone)]
pub struct MemSource {
    files: BTreeMap<String, String>,
}

impl MemSource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn file(mut self, path: &str, body: &str) -> Self {
        self.files.insert(path.to_owned(), body.to_owned());
        self
    }

    pub fn dir(mut self, path: &str) -> Self {
        self.files
            .insert(format!("{}/", path.trim_end_matches('/')), String::new());
        self
    }
}

impl Source for MemSource {
    fn list(&self, dir: &str) -> Vec<String> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{}/", dir.trim_end_matches('/'))
        };
        let mut out: Vec<String> = self
            .files
            .keys()
            .filter_map(|k| k.strip_prefix(&prefix))
            .filter(|rest| !rest.is_empty())
            .map(|rest| match rest.split_once('/') {
                Some((d, _)) => format!("{d}/"),
                None => rest.to_owned(),
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn exists(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.files.contains_key(&format!("{path}/"))
    }

    fn read(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mem_source_lists_folders() {
        let s = MemSource::new()
            .file("a.txt", "")
            .file("cmd/x/main.go", "")
            .file("cmd/y/main.go", "")
            .dir("empty");
        assert_eq!(s.list(""), ["a.txt", "cmd/", "empty/"]);
        assert_eq!(s.list("cmd"), ["x/", "y/"]);
        assert!(s.list("empty").is_empty());
    }

    #[test]
    fn dir_source_refuses_escapes_and_symlinks() {
        let tmp = std::env::temp_dir().join(format!("ploypack-src-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("app")).unwrap();
        std::fs::write(tmp.join("secret"), "s").unwrap();
        std::fs::write(tmp.join("app/package.json"), "{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(tmp.join("secret"), tmp.join("app/.nvmrc")).unwrap();
        let s = DirSource::new(tmp.join("app"));
        assert_eq!(s.read("package.json").as_deref(), Some("{}"));
        assert_eq!(s.read("../secret"), None);
        assert_eq!(s.read("/etc/hosts"), None);
        assert_eq!(s.read(".nvmrc"), None);
        assert!(!s.exists(".nvmrc"));
        assert_eq!(s.list(""), ["package.json"]);
        assert!(s.list("../").is_empty());
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
