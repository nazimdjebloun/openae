//! The open folder's git state, and the app's only git reader.
//!
//! [`RepoStore`] runs [`read_snapshot`] on the background executor and keeps
//! the last good value of every part: repo identity, the split status, the
//! tree's marks, branches and tags, stashes, worktrees and submodules. Views
//! read it and subscribe to [`RepoChanged`]; none of them reads git itself,
//! so the tree, the title bar, the diff tab and the Source Control panel
//! always agree.
//!
//! One read runs at a time. Requests that arrive meanwhile queue a single
//! rerun covering all of them, so a burst of changes costs at most two
//! reads. File edits re-read only the edited paths' status (and only inside
//! a repo), merged into the last one ([`read_snapshot_paths`]); that
//! includes files the tree hides, which git may still track. Changes under
//! `.git` re-read the status (the index moved) or everything (refs, `HEAD`,
//! config). Outside a repo, only `.git` changes (a `git init`) start a read.
//!
//! It also shares what views would otherwise read twice: `HEAD`'s blame of
//! a file (every tab showing it waits on one read, kept per `HEAD` commit)
//! and commit details (immutable, kept until the refs move, since they carry
//! the labels).
//!
//! It is also the app's only git writer: [`RepoStore::write`] queues a
//! [`GitWrite`], runs one at a time with the `git` CLI on the background
//! executor, and re-reads the status after each. A failure is kept as
//! [`RepoStore::write_error`] for the panel to show, until the next write
//! succeeds. Fetch, pull and push run in a second lane beside the writes
//! ([`sync`]), since a network call mustn't hold up staging.
//!
//! [`read_snapshot`]: git::read_snapshot
//! [`read_snapshot_paths`]: git::read_snapshot_paths

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use files_core::debounce::GitChange;
use git::git_status::GitStatus;
use git::{
    CommitDetail, CommitId, Refs, RepoInfo, Scope, Stash, Submodule, WorktreeEntry, WorktreeStatus,
};
use gpui_kit::prelude::*;
use gpui_kit::{EventEmitter, SharedString, Task};

use crate::git::repo_store::read::Want;

mod write;
use write::Remove;
#[cfg(test)]
use write::delete;
#[cfg(not(test))]
use write::to_trash;
pub use write::{BIN, GitWrite, WriteFinished};
mod caches;
pub use caches::BlameRead;
pub(crate) mod memory;
mod sync;
pub use sync::{SyncFinished, SyncRun};

mod read;

/// Which parts of the store changed. Emitted once per read that changed
/// anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepoChanged {
    /// The repo identity, `HEAD`, status or tree marks changed (including
    /// the folder becoming, or ceasing to be, a repo).
    pub status: bool,
    /// Branches, tags, stashes, worktrees or submodules changed.
    pub refs: bool,
}

/// Changed files may have other line counts than the ones last read. For a
/// view that shows them, to draw again.
pub(crate) struct LinesMoved;

