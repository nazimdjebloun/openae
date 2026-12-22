//! Staging, unstaging and discarding whole files, through the `git` CLI.
//!
//! Paths are repo-relative with `/`, as [`FileEntry::path`](crate::FileEntry)
//! gives them. A staged rename is two paths (where it went and where it came
//! from): pass both to unstage it whole.

use std::path::Path;

use crate::GitError;
use crate::cli::{run_git, run_git_on_paths};

/// Stages `paths` as they are on disk: edits, new files and deletions.
pub fn stage(workdir: &Path, paths: &[String]) -> Result<(), GitError> {
    run_git_on_paths(workdir, &["add", "--all"], paths).map(drop)
}

/// Stages every change in the worktree.
pub fn stage_all(workdir: &Path) -> Result<(), GitError> {
    run_git(workdir, &["add", "--all"], None).map(drop)
}

/// Takes `paths` out of the index: back to `HEAD`, or to nothing before the
/// first commit. The files on disk don't change.
pub fn unstage(workdir: &Path, paths: &[String]) -> Result<(), GitError> {
    run_git_on_paths(workdir, &["reset", "-q"], paths).map(drop)
}

/// Unstages everything. The files on disk don't change.
pub fn unstage_all(workdir: &Path) -> Result<(), GitError> {
    run_git(workdir, &["reset", "-q"], None).map(drop)
}

/// Puts `paths` on disk back to what is staged for them (what `HEAD` has
/// when nothing is). Their unstaged changes are lost; staged ones stay.
/// Untracked files are not git's to restore: remove those instead.
pub fn discard(workdir: &Path, paths: &[String]) -> Result<(), GitError> {
    run_git_on_paths(workdir, &["restore", "--worktree"], paths).map(drop)
}
