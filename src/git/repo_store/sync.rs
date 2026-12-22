//! The store's second lane: fetch, pull and push.
//!
//! They talk to a remote and can take seconds or hang on a bad network, so
//! they don't wait in the write queue, where they would hold up every stage
//! and commit behind them. One runs at a time, beside the writes. A pull is
//! the exception: it changes the index and the files, so it waits for the
//! running write, and writes wait for it.
//!
//! The running one's progress is [`RepoStore::syncing`]. Fetch and push can
//! be cancelled; a pull can't, since stopping git halfway through a merge
//! can leave the repo half merged. Each one ends with a [`SyncFinished`] and
//! a full re-read (refs and upstream counts moved). A failure the user asked
//! for becomes the store's [`RepoStore::write_error`], in plain words; a
//! background fetch's only shows in [`RepoStore::last_fetch`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use futures::StreamExt as _;
use git::{GitError, Progress, SyncProblem, SyncWrite, run_sync, sync_problem};
use gpui_kit::{AppContext as _, Context, EventEmitter, SharedString};

use super::{RepoStore, Scope, Want};

/// The fetch, pull or push running (or, for a pull, waiting for a write).
#[derive(Debug, Clone)]
pub struct SyncRun {
    pub write: SyncWrite,
    /// git's last progress line, once it has said one.
    pub progress: Option<Progress>,
    /// A pull waiting for the running write to finish.
    pub waiting: bool,
    cancel: Arc<AtomicBool>,
}

impl SyncRun {
    /// Fetch and push stop cleanly when cancelled; a pull may be merging.
    pub fn can_cancel(&self) -> bool {
        !matches!(self.write, SyncWrite::Pull { .. })
    }
}

/// When the remotes were last fetched (a pull fetches too), and why that
/// failed if it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastFetch {
    pub at: SystemTime,
    pub error: Option<SharedString>,
}

/// A fetch, pull or push finished: which, and why it failed if it did. A
/// cancelled one has no error.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncFinished {
    pub write: SyncWrite,
    pub error: Option<GitError>,
}

impl SyncFinished {
    /// What went wrong, when the app can say more than git does.
    pub fn problem(&self) -> Option<SyncProblem> {
        self.error.as_ref().and_then(sync_problem)
    }
}

impl EventEmitter<SyncFinished> for RepoStore {}

#[derive(Debug, Default)]
pub(super) struct SyncLane {
    running: Option<SyncRun>,
    last_fetch: Option<LastFetch>,
}

