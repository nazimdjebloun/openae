//! The file tree's model: which folders are loaded, loading or expanded, and
//! what a batch of disk changes means for them.
//!
//! The model decides; the caller does the I/O. It calls [`read_dir_sorted`]
//! (off the UI thread) for each folder [`FileTreeModel::start_load`] accepts,
//! hands the result to [`FileTreeModel::finish_load`], and renders
//! [`FileTreeModel::nodes`]. It also hands over each loaded folder's
//! `.gitignore` ([`read_ignore_file`], [`FileTreeModel::set_ignore`]), so
//! changes to ignored paths are only reported when those are listed.
//!
//! Nodes live in an arena: each has a [`NodeId`] that stays the same while
//! the node is in the tree, through reloads of its folder.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The rules of a folder's `.gitignore`, as [`read_ignore_file`] reads them.
pub use ignore::gitignore::Gitignore;

mod entries;
pub use entries::{
    BUILD_NAMES, Entry, HIDDEN_NAMES, IGNORE_FILE, ListOptions, SortOrder, is_hidden_name,
    is_hidden_name_in, read_dir_sorted, read_dir_sorted_with, read_ignore_file, rules_above,
    sort_entries, sort_entries_with,
};

mod disk;
mod expand;
mod load;
pub use disk::DiskChanges;
mod rows;
pub use rows::{Node, Row};
#[cfg(test)]
mod tests;

/// A node's place in the arena. Stays the same while the node is in the
/// tree; reused once it is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

/// One file or folder in the arena.
#[derive(Debug)]
struct Slot {
    entry: Entry,
    /// `None` only for the root.
    parent: Option<NodeId>,
    /// The folder's children in display order, or `None` while not loaded.
    children: Option<Vec<NodeId>>,
    expanded: bool,
    loading: bool,
    /// It changed while loading: what comes back may already be old.
    load_again: bool,
}

/// See the module docs.
#[derive(Debug)]
pub struct FileTreeModel {
    root: NodeId,
    /// Live nodes are `Some`; freed ones are `None` and listed in `free`.
    slots: Vec<Option<Slot>>,
    free: Vec<NodeId>,
    /// Every live node by path.
    index: HashMap<PathBuf, NodeId>,
    /// `.gitignore` rules by the folder they sit in.
    ignores: HashMap<PathBuf, Gitignore>,
    /// Folders to open as soon as they appear (saved state being restored),
    /// by the folder holding them, so each load looks up only its own.
    pending: HashMap<PathBuf, HashSet<PathBuf>>,
    /// What counts as visible. `.git` never does.
    options: ListOptions,
}

impl FileTreeModel {
    /// A tree with nothing loaded. Start by loading `root`.
    pub fn new(root: PathBuf) -> Self {
        let name = root.file_name().map_or_else(
            || root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let mut this = Self {
            root: NodeId(0),
            slots: Vec::new(),
            free: Vec::new(),
            index: HashMap::new(),
            ignores: HashMap::new(),
            pending: HashMap::new(),
            options: ListOptions::default(),
        };
        this.root = this.alloc(Slot {
            entry: Entry {
                path: root,
                name,
                is_dir: true,
                ignored: false,
                modified: None,
            },
            parent: None,
            children: None,
            expanded: true,
            loading: false,
            load_again: false,
        });
        this
    }

    /// The folder the tree shows.
    pub fn root(&self) -> &Path {
        &self.slot(self.root).entry.path
    }

    /// What the folders are read with.
    pub fn options(&self) -> ListOptions {
        self.options
    }

    /// Sets what the folders are read with. Those already loaded keep their
    /// entries; the caller reads them again.
    pub fn set_options(&mut self, options: ListOptions) {
        self.options = options;
    }

    /// Whether the root has nothing to show.
    pub fn is_empty(&self) -> bool {
        self.slot(self.root)
            .children
            .as_ref()
            .is_none_or(Vec::is_empty)
    }

    /// The node showing `path`, if it is in the tree.
    pub fn id(&self, path: &Path) -> Option<NodeId> {
        self.index.get(path).copied()
    }

    /// The folder holding node `id`; `None` for the root or a node no
    /// longer in the tree.
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.get(id)?.parent
    }

    /// The entry of node `id`, if it is still in the tree.
    pub fn entry(&self, id: NodeId) -> Option<&Entry> {
        self.get(id).map(|slot| &slot.entry)
    }

    // The arena ----------------------------------------------------------------

    fn get(&self, id: NodeId) -> Option<&Slot> {
        self.slots.get(id.0 as usize)?.as_ref()
    }

    fn get_mut(&mut self, id: NodeId) -> Option<&mut Slot> {
        self.slots.get_mut(id.0 as usize)?.as_mut()
    }

    /// A node the tree holds. Ids handed out internally always are.
    fn slot(&self, id: NodeId) -> &Slot {
        self.get(id)
            .unwrap_or_else(|| unreachable!("node {id:?} is live"))
    }

    fn alloc(&mut self, slot: Slot) -> NodeId {
        let path = slot.entry.path.clone();
        let id = match self.free.pop() {
            Some(id) => {
                self.slots[id.0 as usize] = Some(slot);
                id
            }
            None => {
                let id = NodeId(u32::try_from(self.slots.len()).unwrap_or(u32::MAX));
                self.slots.push(Some(slot));
                id
            }
        };
        self.index.insert(path, id);
        id
    }

    /// Frees `id` and everything under it.
    fn free_subtree(&mut self, id: NodeId) {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            let Some(slot) = self.slots.get_mut(id.0 as usize).and_then(Option::take) else {
                continue;
            };
            if self.index.get(&slot.entry.path) == Some(&id) {
                self.index.remove(&slot.entry.path);
            }
            stack.extend(slot.children.into_iter().flatten());
            self.free.push(id);
        }
    }
}
