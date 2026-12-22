//! The stash list.

use gix::bstr::ByteSlice;

use crate::error::GitError;
use crate::repo::{CommitId, RepoInfo, Signature, open_gix, read_error};

/// One entry of the stash list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    /// Its position: `0` is `stash@{0}`, the newest.
    pub index: usize,
    /// The stash commit.
    pub commit: CommitId,
    /// The message, such as `On main: half-done login`.
    pub message: String,
    /// Who made it, and when.
    pub created: Signature,
}

/// The stash list, newest first.
pub fn read_stashes(info: &RepoInfo) -> Result<Vec<Stash>, GitError> {
    read_stashes_in(&open_gix(info)?)
}

/// [`read_stashes`] on a repo the caller already opened.
pub(crate) fn read_stashes_in(repo: &gix::Repository) -> Result<Vec<Stash>, GitError> {
    let error = read_error(repo, "stashes");
    let Some(stash) = repo
        .try_find_reference("refs/stash")
        .map_err(|err| error(err.to_string()))?
    else {
        return Ok(Vec::new());
    };
    let mut log = stash.log_iter();
    let Some(lines) = log.rev().map_err(|err| error(err.to_string()))? else {
        return Ok(Vec::new());
    };
    let mut stashes = Vec::new();
    for (index, line) in lines.enumerate() {
        let line = line.map_err(|err| error(err.to_string()))?;
        stashes.push(Stash {
            index,
            commit: CommitId(line.new_oid),
            message: line.message.to_str_lossy().into_owned(),
            created: Signature::from_owned(&line.signature),
        });
    }
    Ok(stashes)
}