impl RepoStore {
    /// Starts `write` unless a fetch, pull or push is already running (or
    /// the folder has no checked-out repo); says whether it started. A pull
    /// waits for the running write first.
    pub fn sync(&mut self, write: SyncWrite, cx: &mut Context<Self>) -> bool {
        if self.sync.running.is_some() || self.workdir().is_none() {
            return false;
        }
        let pull = matches!(write, SyncWrite::Pull { .. });
        self.sync.running = Some(SyncRun {
            write,
            progress: None,
            waiting: pull && self.writing(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        if !(pull && self.writing()) {
            self.start_sync(cx);
        }
        cx.notify();
        true
    }

    /// The fetch, pull or push running, if any.
    pub fn syncing(&self) -> Option<&SyncRun> {
        self.sync.running.as_ref()
    }

    /// Stops the running fetch or push. A pull that hasn't started yet is
    /// dropped; one that has runs to its end.
    pub fn cancel_sync(&mut self, cx: &mut Context<Self>) {
        let Some(run) = &self.sync.running else {
            return;
        };
        if run.waiting {
            let write = run.write.clone();
            self.sync.running = None;
            cx.emit(SyncFinished { write, error: None });
            cx.notify();
        } else if run.can_cancel() {
            run.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// When the remotes were last fetched by this window.
    pub fn last_fetch(&self) -> Option<&LastFetch> {
        self.sync.last_fetch.as_ref()
    }

    /// A pull is running: writes wait for it.
    pub(super) fn sync_holds_writes(&self) -> bool {
        self.sync
            .running
            .as_ref()
            .is_some_and(|run| matches!(run.write, SyncWrite::Pull { .. }) && !run.waiting)
    }

    /// Starts the pull that waited for a write, if one did; says whether.
    pub(super) fn start_waiting_pull(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(run) = self.sync.running.as_mut().filter(|run| run.waiting) else {
            return false;
        };
        run.waiting = false;
        self.start_sync(cx);
        true
    }

    fn workdir(&self) -> Option<std::path::PathBuf> {
        self.info.as_ref().and_then(|info| info.workdir.clone())
    }

    /// Runs `self.sync.running` on the background executor.
    fn start_sync(&mut self, cx: &mut Context<Self>) {
        let (Some(run), Some(workdir)) = (&self.sync.running, self.workdir()) else {
            self.sync.running = None;
            return;
        };
        let write = run.write.clone();
        let cancel = run.cancel.clone();
        let can_cancel = run.can_cancel();
        let (steps, mut progress) = futures::channel::mpsc::unbounded();
        let run = cx.background_spawn({
            let (write, cancel) = (write.clone(), cancel.clone());
            async move {
                run_sync(&workdir, &write, &cancel, &mut |step| {
                    let _ = steps.unbounded_send(step);
                })
            }
        });
        cx.spawn(async move |this, cx| {
            while let Some(step) = progress.next().await {
                if this
                    .update(cx, |this, cx| this.sync_progress(step, cx))
                    .is_err()
                {
                    // The store is gone (another project was opened): a
                    // fetch or push nobody will see stops. A pull may be
                    // merging, which must not be cut short.
                    if can_cancel {
                        cancel.store(true, Ordering::Relaxed);
                    }
                    break;
                }
            }
            let result = run.await;
            this.update(cx, |this, cx| this.sync_finished(write, result, cx))
                .ok();
        })
        .detach();
    }

    fn sync_progress(&mut self, step: Progress, cx: &mut Context<Self>) {
        let Some(run) = &mut self.sync.running else {
            return;
        };
        if run.progress.as_ref() != Some(&step) {
            run.progress = Some(step);
            cx.notify();
        }
    }

    fn sync_finished(
        &mut self,
        write: SyncWrite,
        result: Result<(), GitError>,
        cx: &mut Context<Self>,
    ) {
        self.sync.running = None;
        let error = result
            .err()
            .filter(|err| !matches!(err, GitError::Cancelled { .. }));
        match &write {
            SyncWrite::Fetch { background: true } => {}
            _ => self.write_error = error.as_ref().map(|err| sync_message(err).into()),
        }
        let fetched = match &write {
            SyncWrite::Fetch { .. } => true,
            // A pull that got as far as merging did fetch.
            SyncWrite::Pull { .. } => error.as_ref().and_then(sync_problem).is_none_or(|problem| {
                !matches!(problem, SyncProblem::SignIn | SyncProblem::Unreachable)
            }),
            SyncWrite::Push { .. }
            | SyncWrite::PushTags { .. }
            | SyncWrite::DeleteRemote { .. } => false,
        };
        if fetched {
            self.sync.last_fetch = Some(LastFetch {
                at: SystemTime::now(),
                error: match &write {
                    SyncWrite::Fetch { .. } => error.as_ref().map(|err| sync_message(err).into()),
                    _ => None,
                },
            });
        }
        cx.emit(SyncFinished { write, error });
        self.request(Want::scope(Scope::ALL), cx);
        cx.notify();
        self.next_write(cx);
    }
}

/// A failed fetch, pull or push in plain words: the app's, where git's
/// would puzzle (a sign-in it wasn't allowed to ask for), else git's own.
fn sync_message(error: &GitError) -> String {
    match sync_problem(error) {
        Some(SyncProblem::SignIn) => "Git couldn't sign in to the remote. Check your credential \
                                      helper or SSH key, then try again."
            .into(),
        Some(SyncProblem::Unreachable) => format!("Couldn't reach the remote. {error}"),
        Some(SyncProblem::Stale) => "The remote branch has commits you haven't pulled, so the \
                                     force push stopped. Pull them first, then push again."
            .into(),
        Some(SyncProblem::Conflict) => "Pulling stopped on conflicts. Fix the conflicted files \
                                        and stage them, then commit (or continue the rebase)."
            .into(),
        _ => error.to_string(),
    }
}
