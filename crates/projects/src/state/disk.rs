//! Where `state.json` lives, and reading and writing it: atomic saves,
//! changes written over what another window saved, and a bad file set aside.

use std::io;
use std::path::{Path, PathBuf};

use persist::LoadProblem;
use persist::store::{set_aside as set_aside_file, write_atomic};

use super::{AppState, STATE_VERSION, StateChange, WorkspaceState};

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

/// Reads the state at `path`. A missing file gives the defaults. A corrupt
/// file, or one holding a folder of an unknown version, is renamed to
/// `<path>.bak` and the defaults (keeping the folders that were fine) are
/// returned with the problem.
pub fn load(path: &Path) -> (AppState, Option<LoadProblem>) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (AppState::default(), None),
        Err(err) => {
            return set_aside(
                path,
                AppState::default(),
                LoadProblem::Corrupt(err.to_string()),
            );
        }
    };
    let mut state: AppState = match serde_json::from_str(&text) {
        Ok(state) => state,
        Err(err) => {
            return set_aside(
                path,
                AppState::default(),
                LoadProblem::Corrupt(err.to_string()),
            );
        }
    };
    let unknown = state
        .workspaces
        .values()
        .map(|workspace| workspace.version)
        .find(|version| *version != STATE_VERSION);
    match unknown {
        Some(version) => {
            state
                .workspaces
                .retain(|_, workspace| workspace.version == STATE_VERSION);
            set_aside(path, state, LoadProblem::UnknownVersion(version))
        }
        None => (state, None),
    }
}

fn set_aside(
    path: &Path,
    state: AppState,
    problem: LoadProblem,
) -> (AppState, Option<LoadProblem>) {
    // Best effort: if the copy can't be made, the defaults still apply.
    set_aside_file(path);
    (state, Some(problem))
}

/// Writes `state` to `path` atomically, creating its folder if needed. The
/// temp file is unique per call; the rename over `path` is the commit point,
/// so a crash mid-write leaves the old file intact.
///
/// # Errors
///
/// Returns the I/O error from writing or renaming the file.
pub fn save(path: &Path, state: &AppState) -> io::Result<()> {
    write_atomic(path, state)
}

/// Reads the file at `path`, makes `changes` in order and writes it back:
/// one read and one write however many changes. Folders saved meanwhile by
/// another openAE window are kept unless a change replaces them.
///
/// # Errors
///
/// Returns the I/O error from reading or writing the file.
pub fn write_changes(path: &Path, changes: &[StateChange]) -> io::Result<()> {
    let (mut state, _) = load(path);
    for change in changes {
        state.apply(change);
    }
    save(path, &state)
}

/// Reads the file at `path`, puts `workspace` in for `root`, marks `root`
/// as the last folder, and writes it back. Other folders saved meanwhile (by
/// another openAE window) are kept.
///
/// # Errors
///
/// Returns the I/O error from reading or writing the file.
pub fn save_workspace(path: &Path, root: &Path, workspace: WorkspaceState) -> io::Result<()> {
    write_changes(
        path,
        &[StateChange::Saved {
            root: root.to_path_buf(),
            workspace,
        }],
    )
}
