//! The repository's worktrees: the main one and each linked one.

use std::path::PathBuf;

use gix::bstr::ByteSlice;

use crate::checkouts::MADE;
use crate::error::GitError;
use crate::repo::{Head, RepoInfo, WorktreeId, clean, head, identity, open_gix, read_error};

/// One worktree of the repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    /// Its id.
    pub id: WorktreeId,
    /// Its folder; `None` for the main worktree of a bare repo.
    pub path: Option<PathBuf>,
    /// What its `HEAD` points at; `None` if it couldn't be read.
    pub head: Option<Head>,
    /// The main worktree (listed first).
    pub is_main: bool,
    /// The worktree the list was read from.
    pub is_current: bool,
    /// Locked against pruning, with the reason given (empty if none was).
    pub locked: Option<String>,
    /// Its folder is gone, so `git worktree prune` would remove it.
    pub prunable: bool,
    /// openAE made it ([`crate::mark_made`]).
    pub made: bool,
}

/// The main worktree, then the linked ones in git-dir order.
pub fn read_worktrees(info: &RepoInfo) -> Result<Vec<WorktreeEntry>, GitError> {
    read_worktrees_in(&open_gix(info)?, info)
}

/// [`read_worktrees`] on a repo the caller already opened.
pub(crate) fn read_worktrees_in(
    repo: &gix::Repository,
    info: &RepoInfo,
) -> Result<Vec<WorktreeEntry>, GitError> {
    let error = read_error(repo, "worktrees");
    let main = repo.main_repo().map_err(|err| error(err.to_string()))?;
    let main_id = WorktreeId(identity(main.git_dir()));
    let mut worktrees = vec![WorktreeEntry {
        is_current: main_id == info.worktree,
        id: main_id,
        path: main.workdir().map(clean),
        head: head(&main).ok(),
        is_main: true,
        locked: None,
        prunable: false,
        made: false,
    }];
    for proxy in repo.worktrees().map_err(|err| error(err.to_string()))? {
        let id = WorktreeId(identity(proxy.git_dir()));
        let path = proxy.base().ok().map(|p| clean(&p));
        let locked = proxy.is_locked().then(|| {
            proxy
                .lock_reason()
                .map(|r| r.to_str_lossy().trim().to_owned())
                .unwrap_or_default()
        });
        let prunable = proxy.is_prunable();
        let made = proxy.git_dir().join(MADE).is_file();
        let head = proxy
            .into_repo_with_possibly_inaccessible_worktree()
            .ok()
            .and_then(|linked| head(&linked).ok());
        worktrees.push(WorktreeEntry {
            is_current: id == info.worktree,
            id,
            path,
            head,
            is_main: false,
            locked,
            prunable,
            made,
        });
    }
    Ok(worktrees)
}
