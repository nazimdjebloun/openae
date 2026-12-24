//! Everything the app shows about a repo, read in one blocking call.
//!
//! The app's `RepoStore` runs [`read_snapshot`] on its background executor.
//! A [`Scope`] says which parts to read: a file edit only changes the status,
//! while a change under `.git` (a stage, commit, checkout, fetch) can change
//! anything. [`read_snapshot_paths`] is the cheap read after file edits: only
//! the edited paths' status.

use std::path::{Component, Path, PathBuf};

use crate::git_status::{GitStatus, repo_base};

use crate::error::GitError;
use crate::marks::tree_marks;
use crate::refs::{
    Refs, Stash, Submodule, Upstreams, WorktreeEntry, read_refs_in, read_stashes_in,
    read_submodules_in, read_worktrees_in,
};
use crate::repo::{RepoInfo, discover};
use crate::status::{WorktreeStatus, read_worktree_status_in, refresh_paths_in, split_ignored};

/// Which parts of a [`Snapshot`] to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scope {
    /// The split status and the tree marks.
    pub status: bool,
    /// Branches, tags, stashes, worktrees and submodules.
    pub refs: bool,
}

impl Scope {
    /// Only the status: what a file edit can change.
    pub const STATUS: Self = Self {
        status: true,
        refs: false,
    };
    /// Everything: what a change under `.git` can change.
    pub const ALL: Self = Self {
        status: true,
        refs: true,
    };

    /// Both scopes' parts.
    pub fn union(self, other: Self) -> Self {
        Self {
            status: self.status || other.status,
            refs: self.refs || other.refs,
        }
    }
}

/// One read of a repo. Parts outside the read's [`Scope`] are `None`, and the
/// caller keeps what it had for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Identity, `HEAD`, operation in progress, remotes. Always read.
    pub info: RepoInfo,
    /// The split status; also `None` for a bare repo.
    pub status: Option<WorktreeStatus>,
    /// The file tree's marks for the opened folder.
    pub marks: Option<GitStatus>,
    /// Branches and tags.
    pub refs: Option<Refs>,
    /// The stash list.
    pub stashes: Option<Vec<Stash>>,
    /// The repo's worktrees.
    pub worktrees: Option<Vec<WorktreeEntry>>,
    /// The worktree's submodules.
    pub submodules: Option<Vec<Submodule>>,
    /// Folders among the paths of a [`read_snapshot_paths`] that git ignores
    /// and that hold nothing it tracks. What changes there says nothing,
    /// until the rules or the index change.
    pub ignored: Vec<PathBuf>,
}

/// Reads the repo containing `root` (the folder the app opened). `None`
/// outside a repo. The repo is opened once and shared by every part read.
pub fn read_snapshot(root: &Path, scope: Scope) -> Result<Option<Snapshot>, GitError> {
    let Some((info, repo)) = discover(root)? else {
        return Ok(None);
    };
    let (status, marks) = if scope.status && info.workdir.is_some() {
        let status = read_worktree_status_in(&repo, &info)?;
        let marks = tree_marks(&info, &status, root);
        (Some(status), Some(marks))
    } else {
        (None, None)
    };
    let (refs, stashes, worktrees, submodules) = if scope.refs {
        let submodules = if info.workdir.is_some() {
            Some(read_submodules_in(&repo)?)
        } else {
            None
        };
        (
            Some(read_refs_in(&repo, &info, Upstreams::Counted)?),
            Some(read_stashes_in(&repo)?),
            Some(read_worktrees_in(&repo, &info)?),
            submodules,
        )
    } else {
        (None, None, None, None)
    };
    Ok(Some(Snapshot {
        info,
        status,
        marks,
        refs,
        stashes,
        worktrees,
        submodules,
        ignored: Vec::new(),
    }))
}

/// Reads the status of `paths` (files or folders that changed on disk, under
/// `root`) again and merges it into `prev`, the last status: what a file
/// edit can change, without scanning the whole work tree. Paths outside the
/// work tree are skipped, and so are those git ignores. Refs are not read. `None` outside a repo.
pub fn read_snapshot_paths(
    root: &Path,
    prev: &WorktreeStatus,
    paths: &[PathBuf],
) -> Result<Option<Snapshot>, GitError> {
    let Some((info, repo)) = discover(root)? else {
        return Ok(None);
    };
    let mut ignored = Vec::new();
    let (status, marks) = match info.workdir.as_deref() {
        Some(workdir) => {
            let base = repo_base(workdir, root);
            let relative = paths
                .iter()
                .filter_map(|path| repo_relative(&base, path))
                .collect();
            let split = split_ignored(&repo, prev, relative)?;
            ignored.extend(split.ignored.iter().map(|folder| base.join(folder)));
            let status = refresh_paths_in(&repo, &info, prev, split.kept)?;
            let marks = tree_marks(&info, &status, root);
            (Some(status), Some(marks))
        }
        None => (None, None),
    };
    Ok(Some(Snapshot {
        info,
        status,
        marks,
        refs: None,
        stashes: None,
        worktrees: None,
        submodules: None,
        ignored,
    }))
}

/// `path` relative to the work tree at `base`, with `/` between parts, or
/// `None` outside it. `""` (read everything) for the work tree itself, and
/// for a name that isn't Unicode, which a path read can't name.
fn repo_relative(base: &Path, path: &Path) -> Option<String> {
    let below = path.strip_prefix(base).ok()?;
    let parts: Option<Vec<&str>> = below
        .components()
        .map(|component| match component {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    Some(parts.map(|parts| parts.join("/")).unwrap_or_default())
}
