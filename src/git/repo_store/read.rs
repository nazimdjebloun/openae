//! The read queue: what is wanted, one read at a time with the requests
//! that arrive meanwhile merged, and applying what comes back.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use git::{GitError, Scope, Snapshot, read_snapshot, read_snapshot_paths};
use gpui_kit::Result;
use gpui_kit::prelude::*;

use super::{LinesMoved, RepoChanged, RepoStore};
use crate::perf;

/// What a read covers: whole parts of the snapshot, and the status of some
/// paths on top of the last one. A whole status read covers every path.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Want {
    pub(super) scope: Scope,
    pub(super) paths: BTreeSet<PathBuf>,
}

impl Want {
    pub(super) fn scope(scope: Scope) -> Self {
        Self {
            scope,
            paths: BTreeSet::new(),
        }
    }

    /// Covers `other` too.
    fn add(&mut self, other: Want) {
        self.scope = self.scope.union(other.scope);
        if self.scope.status {
            self.paths.clear();
        } else {
            self.paths.extend(other.paths);
        }
    }
}

/// Replaces `slot` when `value` differs; says whether it did.
fn set<T: PartialEq>(slot: &mut Option<Arc<T>>, value: Option<T>) -> bool {
    if slot.as_deref() == value.as_ref() {
        return false;
    }
    *slot = value.map(Arc::new);
    true
}

fn set_list<T: PartialEq>(slot: &mut Arc<[T]>, value: Vec<T>) -> bool {
    if slot[..] == value[..] {
        return false;
    }
    *slot = Arc::from(value);
    true
}

impl RepoStore {
    /// Reads what `want` covers now, or after the running read along with
    /// every other request that arrives meanwhile.
    pub(super) fn request(&mut self, want: Want, cx: &mut Context<Self>) {
        if self.running {
            match &mut self.queued {
                Some(queued) => queued.add(want),
                None => self.queued = Some(want),
            }
            return;
        }
        // Paths are read on top of the last status; with none yet (outside a
        // repo, or before the first read), the whole status is read.
        let mut scope = want.scope;
        let prev = match (&self.status, scope.status || scope.refs) {
            (Some(status), false) => Some(status.clone()),
            (None, false) => {
                scope = Scope::STATUS;
                None
            }
            (_, true) => None,
        };
        let paths: Vec<PathBuf> = want.paths.into_iter().collect();
        self.running = true;
        #[cfg(test)]
        {
            self.reads += 1;
            self.path_reads += usize::from(prev.is_some());
        }
        let root = self.root.clone();
        let edited = prev.is_some().then(|| paths.clone());
        let read = cx.background_spawn(async move {
            let started = std::time::Instant::now();
            let snapshot = match &prev {
                Some(prev) => read_snapshot_paths(&root, prev, &paths),
                None => read_snapshot(&root, scope),
            };
            perf::background(
                || {
                    let files = match &snapshot {
                        Ok(Some(snapshot)) => snapshot.status.as_ref().map_or(0, |s| s.files.len()),
                        _ => 0,
                    };
                    let what = match (&prev, scope.refs) {
                        (Some(_), _) => format!("git status of {} paths", paths.len()),
                        (None, true) => "git snapshot".to_owned(),
                        (None, false) => "git status".to_owned(),
                    };
                    format!("{what} ({files} changed)")
                },
                started,
            );
            snapshot
        });
        self.read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                this.running = false;
                perf::span(
                    || "git snapshot applied".into(),
                    || this.finish(result, edited.as_deref(), cx),
                );
                if let Some(queued) = this.queued.take() {
                    this.request(queued, cx);
                }
            })
            .ok();
        }));
    }

    /// Takes in what a read found. `edited` has the paths it was about,
    /// `None` when it covered them all.
    fn finish(
        &mut self,
        result: Result<Option<Snapshot>, GitError>,
        edited: Option<&[PathBuf]>,
        cx: &mut Context<Self>,
    ) {
        self.last_read = Some(SystemTime::now());
        // A full read checks the LFS files too, after it.
        let full = matches!(&result, Ok(Some(snapshot)) if snapshot.refs.is_some());
        let changed = match result {
            Ok(snapshot) => {
                let had_error = self.error.take().is_some();
                let mut changed = self.apply(snapshot);
                changed.status |= had_error;
                changed
            }
            // Keep showing the last good state; the note says it's stale.
            Err(err) => {
                self.error = Some(err.to_string().into());
                RepoChanged {
                    status: true,
                    refs: false,
                }
            }
        };
        if changed.status || changed.refs {
            cx.emit(changed);
            cx.notify();
        }
        // Another edit to a changed file leaves the status as it was, but not
        // the file's lines.
        let lines_moved = edited.is_none_or(|paths| {
            self.marks.as_ref().is_some_and(|marks| {
                let changed =
                    |path| marks.files.contains_key(path) || marks.folders.contains_key(path);
                paths.iter().any(changed)
            })
        });
        if changed.status || lines_moved {
            self.counts_due = true;
            cx.emit(LinesMoved);
        }
        if full {
            self.read_lfs(cx);
        }
    }

    /// Stores what `snapshot` read and says what changed.
    fn apply(&mut self, snapshot: Option<Snapshot>) -> RepoChanged {
        let Some(snapshot) = snapshot else {
            let was_repo = self.info.is_some();
            self.info = None;
            self.status = None;
            self.has_staged = false;
            self.marks = None;
            self.refs = None;
            self.blames.clear();
            self.commits.clear();
            self.stashes = Arc::from([]);
            self.worktrees = Arc::from([]);
            self.submodules = Arc::from([]);
            return RepoChanged {
                status: was_repo,
                refs: was_repo,
            };
        };
        let mut changed = RepoChanged {
            status: false,
            refs: false,
        };
        changed.status |= set(&mut self.info, Some(snapshot.info));
        if let Some(status) = snapshot.status
            && set(&mut self.status, Some(status))
        {
            changed.status = true;
            self.has_staged = self
                .status
                .as_ref()
                .is_some_and(|status| status.staged().next().is_some());
        }
        if let Some(marks) = snapshot.marks {
            changed.status |= set(&mut self.marks, Some(marks));
        }
        if let Some(refs) = snapshot.refs
            && set(&mut self.refs, Some(refs))
        {
            changed.refs = true;
            // Details carry the labels the refs gave them.
            self.commits.clear();
        }
        if let Some(stashes) = snapshot.stashes {
            changed.refs |= set_list(&mut self.stashes, stashes);
        }
        if let Some(worktrees) = snapshot.worktrees {
            changed.refs |= set_list(&mut self.worktrees, worktrees);
        }
        if let Some(submodules) = snapshot.submodules {
            changed.refs |= set_list(&mut self.submodules, submodules);
        }
        changed
    }

    #[cfg(test)]
    pub fn reads(&self) -> usize {
        self.reads
    }

    /// Reads of some paths only, started so far.
    #[cfg(test)]
    pub fn path_reads(&self) -> usize {
        self.path_reads
    }
}
