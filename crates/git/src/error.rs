//! Errors from the local git layer.

use std::path::PathBuf;

/// Why a git call failed. Each variant names the folder it was about and
/// carries gix's own message for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitError {
    /// A repo was found but could not be opened (corrupt, unreadable, or not
    /// trusted).
    #[error("cannot open the git repository at {}: {message}", path.display())]
    Open {
        /// The folder that was opened.
        path: PathBuf,
        /// gix's message.
        message: String,
    },
    /// The call needs a checked-out worktree and the repo is bare.
    #[error("{} is a bare repository: it has no working files", path.display())]
    NoWorktree {
        /// The repo's git dir.
        path: PathBuf,
    },
    /// The repo opened, but part of it could not be read.
    #[error("cannot read {what} in {}: {message}", path.display())]
    Read {
        /// The repo's git dir.
        path: PathBuf,
        /// What was being read, such as "HEAD".
        what: &'static str,
        /// gix's message.
        message: String,
    },
    /// `git` couldn't be started: it isn't installed, or isn't on `PATH`.
    #[error("Git isn't installed, or isn't on PATH")]
    NoGit,
    /// A `git` command was stopped before it finished, as asked.
    #[error("{command} was cancelled")]
    Cancelled {
        /// The command, such as `git fetch`.
        command: String,
    },
    /// A `git` command failed. The message is git's own, made readable.
    #[error("{message}")]
    Command {
        /// The command, such as `git add`.
        command: String,
        /// What git said.
        message: String,
    },
}
