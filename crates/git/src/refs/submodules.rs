//! The submodules `.gitmodules` declares, and whether each is checked out.

use gix::bstr::ByteSlice;

use crate::error::GitError;
use crate::repo::{CommitId, RepoInfo, open_gix, read_error};

/// A submodule of the worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    /// Its name in `.gitmodules`.
    pub name: String,
    /// Its folder, repo-relative with `/`.
    pub path: String,
    /// Where it is cloned from, if the URL could be read.
    pub url: Option<String>,
    /// The commit the superproject's index records for it.
    pub recorded: Option<CommitId>,
    /// The commit checked out in it; `None` when not cloned.
    pub checked_out: Option<CommitId>,
    /// Cloned and checked out.
    pub initialized: bool,
}

impl Submodule {
    /// The checked-out commit differs from the recorded one.
    pub fn is_out_of_date(&self) -> bool {
        self.initialized && self.recorded != self.checked_out
    }
}

/// The submodules listed in `.gitmodules`, sorted by path.
pub fn read_submodules(info: &RepoInfo) -> Result<Vec<Submodule>, GitError> {
    read_submodules_in(&open_gix(info)?)
}

/// [`read_submodules`] on a repo the caller already opened.
pub(crate) fn read_submodules_in(repo: &gix::Repository) -> Result<Vec<Submodule>, GitError> {
    let error = read_error(repo, "submodules");
    let Some(modules) = repo.submodules().map_err(|err| error(err.to_string()))? else {
        return Ok(Vec::new());
    };
    let mut list: Vec<Submodule> = modules
        .map(|module| {
            let state = module.state().ok();
            Submodule {
                name: module.name().to_str_lossy().into_owned(),
                path: module
                    .path()
                    .map(|p| p.to_str_lossy().into_owned())
                    .unwrap_or_default(),
                url: module
                    .url()
                    .ok()
                    .map(|u| u.to_bstring().to_str_lossy().into_owned()),
                recorded: module.index_id().ok().flatten().map(CommitId),
                checked_out: module.head_id().ok().flatten().map(CommitId),
                initialized: state.is_some_and(|s| s.repository_exists && s.worktree_checkout),
            }
        })
        .collect();
    list.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(list)
}
