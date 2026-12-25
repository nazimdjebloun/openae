//! What a batch of watcher paths means for the tree: paths it doesn't list
//! drop out, and loaded folders they touch reload.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use ignore::gitignore::Gitignore;

use super::entries::is_ignored;
use super::{FileTreeModel, IGNORE_FILE, is_hidden_name_in};

/// What a batch of watcher events means for the tree.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DiskChanges {
    /// Changed paths the tree would show: not hidden, and not ignored unless
    /// those are listed too.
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
            .filter(|path| {
                !self.is_hidden(path) && (self.options.ignored || !self.is_ignored(path))
            })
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
            // Packages bring their own. In an ignored folder they change
            // nothing.
            .filter(|path| !self.is_ignored(path))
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
            .any(|component| is_hidden_name_in(component.as_os_str(), self.options.build_folders))
    }

    /// Whether a `.gitignore` in a folder above `path` ignores it.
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
        let rules: Vec<(&Path, &Gitignore)> = path
            .ancestors()
            .skip(1)
            .filter_map(|dir| Some((dir, self.ignores.get(dir)?)))
            .collect();
        is_ignored(self.root(), path, is_dir, &rules)
    }
}
