//! Making, applying and dropping stashes, with the `git` CLI.
//!
//! A stash is named by its commit, not its place in the list: `stash@{2}`
//! means another stash once a new one is pushed, and the app may hold a
//! list read a moment ago. The place is looked up when the command runs.
//!
//! Applying keeps the stash; popping drops it only if it applied cleanly
//! (git keeps it on a conflict), so nothing is lost either way.

use std::path::Path;

use crate::GitError;
use crate::cli::run_git;
use crate::repo::CommitId;

/// A change to the stash list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StashWrite {
    /// Stashes the uncommitted changes, staged and unstaged.
    Push {
        /// Its message; git's own (`WIP on main: …`) when `None`.
        message: Option<String>,
        /// Untracked files go into the stash too.
        include_untracked: bool,
    },
    /// Puts a stash's changes back into the files.
    Apply {
        /// The stash commit.
        commit: CommitId,
        /// Drop it once it applied cleanly.
        pop: bool,
    },
    /// Throws a stash away.
    Drop {
        /// The stash commit.
        commit: CommitId,
    },
}

/// Makes `write` with `git` in `workdir`.
///
/// # Errors
///
/// Nothing to stash, a stash that is gone, or git's words for a conflict.
pub fn write_stash(workdir: &Path, write: &StashWrite) -> Result<(), GitError> {
    match write {
        StashWrite::Push {
            message,
            include_untracked,
        } => {
            let mut args = vec!["stash", "push"];
            if *include_untracked {
                args.push("--include-untracked");
            }
            if let Some(message) = message.as_deref().filter(|m| !m.trim().is_empty()) {
                args.extend(["--message", message]);
            }
            let said = run_git(workdir, &args, None)?;
            if said.contains("No local changes to save") {
                return Err(GitError::Command {
                    command: "git stash".into(),
                    message: "There are no changes to stash.".into(),
                });
            }
            Ok(())
        }
        StashWrite::Apply { commit, pop } => {
            let name = stash_name(workdir, commit)?;
            let verb = if *pop { "pop" } else { "apply" };
            run_git(workdir, &["stash", verb, &name], None).map(drop)
        }
        StashWrite::Drop { commit } => {
            let name = stash_name(workdir, commit)?;
            run_git(workdir, &["stash", "drop", &name], None).map(drop)
        }
    }
}

/// `stash@{n}` for the stash at `commit`, as the list stands now.
fn stash_name(workdir: &Path, commit: &CommitId) -> Result<String, GitError> {
    let list = run_git(workdir, &["stash", "list", "--format=%H"], None)?;
    let hex = commit.hex();
    list.lines()
        .position(|line| line.trim() == hex)
        .map(|index| format!("stash@{{{index}}}"))
        .ok_or_else(|| GitError::Command {
            command: "git stash".into(),
            message: "That stash is gone: it was applied or dropped already.".into(),
        })
}
