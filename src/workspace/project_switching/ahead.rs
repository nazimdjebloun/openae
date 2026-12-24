//! What a project shows first, read before its window turns to it: one step
//! from the old project to the whole new one, with nothing filling in after.

use std::path::PathBuf;
use std::time::Duration;

use projects::state::{WorkspaceState, resolve_relative};
use serde_json::Value;
use settings::Settings;

use crate::files::file_tree::{Listing, sort_order};

/// The longest a switch waits for the files and the branch. On a slow disk
/// they fill in after it, as they always could.
pub(super) const LONGEST: Duration = Duration::from_millis(120);

/// The files and the branch of a project about to be shown.
#[derive(Default)]
pub(in crate::workspace) struct Ahead {
    pub(in crate::workspace) listing: Listing,
    pub(super) branch: Option<String>,
}

/// What to read of the project at `root`.
pub(super) struct Wanted {
    pub(super) root: PathBuf,
    pub(super) settings: Settings,
    pub(super) expanded: Vec<String>,
    /// Nothing is known of its repo yet.
    pub(super) branch: bool,
}

impl Wanted {
    /// Reads it. Slow: it waits for the disk.
    pub(super) fn read(self) -> Ahead {
        let expanded = self
            .expanded
            .iter()
            .filter_map(|dir| resolve_relative(&self.root, dir))
            .collect();
        Ahead {
            branch: self
                .branch
                .then(|| git::current_branch(&self.root))
                .flatten(),
            listing: Listing::read(
                self.root,
                expanded,
                sort_order(self.settings.explorer_sort),
                self.settings.show_build_folders,
            ),
        }
    }
}

/// The conversations the tabs on show in a saved layout are about.
pub(super) fn shown_chats(saved: &WorkspaceState) -> Vec<String> {
    fn walk(node: &Value, found: &mut Vec<String>) {
        let info = &node["info"];
        if node["panel_name"] == "chat" {
            let id = info["panel"]["conversation"].as_str();
            found.extend(id.map(str::to_owned));
            return;
        }
        let children = node["children"].as_array().map_or(&[][..], Vec::as_slice);
        match info["tabs"]["active_index"].as_u64() {
            Some(active) => {
                if let Some(tab) = children.get(active as usize) {
                    walk(tab, found);
                }
            }
            None => children.iter().for_each(|child| walk(child, found)),
        }
    }
    let mut found = Vec::new();
    if let Some(dock) = &saved.layout.dock {
        for place in dock.as_object().into_iter().flat_map(|dock| dock.values()) {
            walk(place, &mut found);
        }
    }
    found
}
