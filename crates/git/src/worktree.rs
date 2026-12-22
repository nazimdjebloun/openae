//! Adding, removing, locking and pruning worktrees, with the `git` CLI.
//!
//! A worktree is another checked-out folder of the same repo: its own files,
//! index and `HEAD`, sharing the history and branches. A branch can be
//! checked out in only one worktree at a time; git refuses a second.
//!
//! Removing one deletes its folder, so it refuses a worktree with changes
//! or untracked files unless forced; the branch it had checked out stays.

use std::path::{Path, PathBuf};

use crate::GitError;
use crate::cli::run_git;

/// A change to the repo's worktrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeWrite {
    /// A new worktree at `path`, which must not exist yet (or be empty).
    Add {
        /// The new folder.
        path: PathBuf,
        /// The branch to check out there. An existing local branch; or a
        /// remote branch's name (`feature` for `origin/feature`), which
        /// makes a local branch tracking it; or, with `create`, a new one.
        branch: String,
        /// Make `branch` as a new branch.
        create: bool,
        /// Where a new branch starts; `HEAD` when `None`.
        start: Option<String>,
    },
    /// Removes a linked worktree and deletes its folder.
    Remove {
        /// Its folder.
        path: PathBuf,
        /// Even with uncommitted changes or untracked files, which are lost.
        force: bool,
    },
    /// Locks a worktree so it isn't pruned (it lives on a drive that comes
    /// and goes, say).
    Lock {
        /// Its folder.
        path: PathBuf,
        /// Why, for whoever finds it locked.
        reason: Option<String>,
    },
    /// Unlocks a worktree.
    Unlock {
        /// Its folder.
        path: PathBuf,
    },
    /// Forgets worktrees whose folders are gone.
    Prune,
}

/// Makes `write` with `git` in `workdir`.
///
/// # Errors
///
/// Git's words, such as a branch checked out elsewhere, a folder that
/// isn't empty, or changes in a worktree being removed.
pub fn write_worktree(workdir: &Path, write: &WorktreeWrite) -> Result<(), GitError> {
    let path = |path: &PathBuf| path.to_string_lossy().into_owned();
    let args: Vec<String> = match write {
        WorktreeWrite::Add {
            path: folder,
            branch,
            create,
            start,
        } => {
            let mut args = vec!["worktree".to_owned(), "add".to_owned()];
            if *create {
                args.extend(["-b".to_owned(), branch.clone(), path(folder)]);
                args.extend(start.clone());
            } else {
                args.extend([path(folder), branch.clone()]);
            }
            args
        }
        WorktreeWrite::Remove {
            path: folder,
            force,
        } => {
            let mut args = vec!["worktree".to_owned(), "remove".to_owned()];
            if *force {
                args.push("--force".to_owned());
            }
            args.push(path(folder));
            args
        }
        WorktreeWrite::Lock {
            path: folder,
            reason,
        } => {
            let mut args = vec!["worktree".to_owned(), "lock".to_owned()];
            if let Some(reason) = reason.as_deref().filter(|reason| !reason.is_empty()) {
                args.extend(["--reason".to_owned(), reason.to_owned()]);
            }
            args.push(path(folder));
            args
        }
        WorktreeWrite::Unlock { path: folder } => {
            vec!["worktree".to_owned(), "unlock".to_owned(), path(folder)]
        }
        WorktreeWrite::Prune => vec!["worktree".to_owned(), "prune".to_owned()],
    };
    run_git(workdir, &args, None).map(drop)
}

/// Whether a failed remove was refused for the worktree's changes, so the
/// caller can offer to force it.
pub fn is_dirty_worktree(message: &str) -> bool {
    let said = message.to_ascii_lowercase();
    said.contains("contains modified or untracked files") || said.contains("use --force to delete")
}

/// Where a new worktree for `branch` goes by default: beside the repo's
/// folder, named after both (`app` + `feature/login` → `app-feature-login`).
pub fn default_worktree_path(main: &Path, branch: &str) -> PathBuf {
    let name = main.file_name().map_or_else(
        || "repo".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let branch: String = branch
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    main.with_file_name(format!("{name}-{branch}"))
}
