//! What was last known of a repo whose store went away, for the next one.
//!
//! A window that turns to another project makes new stores, and turning back
//! would show no branch, no count and no changes until git was read again. A
//! new store starts from this instead, and its first read puts it right.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use git::git_status::GitStatus;
use git::{Refs, RepoInfo, Stash, Submodule, WorktreeEntry, WorktreeStatus};
use gpui_kit::{App, BorrowAppContext as _, Global};

use super::RepoStore;

/// How many repos are remembered. A folder may hold dozens.
const MOST: usize = 64;

#[derive(Default)]
struct Memory {
    repos: HashMap<PathBuf, Known>,
    /// Branches read before the repo's first store was made.
    branches: HashMap<PathBuf, String>,
}

impl Global for Memory {}

struct Known {
    info: Option<Arc<RepoInfo>>,
    status: Option<Arc<WorktreeStatus>>,
    has_staged: bool,
    marks: Option<Arc<GitStatus>>,
    refs: Option<Arc<Refs>>,
    stashes: Arc<[Stash]>,
    worktrees: Arc<[WorktreeEntry]>,
    submodules: Arc<[Submodule]>,
    line_counts: Option<Arc<git::LineCounts>>,
    lfs: Option<git::LfsStatus>,
    last_read: SystemTime,
}

/// Whether anything is known of the repo at `root`.
pub(crate) fn knows(root: &Path, cx: &App) -> bool {
    cx.try_global::<Memory>()
        .is_some_and(|memory| memory.repos.contains_key(root))
}

/// The branch the repo at `root` is on, for a store about to be made.
pub(crate) fn expect_branch(root: PathBuf, branch: String, cx: &mut App) {
    cx.update_default_global(|memory: &mut Memory, _| memory.branches.insert(root, branch));
}

impl RepoStore {
    /// Keeps what was read for the next store of this repo.
    pub(super) fn remember(&mut self, cx: &mut App) {
        let Some(last_read) = self.last_read else {
            return;
        };
        let known = Known {
            info: self.info.take(),
            status: self.status.take(),
            has_staged: self.has_staged,
            marks: self.marks.take(),
            refs: self.refs.take(),
            stashes: self.stashes.clone(),
            worktrees: self.worktrees.clone(),
            submodules: self.submodules.clone(),
            line_counts: self.line_counts.take(),
            lfs: self.lfs,
            last_read,
        };
        let root = self.root.clone();
        cx.update_default_global(|memory: &mut Memory, _| {
            let repos = &mut memory.repos;
            if repos.len() >= MOST && !repos.contains_key(&root) {
                let oldest = repos
                    .iter()
                    .min_by_key(|(_, known)| known.last_read)
                    .map(|(root, _)| root.clone());
                if let Some(oldest) = oldest {
                    repos.remove(&oldest);
                }
            }
            repos.insert(root, known);
        });
    }

    /// Starts from what the last store of this repo knew.
    pub(super) fn recall(&mut self, cx: &mut App) {
        let root = self.root.clone();
        let (known, branch) = cx.update_default_global(|memory: &mut Memory, _| {
            (memory.repos.remove(&root), memory.branches.remove(&root))
        });
        self.branch_ahead = branch;
        let Some(known) = known else {
            return;
        };
        self.info = known.info;
        self.status = known.status;
        self.has_staged = known.has_staged;
        self.marks = known.marks;
        self.refs = known.refs;
        self.stashes = known.stashes;
        self.worktrees = known.worktrees;
        self.submodules = known.submodules;
        self.line_counts = known.line_counts;
        self.lfs = known.lfs;
        self.last_read = Some(known.last_read);
        self.recalled = true;
    }
}
