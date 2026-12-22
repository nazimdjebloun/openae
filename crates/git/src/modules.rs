//! Submodule updates and Git LFS: what the Source Control panel shows about
//! content that lives outside the repo's own objects, and the writes that
//! fetch it.
//!
//! LFS is read only when the repo's top `.gitattributes` names the `lfs`
//! filter, so a repo without LFS never starts `git lfs`.

use std::path::Path;

use crate::GitError;
use crate::cli::run_git;

/// A write that brings outside content in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleWrite {
    /// Clones the submodule if it isn't yet and checks out the commit the
    /// superproject records.
    UpdateSubmodule {
        /// Its folder, repo-relative with `/`.
        path: String,
    },
    /// [`ModuleWrite::UpdateSubmodule`] for every submodule.
    UpdateAllSubmodules,
    /// Downloads the LFS files the checkout only has pointers for.
    LfsPull,
}

/// Makes `write` with `git` in `workdir`.
///
/// # Errors
///
/// Git's words, such as a submodule URL that can't be reached, or git-lfs
/// not being installed.
pub fn write_module(workdir: &Path, write: &ModuleWrite) -> Result<(), GitError> {
    match write {
        ModuleWrite::UpdateSubmodule { path } => run_git(
            workdir,
            &["submodule", "update", "--init", "--", path.as_str()],
            None,
        ),
        ModuleWrite::UpdateAllSubmodules => {
            run_git(workdir, &["submodule", "update", "--init"], None)
        }
        ModuleWrite::LfsPull => run_git(workdir, &["lfs", "pull"], None),
    }
    .map(drop)
}

/// The worktree's LFS files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LfsStatus {
    /// `git lfs` runs. When it doesn't, the counts are 0.
    pub installed: bool,
    /// Files LFS tracks in the checkout.
    pub files: usize,
    /// Of those, files that are still pointers: not downloaded.
    pub missing: usize,
}

/// The worktree's LFS files, or `None` when the repo doesn't use LFS.
pub fn read_lfs(workdir: &Path) -> Option<LfsStatus> {
    let attributes = std::fs::read_to_string(workdir.join(".gitattributes")).ok()?;
    if !attributes.contains("filter=lfs") {
        return None;
    }
    let Ok(out) = run_git(workdir, &["lfs", "ls-files"], None) else {
        return Some(LfsStatus::default());
    };
    // `<oid> * <path>` for a downloaded file, `<oid> - <path>` for a pointer.
    let mut status = LfsStatus {
        installed: true,
        ..LfsStatus::default()
    };
    for line in out.lines() {
        let mut fields = line.split_whitespace();
        let (Some(_), Some(mark)) = (fields.next(), fields.next()) else {
            continue;
        };
        status.files += 1;
        if mark == "-" {
            status.missing += 1;
        }
    }
    Some(status)
}
