//! Which folders are open, including ones asked open before they loaded.

use std::path::{Path, PathBuf};

use super::{FileTreeModel, NodeId};

impl FileTreeModel {
    /// Records that `dir` was opened. True if it isn't loaded yet, so the
    /// caller should load it.
    pub fn expand(&mut self, dir: PathBuf) -> bool {
        let Some(slot) = self.id(&dir).and_then(|id| self.get_mut(id)) else {
            return false;
        };
        if !slot.entry.is_dir {
            return false;
        }
        slot.expanded = true;
        slot.children.is_none()
    }

    /// Records that `dir` was closed.
    pub fn collapse(&mut self, dir: &Path) {
        if let Some(slot) = self.id(dir).and_then(|id| self.get_mut(id)) {
            slot.expanded = false;
        }
    }

    /// Closes every folder.
    pub fn collapse_all(&mut self) {
        let root = self.root;
        for (ix, slot) in self.slots.iter_mut().enumerate() {
            if let Some(slot) = slot
                && ix != root.0 as usize
            {
                slot.expanded = false;
            }
        }
    }

    /// Folders to open once their parent loads, such as the ones open when
    /// openAE last closed. Call [`Self::take_pending_children`] after each load.
    pub fn expand_when_loaded(&mut self, dirs: impl IntoIterator<Item = PathBuf>) {
        for dir in dirs {
            if let Some(parent) = dir.parent() {
                self.pending
                    .entry(parent.to_path_buf())
                    .or_default()
                    .insert(dir);
            }
        }
    }

    /// After `dir` loads: its child folders that were waiting to open, now
    /// marked open. Load each of them. A waiting folder that isn't there
    /// any more stops waiting.
    pub fn take_pending_children(&mut self, dir: &Path) -> Vec<PathBuf> {
        let waiting = self.pending.remove(dir).unwrap_or_default();
        let mut opened = Vec::new();
        for path in waiting {
            if let Some(slot) = self.id(&path).and_then(|id| self.get_mut(id))
                && slot.entry.is_dir
            {
                slot.expanded = true;
                opened.push(path);
            }
        }
        opened.sort();
        opened
    }

    /// The open folders below the root that can be seen (every folder above
    /// them open too), parents before children.
    pub fn expanded_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let mut stack: Vec<NodeId> = self
            .slot(self.root)
            .children
            .iter()
            .flatten()
            .rev()
            .copied()
            .collect();
        while let Some(id) = stack.pop() {
            let slot = self.slot(id);
            if slot.entry.is_dir && slot.expanded {
                dirs.push(slot.entry.path.clone());
                stack.extend(slot.children.iter().flatten().rev());
            }
        }
        dirs
    }
}
