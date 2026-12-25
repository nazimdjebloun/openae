//! Loading a folder's children, and reconciling a reload with the nodes
//! already shown so their ids survive.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use super::{Entry, FileTreeModel, NodeId, Slot};

impl FileTreeModel {
    /// Marks `dir` as loading. False if a load is already running, or `dir`
    /// isn't a folder in the tree, in which case the caller skips it. A
    /// running load is then followed by another: see [`Self::load_again`].
    pub fn start_load(&mut self, dir: &Path) -> bool {
        let Some(slot) = self.id(dir).and_then(|id| self.get_mut(id)) else {
            return false;
        };
        if !slot.entry.is_dir {
            return false;
        }
        slot.load_again = slot.loading;
        !std::mem::replace(&mut slot.loading, true)
    }

    /// Whether `dir`, just loaded, was asked for again meanwhile and should
    /// be loaded once more. Forgets it was.
    pub fn load_again(&mut self, dir: &Path) -> bool {
        self.id(dir)
            .and_then(|id| self.get_mut(id))
            .is_some_and(|slot| std::mem::take(&mut slot.load_again))
    }

    /// Stores a folder's entries. Children that are still there (same name
    /// and kind) keep their node, so their expansion and loaded children
    /// survive; the rest are dropped. A folder that can't be read (it was
    /// deleted, or access is denied) is dropped and collapsed.
    ///
    /// Returns whether the tree changed: false when a folder read again
    /// lists exactly what it did, so there is nothing to redraw.
    pub fn finish_load(&mut self, dir: PathBuf, result: io::Result<Vec<Entry>>) -> bool {
        let Some(id) = self.id(&dir) else {
            return false;
        };
        let Some(slot) = self.get_mut(id) else {
            return false;
        };
        slot.loading = false;
        let unchanged = match (&result, &self.slot(id).children) {
            (Ok(entries), Some(previous)) => self.same_children(previous, entries),
            _ => false,
        };
        if unchanged {
            return false;
        }
        let previous = self
            .get_mut(id)
            .and_then(|slot| slot.children.take())
            .unwrap_or_default();
        match result {
            Ok(entries) => {
                let children = self.reconcile(id, previous, entries);
                if let Some(slot) = self.get_mut(id) {
                    slot.children = Some(children);
                }
            }
            Err(_) => {
                for child in previous {
                    self.free_subtree(child);
                }
                if let Some(slot) = self.get_mut(id) {
                    slot.expanded = false;
                }
            }
        }
        true
    }

    /// Whether the nodes `previous` hold exactly `entries`, in order.
    fn same_children(&self, previous: &[NodeId], entries: &[Entry]) -> bool {
        previous.len() == entries.len()
            && previous.iter().zip(entries).all(|(&child, entry)| {
                self.get(child).is_some_and(|slot| {
                    slot.entry.is_dir == entry.is_dir
                        && slot.entry.ignored == entry.ignored
                        && slot.entry.name == entry.name
                })
            })
    }

    /// The new children of `parent`: `previous` nodes matching an entry by
    /// name and kind are kept, the others freed, and new entries added.
    fn reconcile(
        &mut self,
        parent: NodeId,
        previous: Vec<NodeId>,
        entries: Vec<Entry>,
    ) -> Vec<NodeId> {
        let matched: Vec<Option<NodeId>> = if previous.is_empty() {
            // A first load: every entry is new. Room for them all up front
            // saves growing the index again and again in a big folder.
            self.index.reserve(entries.len());
            self.slots
                .reserve(entries.len().saturating_sub(self.free.len()));
            vec![None; entries.len()]
        } else {
            // Borrowed names, so matching costs no copies of them.
            let mut kept: HashMap<(&str, bool), NodeId> = previous
                .iter()
                .filter_map(|&child| {
                    let entry = &self.get(child)?.entry;
                    Some(((entry.name.as_str(), entry.is_dir), child))
                })
                .collect();
            let matched = entries
                .iter()
                .map(|entry| kept.remove(&(entry.name.as_str(), entry.is_dir)))
                .collect();
            let gone: Vec<NodeId> = kept.into_values().collect();
            // Free first, so a path that changed kind is indexed only once.
            for child in gone {
                self.free_subtree(child);
            }
            matched
        };
        entries
            .into_iter()
            .zip(matched)
            .map(|(entry, matched)| match matched {
                Some(child) => {
                    if let Some(slot) = self.get_mut(child) {
                        slot.entry = entry;
                    }
                    child
                }
                None => self.alloc(Slot {
                    entry,
                    parent: Some(parent),
                    children: None,
                    expanded: false,
                    loading: false,
                    load_again: false,
                }),
            })
            .collect()
    }

    /// Whether `dir`'s entries are loaded.
    pub fn is_loaded(&self, dir: &Path) -> bool {
        self.id(dir)
            .and_then(|id| self.get(id))
            .is_some_and(|slot| slot.children.is_some())
    }

    /// True until the root's first load finishes.
    pub fn is_loading_root(&self) -> bool {
        let root = self.slot(self.root);
        root.loading && root.children.is_none()
    }

    /// Every loaded folder, the root first, in display order.
    pub fn loaded_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            let slot = self.slot(id);
            if let Some(children) = &slot.children {
                dirs.push(slot.entry.path.clone());
                stack.extend(children.iter().rev());
            }
        }
        dirs
    }
}
