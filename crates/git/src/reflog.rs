//! `HEAD`'s reflog: everywhere `HEAD` has been, newest first.
//!
//! It is how lost work comes back: a commit a reset, rebase or amend left
//! behind is still in the reflog (until git expires it), so the app can
//! show it and put a branch on it.

use gix::bstr::ByteSlice;

use crate::error::GitError;
use crate::repo::{CommitId, RepoInfo, Signature, open_gix, read_error};

/// One move of `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflogEntry {
    /// Its place: `0` is `HEAD@{0}`, the newest.
    pub index: usize,
    /// Where `HEAD` went.
    pub commit: CommitId,
    /// Where it was before; `None` for the first entry of a new repo.
    pub previous: Option<CommitId>,
    /// What moved it, in git's words: `commit: Fix the parser`,
    /// `checkout: moving from main to topic`, `reset: moving to HEAD~1`.
    pub message: String,
    /// Who moved it, and when.
    pub moved: Signature,
}

/// Up to `limit` entries of `HEAD`'s reflog, newest first. Empty when the
/// repo keeps no reflog.
pub fn read_reflog(info: &RepoInfo, limit: usize) -> Result<Vec<ReflogEntry>, GitError> {
    let repo = open_gix(info)?;
    let error = read_error(&repo, "the reflog");
    let Some(head) = repo
        .try_find_reference("HEAD")
        .map_err(|err| error(err.to_string()))?
    else {
        return Ok(Vec::new());
    };
    let mut log = head.log_iter();
    let Some(lines) = log.rev().map_err(|err| error(err.to_string()))? else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    for (index, line) in lines.take(limit).enumerate() {
        let line = line.map_err(|err| error(err.to_string()))?;
        entries.push(ReflogEntry {
            index,
            commit: CommitId(line.new_oid),
            previous: (!line.previous_oid.is_null()).then_some(CommitId(line.previous_oid)),
            message: line.message.to_str_lossy().into_owned(),
            moved: Signature::from_owned(&line.signature),
        });
    }
    Ok(entries)
}
