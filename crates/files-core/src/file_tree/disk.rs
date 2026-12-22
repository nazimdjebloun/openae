//! What a batch of watcher paths means for the tree: hidden and
//! `.gitignore`d paths drop out, and loaded folders they touch reload.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use ignore::gitignore::Gitignore;

use super::{FileTreeModel, IGNORE_FILE, is_hidden_name_in};

/// What a batch of watcher events means for the tree.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DiskChanges {
    /// Changed paths the tree would show (not hidden, not ignored), for open
    /// files to reload.
    pub visible: Vec<PathBuf>,
    /// Loaded folders to read again, in path order.
    pub reload: Vec<PathBuf>,
    /// `.gitignore` files that changed. Read each again
    /// ([`FileTreeModel::set_ignore`]), then reload every loaded folder
    /// ([`FileTreeModel::loaded_dirs`]).
    pub ignore_files: Vec<PathBuf>,
}

impl FileTreeModel {
    /// Replaces the `.gitignore` rules of `dir` (none to drop them).
    pub fn set_ignore(&mut self, dir: PathBuf, rules: Option<Gitignore>) {
        match rules {
            Some(rules) => self.ignores.insert(dir, rules),
            None => self.ignores.remove(&dir),
        };
    }

    /// Sorts a batch of watcher paths: which are visible, which loaded
    /// folders must be read again (a changed path's parent, or the path
    /// itself), and which `.gitignore` files changed.
    pub fn disk_changes(&self, paths: Vec<PathBuf>) -> DiskChanges {
        let visible: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| !self.is_hidden(path) && !self.is_ignored(path))
            .collect();
        let mut reload = BTreeSet::new();
        for path in &visible {
            for dir in [path.parent(), Some(path.as_path())].into_iter().flatten() {
                if self.is_loaded(dir) {
                    reload.insert(dir.to_path_buf());
                }
            }
        }
        let ignore_files = visible
            .iter()
            .filter(|path| path.file_name() == Some(OsStr::new(IGNORE_FILE)))
            .cloned()
            .collect();
        DiskChanges {
            visible,
            reload: reload.into_iter().collect(),
            ignore_files,
        }
    }

    /// Whether `path` is inside a hidden folder. Only components below the
    /// root count, so a project inside e.g. `D:\target\` still works.
    fn is_hidden(&self, path: &Path) -> bool {
        path.strip_prefix(self.root())
            .unwrap_or(path)
            .components()
            .any(|component| is_hidden_name_in(component.as_os_str(), self.show_build_folders))
    }

    /// Whether a `.gitignore` in a folder above `path` ignores it. The
    /// nearest file that has a say wins, as in git.
    fn is_ignored(&self, path: &Path) -> bool {
        if self.ignores.is_empty() {
            return false;
        }
        // A path the tree knows has a known kind; a new or deleted one is
        // taken as a file, so a folder-only rule matches it through its
        // parent folders only.
        let is_dir = self
            .id(path)
            .and_then(|id| self.get(id))
            .is_some_and(|slot| slot.entry.is_dir);
        for dir in path.ancestors().skip(1) {
            let Some(rules) = self.ignores.get(dir) else {
                continue;
            };
            let verdict = rules.matched_path_or_any_parents(path, is_dir);
            if verdict.is_ignore() {
                return true;
            }
            if verdict.is_whitelist() {
                return false;
            }
        }
        false
    }
}
