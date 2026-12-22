//! Reads kept for reuse: each file's blame at `HEAD` and recent commits'
//! detail.

use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::Shared;
use git::{CommitDetail, CommitId, HeadBlame, read_head_blame};
use gpui_kit::Task;
use gpui_kit::prelude::*;

use super::RepoStore;

/// `HEAD`'s blame of one file, read once for every tab that shows it:
/// `None` when the file isn't in `HEAD` or can't be blamed.
pub type BlameRead = Shared<Task<Option<Arc<HeadBlame>>>>;

/// How many files' blames are kept. Past this, only those for the current
/// `HEAD` stay, then none.
pub(super) const BLAME_CACHE_LIMIT: usize = 64;

/// How many commit details are kept before the cache starts over.
pub(super) const COMMIT_CACHE_LIMIT: usize = 64;

impl RepoStore {
    /// `HEAD`'s blame of `path` (repo-relative with `/`), read once per
    /// `HEAD` commit however many tabs ask. `None` without a repo or a
    /// commit: nothing to blame.
    pub fn head_blame(
        &mut self,
        path: &str,
        cx: &mut Context<Self>,
    ) -> Option<(CommitId, BlameRead)> {
        let info = self.info.clone()?;
        let head = info.head.commit()?;
        if let Some((at, read)) = self.blames.get(path)
            && *at == head
        {
            return Some((head, read.clone()));
        }
        if self.blames.len() >= BLAME_CACHE_LIMIT {
            self.blames.retain(|_, (at, _)| *at == head);
            if self.blames.len() >= BLAME_CACHE_LIMIT {
                self.blames.clear();
            }
        }
        let repo_path = path.to_owned();
        let read = cx
            .background_spawn(async move {
                // A file blame can't read (binary, gone) has no blame.
                read_head_blame(&info, &repo_path)
                    .ok()
                    .flatten()
                    .map(Arc::new)
            })
            .shared();
        self.blames.insert(path.to_owned(), (head, read.clone()));
        Some((head, read))
    }

    /// A commit's detail read earlier, if it is still kept.
    pub fn commit_detail(&self, id: CommitId) -> Option<Arc<CommitDetail>> {
        self.commits.get(&id).cloned()
    }

    /// Keeps `detail` for the next time its commit is shown.
    pub fn keep_commit_detail(&mut self, detail: Arc<CommitDetail>) {
        if self.commits.len() >= COMMIT_CACHE_LIMIT {
            self.commits.clear();
        }
        self.commits.insert(detail.summary.id, detail);
    }
}
