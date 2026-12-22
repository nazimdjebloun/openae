//! Cherry-picking and reverting single commits, with the `git` CLI.
//!
//! Both apply one commit's change on top of `HEAD` and commit it with the
//! commit's own message (a revert with git's `Revert "…"` message). A
//! conflict stops them half done: git leaves a cherry-pick or revert in
//! progress, which [`crate::step_operation`] continues, skips or aborts.

use std::path::Path;

use crate::GitError;
use crate::cli::run_git;

/// Applying one commit's change, or its opposite, on top of `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickWrite {
    /// Applies the commit's change and commits it.
    CherryPick {
        /// The commit, as a full id.
        commit: String,
        /// For a merge commit, the parent (1-based) its change is taken
        /// against; `None` for an ordinary commit.
        mainline: Option<u8>,
    },
    /// Commits the opposite of the commit's change.
    Revert {
        /// The commit, as a full id.
        commit: String,
        /// For a merge commit, the parent (1-based) to go back to.
        mainline: Option<u8>,
    },
}

/// Makes `write` with `git` in `workdir`.
///
/// # Errors
///
/// Git's words, such as a conflict (the operation is then in progress) or
/// local changes that the commit's change would overwrite.
pub fn write_pick(workdir: &Path, write: &PickWrite) -> Result<(), GitError> {
    let (verb, commit, mainline) = match write {
        PickWrite::CherryPick { commit, mainline } => ("cherry-pick", commit, mainline),
        PickWrite::Revert { commit, mainline } => ("revert", commit, mainline),
    };
    let parent = mainline.map(|parent| parent.to_string());
    let mut args = vec![verb];
    if verb == "revert" {
        args.push("--no-edit");
    }
    if let Some(parent) = &parent {
        args.extend(["-m", parent.as_str()]);
    }
    args.push(commit);
    run_git(workdir, &args, None).map(drop)
}