pub struct RepoStore {
    root: PathBuf,
    /// The repo, or `None` outside one.
    info: Option<Arc<RepoInfo>>,
    status: Option<Arc<WorktreeStatus>>,
    /// Some file in `status` is staged, worked out once per status rather
    /// than on every render of the commit box.
    has_staged: bool,
    marks: Option<Arc<GitStatus>>,
    refs: Option<Arc<Refs>>,
    stashes: Arc<[Stash]>,
    worktrees: Arc<[WorktreeEntry]>,
    submodules: Arc<[Submodule]>,
    /// The branch, read ahead of everything else, until the first read.
    branch_ahead: Option<String>,
    /// The parts above are what the last store of this repo knew, and not
    /// read by this one yet.
    recalled: bool,
    /// Why the last read failed, if it did. The parts above keep their last
    /// good values meanwhile.
    error: Option<SharedString>,
    /// When the last read finished, good or not.
    last_read: Option<SystemTime>,
    running: bool,
    /// The running read; dropping the store (a project switch) cancels it if
    /// it hasn't started.
    read: Option<Task<()>>,
    /// What to read once the running read finishes.
    queued: Option<Want>,
    /// Folders git ignores with nothing tracked in them, as far as the reads
    /// since the last whole one came across them. What a build writes there
    /// needs no read.
    ignored: Vec<PathBuf>,
    /// Blames by repo-relative path, each for the `HEAD` it was read at.
    blames: HashMap<String, (CommitId, BlameRead)>,
    /// Commit details read lately, by commit.
    commits: HashMap<CommitId, Arc<CommitDetail>>,
    /// Writes waiting for the running one.
    writes: VecDeque<GitWrite>,
    running_write: Option<write::RunningWrite>,
    /// Why the last write failed, until one succeeds.
    write_error: Option<SharedString>,
    /// What the last write reported worth showing.
    write_note: Option<SharedString>,
    /// The worktree's LFS files; `None` when the repo doesn't use LFS.
    lfs: Option<git::LfsStatus>,
    /// The running LFS read.
    lfs_read: Option<Task<()>>,
    /// Lines added and removed per changed file, read when they are shown.
    line_counts: Option<Arc<git::LineCounts>>,
    /// The status or a changed file moved on since they were read.
    counts_due: bool,
    /// The running line-count read.
    counts_read: Option<Task<()>>,
    remove: Remove,
    /// Fetch, pull and push, beside the writes.
    sync: sync::SyncLane,
    /// Reads started so far.
    #[cfg(test)]
    reads: usize,
    /// Of those, reads of some paths only.
    #[cfg(test)]
    path_reads: usize,
}

impl EventEmitter<RepoChanged> for RepoStore {}
impl EventEmitter<WriteFinished> for RepoStore {}
impl EventEmitter<LinesMoved> for RepoStore {}

impl RepoStore {
    /// Starts the first, full read of `root`'s repo.
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            root,
            info: None,
            status: None,
            has_staged: false,
            marks: None,
            refs: None,
            stashes: Arc::from([]),
            worktrees: Arc::from([]),
            submodules: Arc::from([]),
            branch_ahead: None,
            recalled: false,
            error: None,
            last_read: None,
            running: false,
            read: None,
            queued: None,
            ignored: Vec::new(),
            blames: HashMap::new(),
            commits: HashMap::new(),
            writes: VecDeque::new(),
            running_write: None,
            write_error: None,
            write_note: None,
            lfs: None,
            lfs_read: None,
            line_counts: None,
            counts_due: false,
            counts_read: None,
            #[cfg(not(test))]
            remove: to_trash,
            #[cfg(test)]
            remove: delete,
            sync: sync::SyncLane::default(),
            #[cfg(test)]
            reads: 0,
            #[cfg(test)]
            path_reads: 0,
        };
        this.recall(cx);
        cx.on_release(|this, cx| this.remember(cx)).detach();
        this.request(Want::scope(Scope::ALL), cx);
        this
    }

    /// The folder this store reads the repo of.
    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// The file tree's marks for the opened folder.
    pub fn marks(&self) -> Option<&Arc<GitStatus>> {
        self.marks.as_ref()
    }

    /// The branch, or the short commit id when `HEAD` is detached.
    pub fn branch(&self) -> Option<&str> {
        self.marks
            .as_ref()
            .map(|marks| marks.branch.as_str())
            .or(self.branch_ahead.as_deref())
    }

    /// Why the last read failed, if it did.
    pub fn error(&self) -> Option<SharedString> {
        self.error.clone()
    }

    /// Files or folders changed on disk (outside `.git`), whether the tree
    /// shows them or not: their status is read again. Outside a repo, and in
    /// folders git ignores, that changes nothing git knows about, so no read
    /// starts.
    pub fn files_changed(&mut self, mut paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        paths.retain(|path| !self.ignored.iter().any(|folder| path.starts_with(folder)));
        if paths.is_empty() || (self.info.is_none() && !self.running) {
            return;
        }
        self.request(
            Want {
                scope: Scope::default(),
                paths: paths.into_iter().collect(),
            },
            cx,
        );
    }

    /// Something under `.git` changed: reads what it can have moved.
    pub fn git_changed(&mut self, change: GitChange, cx: &mut Context<Self>) {
        let scope = match change {
            GitChange::Nothing => return,
            GitChange::Status => Scope::STATUS,
            GitChange::Everything => Scope::ALL,
        };
        self.request(Want::scope(scope), cx);
    }

    /// Reads everything again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.request(Want::scope(Scope::ALL), cx);
    }

    /// The repo, or `None` when the folder is in no repo.
    pub fn info(&self) -> Option<&Arc<RepoInfo>> {
        self.info.as_ref()
    }

    /// The worktree's split status.
    pub fn status(&self) -> Option<&Arc<WorktreeStatus>> {
        self.status.as_ref()
    }

    /// Some file is staged: there is something to commit.
    pub fn has_staged(&self) -> bool {
        self.has_staged
    }

    /// Branches and tags.
    pub fn refs(&self) -> Option<&Arc<Refs>> {
        self.refs.as_ref()
    }

    /// The stash list, newest first.
    pub fn stashes(&self) -> &Arc<[Stash]> {
        &self.stashes
    }

    /// When the last read finished; `None` before the first one has.
    pub fn last_read(&self) -> Option<SystemTime> {
        self.last_read
    }
}

