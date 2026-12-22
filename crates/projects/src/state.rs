//! What openAE remembers between runs: the last folder, and for each folder its
//! pane layout, sidebar, expanded folders and window bounds.
//!
//! Everything lives in one `state.json` in the config folder. It is written
//! atomically (a temp file, then a rename). The app keeps the state in memory
//! and writes [`StateChange`]s over the file ([`write_changes`]), so what
//! another openAE window saved meanwhile is kept. A file that doesn't parse, or a
//! folder saved by a version this build doesn't know, is set aside as
//! `state.json.bak` and replaced by defaults.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod disk;
pub use disk::{STATE_DIR_VAR, load, save, save_workspace, state_dir, write_changes};
pub use persist::LoadProblem;
pub use persist::backup_path;
mod paths;
pub use paths::{prune_dock, relative_path, resolve_relative};

/// The version written into each [`WorkspaceState`]. Bump it when the format
/// changes in a way older data can't be read as.
pub const STATE_VERSION: u32 = 1;

/// The state file's name in [`state_dir`].
pub const STATE_FILE: &str = "state.json";

/// Every folder's state, and which folder was open last.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppState {
    /// The folder to reopen when openAE starts without one.
    #[serde(default)]
    pub last_root: Option<PathBuf>,
    /// Each folder's state, by its absolute path.
    #[serde(default)]
    pub workspaces: BTreeMap<PathBuf, WorkspaceState>,
    /// Folders opened lately, the latest first, at most [`RECENT_LIMIT`].
    #[serde(default)]
    pub recent: Vec<PathBuf>,
}

/// How many folders [`AppState::recent`] keeps.
pub const RECENT_LIMIT: usize = 10;

impl AppState {
    /// Folders to offer for switching to, the latest first: the recent
    /// list, then any other folder with saved state (a file from before
    /// the list was kept).
    pub fn recent_roots(&self) -> Vec<PathBuf> {
        let mut roots = self.recent.clone();
        for root in self.workspaces.keys() {
            if !roots.contains(root) {
                roots.push(root.clone());
            }
        }
        roots
    }

    /// Puts `root` at the front of the recent list.
    fn opened(&mut self, root: &Path) {
        self.recent.retain(|known| known != root);
        self.recent.insert(0, root.to_path_buf());
        self.recent.truncate(RECENT_LIMIT);
    }

    /// Makes `change` here, as [`write_changes`] makes it on disk.
    pub fn apply(&mut self, change: &StateChange) {
        match change {
            StateChange::Opened(root) => {
                self.last_root = Some(root.clone());
                self.opened(root);
            }
            StateChange::Saved { root, workspace } => {
                self.last_root = Some(root.clone());
                self.opened(root);
                self.workspaces.insert(root.clone(), workspace.clone());
            }
        }
    }
}

/// One change to what openAE remembers.
#[derive(Debug, Clone, PartialEq)]
pub enum StateChange {
    /// `root` was just opened: it becomes the folder to reopen and heads the
    /// recent list, before its window has saved anything.
    Opened(PathBuf),
    /// `root`'s window as it is now; `root` is also marked opened.
    Saved {
        /// The folder.
        root: PathBuf,
        /// Its window.
        workspace: WorkspaceState,
    },
}

/// One folder's window, as it was left.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceState {
    /// [`STATE_VERSION`] when it was written.
    pub version: u32,
    /// The pane layout as the dock dumps it, with tabs openAE can't reopen
    /// (sessions) already left out. `None` when no tab was open.
    #[serde(default)]
    pub dock: Option<Value>,
    /// Whether the sidebar was showing.
    pub sidebar_open: bool,
    /// Which list the sidebar showed.
    pub panel: SidebarPanel,
    /// Expanded folders, relative to the root with `/` separators, parents
    /// before children.
    #[serde(default)]
    pub expanded: Vec<String>,
    /// Where the window was, if known.
    #[serde(default)]
    pub window_bounds: Option<WindowBoundsState>,
    /// The diff tabs' view toggles.
    #[serde(default)]
    pub diff: DiffViewState,
    /// File tabs show the caret line's blame. On unless turned off.
    #[serde(default = "on")]
    pub inline_blame: bool,
}

fn on() -> bool {
    true
}

/// How diff tabs lay out their diff.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffViewState {
    /// Both whole files side by side, rather than inline.
    pub side_by_side: bool,
    /// Long lines wrap.
    pub wrap: bool,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            dock: None,
            sidebar_open: true,
            panel: SidebarPanel::Files,
            expanded: Vec::new(),
            window_bounds: None,
            diff: DiffViewState::default(),
            inline_blame: true,
        }
    }
}

/// Which list the sidebar shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarPanel {
    /// The file explorer.
    #[default]
    Files,
    /// The session list.
    Sessions,
    /// The Source Control panel.
    SourceControl,
    /// The GitHub panel.
    #[serde(rename = "github")]
    GitHub,
    /// The design system as a sidebar panel, in files written by older openAE.
    /// It is a main-pane tab now; restoring one of these opens Explorer.
    Gallery,
}

/// A window's place on screen, in logical pixels. `maximized` windows
/// reopen maximized over these bounds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowBoundsState {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
    /// Whether the window was maximized.
    #[serde(default)]
    pub maximized: bool,
}

#[cfg(test)]
mod tests;
