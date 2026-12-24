//! How a project's window was left: what goes for the whole project, and what
//! goes for one checkout of it. Both are stored as JSON.
//!
//! Also the folders openAE keeps things in.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod paths;
pub use paths::{prune_dock, relative_path, resolve_relative};

/// The environment variable that puts everything openAE keeps in one folder of
/// its own, for test runs that mustn't touch the real ones.
const STATE_DIR_VAR: &str = "OPENAE_STATE_DIR";

/// What an installed openAE calls its folders.
const RELEASE: &str = "openAE";

/// Whether this is a release: `OPENAE_RELEASE` was set when it was compiled,
/// which only packaging does.
const IS_RELEASE: bool = option_env!("OPENAE_RELEASE").is_some();

/// What this copy calls its folders. One that somebody built has its own: its
/// database may be ahead of any release, or halfway between two.
const NAME: &str = if IS_RELEASE { RELEASE } else { "openAE-dev" };

/// Where openAE keeps things. A folder is `None` when this system has no place
/// for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folders {
    /// For the settings, which some companies carry from computer to computer.
    pub settings: Option<PathBuf>,
    /// For the database, its copies, the pictures and the log. They stay on
    /// this computer: a database can't be carried around while it is open.
    pub data: Option<PathBuf>,
}

impl Folders {
    /// The folders of this copy.
    pub fn find() -> Self {
        if let Some(folder) = one_folder() {
            return Self {
                settings: Some(folder.clone()),
                data: Some(folder),
            };
        }
        Self {
            settings: dirs::config_dir().map(|folder| folder.join(NAME)),
            data: dirs::data_local_dir().map(|folder| folder.join(NAME)),
        }
    }

    /// Gives a copy that somebody built the settings `file` of the installed
    /// openAE, if it has none yet. They go their own ways from then on.
    ///
    /// # Errors
    ///
    /// When the file is there but can't be copied.
    pub fn start_like_release(&self, file: &str) -> io::Result<()> {
        if IS_RELEASE || one_folder().is_some() {
            return Ok(());
        }
        let (Some(own), Some(all)) = (&self.settings, dirs::config_dir()) else {
            return Ok(());
        };
        let (from, to) = (all.join(RELEASE).join(file), own.join(file));
        if to.exists() || !from.is_file() {
            return Ok(());
        }
        fs::create_dir_all(own)?;
        fs::copy(from, to)?;
        Ok(())
    }
}

/// The one folder for everything, when [`STATE_DIR_VAR`] names it.
pub fn one_folder() -> Option<PathBuf> {
    std::env::var_os(STATE_DIR_VAR)
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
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
    /// The worktree the window shows, by its checkout. `None` for the
    /// project's own folder.
    pub checkout: Option<i64>,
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
            checkout: None,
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