impl RepoStore {
    /// The worktree's LFS files, when the repo uses LFS.
    pub fn lfs(&self) -> Option<git::LfsStatus> {
        self.lfs
    }

    /// Reads the LFS files again (a full read, or an LFS pull, finished).
    pub(crate) fn read_lfs(&mut self, cx: &mut Context<Self>) {
        let Some(workdir) = self.info.as_ref().and_then(|info| info.workdir.clone()) else {
            if self.lfs.take().is_some() {
                cx.emit(RepoChanged {
                    status: false,
                    refs: true,
                });
            }
            return;
        };
        let read = cx.background_spawn(async move { git::read_lfs(&workdir) });
        self.lfs_read = Some(cx.spawn(async move |this, cx| {
            let lfs = read.await;
            this.update(cx, |this, cx| {
                if this.lfs != lfs {
                    this.lfs = lfs;
                    cx.emit(RepoChanged {
                        status: false,
                        refs: true,
                    });
                    cx.notify();
                }
            })
            .ok();
        }));
    }
}

impl RepoStore {
    /// Lines added and removed per changed file; `None` until first read.
    pub fn line_counts(&self) -> Option<&Arc<git::LineCounts>> {
        self.line_counts.as_ref()
    }

    /// Counts the changed files' lines again if they may have moved since. For
    /// a view that shows them, each time it draws: git reads every changed
    /// file for this, which is wasted while nobody looks. One read runs at a
    /// time, so files written without a pause don't pile them up.
    pub(crate) fn show_line_counts(&mut self, cx: &mut Context<Self>) {
        if !self.counts_due {
            return;
        }
        let (Some(workdir), Some(status)) = (
            self.info.as_ref().and_then(|info| info.workdir.clone()),
            self.status.clone(),
        ) else {
            self.counts_due = false;
            self.counts_read = None;
            if self.line_counts.take().is_some() {
                cx.notify();
            }
            return;
        };
        if self.counts_read.is_some() {
            return;
        }
        self.counts_due = false;
        let read = cx.background_spawn(async move { git::read_line_counts(&workdir, &status) });
        self.counts_read = Some(cx.spawn(async move |this, cx| {
            let counts = read.await;
            this.update(cx, |this, cx| {
                this.counts_read = None;
                if this.counts_due {
                    cx.emit(LinesMoved);
                }
                // A failed count changes no numbers; the status itself still
                // shows.
                if let Ok(counts) = counts
                    && this.line_counts.as_deref() != Some(&counts)
                {
                    this.line_counts = Some(Arc::new(counts));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// The repo's worktrees, main first.
    pub fn worktrees(&self) -> &Arc<[WorktreeEntry]> {
        &self.worktrees
    }

    /// The worktree's submodules.
    pub fn submodules(&self) -> &Arc<[Submodule]> {
        &self.submodules
    }
}
