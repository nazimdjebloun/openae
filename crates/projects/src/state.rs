//! How a project's window was left: what goes for the whole project, and what
//! goes for one checkout of it. Both are stored as JSON.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod paths;
pub use paths::{prune_dock, relative_path, resolve_relative};

/// The environment variable that moves the state folder, for test runs that
/// mustn't touch the real one.
pub const STATE_DIR_VAR: &str = "OPENAE_STATE_DIR";

/// Where everything openAE remembers lives: [`STATE_DIR_VAR`] if set, else
/// `openAE` in the user's config folder.
pub fn state_dir() -> Option<PathBuf> {
    std::env::var_os(STATE_DIR_VAR)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::config_dir().map(|config| config.join("openAE")))
}

/// A window on a checkout, as it was left.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkspaceState {
    /// What every checkout of the project shares.
    pub view: ProjectView,
    /// What is this checkout's own.
    pub layout: CheckoutLayout,
}

/// What a project's windows look like, whichever checkout they show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectView {
    /// Whether the sidebar was showing.
    pub sidebar_open: bool,
    /// How wide it was dragged, in pixels. `None` until it is, for the width
    /// in the settings.
    pub sidebar_width: Option<u16>,
    /// Which list the sidebar showed.
    pub panel: SidebarPanel,
    /// Where the window was, if known.
    pub window_bounds: Option<WindowBoundsState>,
    /// The diff tabs' view toggles.
    pub diff: DiffViewState,
    /// File tabs show the caret line's blame. On unless turned off.
    pub inline_blame: bool,
}

impl Default for ProjectView {
    fn default() -> Self {
        Self {
            sidebar_open: true,
            sidebar_width: None,
            panel: SidebarPanel::Files,
            window_bounds: None,
            diff: DiffViewState::default(),
            inline_blame: true,
        }
    }
}

/// The tabs and open folders of one checkout.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckoutLayout {
    /// The pane layout as the dock dumps it, with tabs openAE can't reopen
    /// already left out. `None` when no tab was open.
    pub dock: Option<Value>,
    /// Expanded folders, relative to the root with `/` separators, parents
    /// before children.
    pub expanded: Vec<String>,
}

/// How diff tabs lay out their diff.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffViewState {
    /// Both whole files side by side, rather than inline.
    pub side_by_side: bool,
    /// Long lines wrap.
    pub wrap: bool,
}

/// Which list the sidebar shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarPanel {
    /// The file explorer.
    #[default]
    Files,
    /// The chat list.
    Chats,
    /// The Source Control panel.
    SourceControl,
    /// The GitHub panel.
    #[serde(rename = "github")]
    GitHub,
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
