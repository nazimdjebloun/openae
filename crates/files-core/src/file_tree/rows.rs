//! The tree as views read it: nested nodes, or flat rows in display order.

use std::fmt::Write as _;

use super::{Entry, FileTreeModel, NodeId};

/// A loaded entry with, for a loaded folder, its children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// The file or folder.
    pub entry: Entry,
    /// Whether the folder is open. Always false for files.
    pub expanded: bool,
    /// The folder's children, when loaded (even if it is collapsed).
    pub children: Vec<Node>,
}

/// One line of the tree as shown: an entry under an open path of folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    /// The node, stable while it stays in the tree.
    pub id: NodeId,
    /// 0 for the root's children.
    pub depth: usize,
    /// The file or folder.
    pub entry: &'a Entry,
    /// Whether the folder is open. Always false for files.
    pub expanded: bool,
}

impl FileTreeModel {
    /// The loaded part of the tree, under the root.
    pub fn nodes(&self) -> Vec<Node> {
        self.build(&mut |entry, expanded, children| Node {
            entry: entry.clone(),
            expanded,
            children,
        })
    }

    /// Makes one value per loaded node under the root, in display order, by
    /// calling `make` with the node's entry, whether it is an open folder, and
    /// the values already made for its loaded children. Like [`Self::nodes`]
    /// but without copying the tree first: a view builds its rows directly.
    pub fn build<T>(&self, make: &mut impl FnMut(&Entry, bool, Vec<T>) -> T) -> Vec<T> {
        self.build_in(self.root, make)
    }

    fn build_in<T>(&self, dir: NodeId, make: &mut impl FnMut(&Entry, bool, Vec<T>) -> T) -> Vec<T> {
        let Some(children) = &self.slot(dir).children else {
            return Vec::new();
        };
        let mut built = Vec::with_capacity(children.len());
        for &child in children {
            let slot = self.slot(child);
            let below = self.build_in(child, make);
            built.push(make(&slot.entry, slot.entry.is_dir && slot.expanded, below));
        }
        built
    }

    /// The tree as shown: every entry under the root whose folders are all
    /// open, in display order.
    pub fn visible_rows(&self) -> Vec<Row<'_>> {
        let mut rows = Vec::new();
        self.push_rows(self.root, 0, &mut rows);
        rows
    }

    fn push_rows<'a>(&'a self, dir: NodeId, depth: usize, rows: &mut Vec<Row<'a>>) {
        let Some(children) = &self.slot(dir).children else {
            return;
        };
        for &child in children {
            let slot = self.slot(child);
            let expanded = slot.entry.is_dir && slot.expanded;
            rows.push(Row {
                id: child,
                depth,
                entry: &slot.entry,
                expanded,
            });
            if expanded {
                self.push_rows(child, depth + 1, rows);
            }
        }
    }

    /// The tree as the user sees it, one entry per line: `▾ name/` for an open
    /// folder, `▸ name/` for a closed one, two spaces of indent per level.
    pub fn outline(&self) -> String {
        let mut out = String::new();
        for row in self.visible_rows() {
            let indent = "  ".repeat(row.depth);
            let name = &row.entry.name;
            // Writing to a String can't fail.
            let _ = match (row.entry.is_dir, row.expanded) {
                (true, true) => writeln!(out, "{indent}▾ {name}/"),
                (true, false) => writeln!(out, "{indent}▸ {name}/"),
                (false, _) => writeln!(out, "{indent}  {name}"),
            };
        }
        out
    }
}
