//! Git writes: what each is, how it runs through the `git` CLI, and the
//! queue that runs them one at a time.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use git::Scope;
use gpui_kit::prelude::*;
use gpui_kit::{Result, SharedString, Task};

use super::{RepoStore, Want};

/// A change to the repo, made with the `git` CLI. Paths are repo-relative
/// with `/`, as the status gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitWrite {
    Stage(Vec<String>),
    StageAll,
    /// A staged rename takes both of its paths.
    Unstage(Vec<String>),
    UnstageAll,
    /// Puts the files back to what is staged (or committed).
    Discard(Vec<String>),
    /// Untracked files, which git can't bring back: they go to the Recycle
    /// Bin (the Trash elsewhere). Paths on disk.
    Trash(Vec<PathBuf>),
    /// Stages, unstages or discards some changed lines of one file.
    Lines {
        path: String,
        lines: Vec<git::LineRef>,
        action: git::LinesAction,
    },
    /// Commits what is staged.
    Commit {
        message: String,
        options: git::CommitOptions,
    },
    /// Creates, switches, renames or deletes a branch, or sets its
    /// upstream.
    Branch(git::BranchWrite),
    /// Stashes the changes, or applies, pops or drops a stash.
    Stash(git::StashWrite),
    /// Creates or deletes a local tag.
    Tag(git::TagWrite),
    /// Adds, changes or removes a remote.
    Remote(git::RemoteWrite),
    /// Continues, skips or aborts the merge, rebase or similar in progress.
    Operation(git::Operation, git::OperationStep),
    /// Adds, removes, locks or prunes a worktree.
    Worktree(git::WorktreeWrite),
    /// Cherry-picks or reverts one commit.
    Pick(git::PickWrite),
    /// Starts a bisect, or marks a commit good, bad or skipped.
    Bisect(git::BisectWrite),
    /// Rebases the commits after `base` as the steps say.
    Rebase {
        base: String,
        steps: Vec<git::RebaseStep>,
    },
    /// Updates a submodule, or pulls LFS files.
    Module(git::ModuleWrite),
    /// Fetches a pull request's head and checks it out, here or in a new
    /// worktree.
    CheckoutPull(git::PullCheckout),
    /// Writes a conflicted file's markers back, with the base or without.
    RestoreConflict {
        path: String,
        with_base: bool,
    },
    /// Settles a delete conflict: keeps the file, or deletes it.
    ResolveByFile {
        path: String,
        keep: bool,
    },
    /// Saves a file's text (the merge editor's result), then stages it when
    /// `stage` (marking its conflict resolved). Refused when the file no
    /// longer holds `expected`, the text the result was made from. The path
    /// is on disk; the repo-relative one is for staging.
    SaveResolved {
        path: PathBuf,
        repo_path: String,
        expected: String,
        text: String,
        stage: bool,
    },
}

/// A write finished: which one, why it failed if it did, and what git
/// reported worth showing (a bisect's next step).
#[derive(Debug, Clone, PartialEq)]
pub struct WriteFinished {
    pub write: GitWrite,
    pub error: Option<SharedString>,
    pub note: Option<SharedString>,
}

/// Where untracked files go when discarded, as the platform calls it.
pub const BIN: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

/// How untracked files are thrown away: into the [`BIN`] in the app, a plain
/// delete in tests (which mustn't fill the real one).
pub(super) type Remove = fn(&[PathBuf]) -> Result<(), String>;

#[cfg_attr(test, allow(dead_code))]
pub(super) fn to_trash(paths: &[PathBuf]) -> Result<(), String> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut bin = trash::TrashContext::new();
    // The usual way asks the Finder, for which the user has to allow openAE to
    // control it.
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos as _};
        bin.set_delete_method(DeleteMethod::NsFileManager);
    }
    bin.delete_all(paths)
        .map_err(|err| format!("Couldn't move to the {BIN}: {err}"))
}

#[cfg(test)]
pub(super) fn delete(paths: &[PathBuf]) -> Result<(), String> {
    paths
        .iter()
        .try_for_each(std::fs::remove_file)
        .map_err(|err| err.to_string())
}

impl GitWrite {
    /// What a write can have changed: a commit moves `HEAD` and the
    /// branch, the rest only the index and files.
    fn scope(&self) -> Scope {
        match self {
            GitWrite::Commit { .. }
            | GitWrite::Branch(_)
            | GitWrite::Stash(_)
            | GitWrite::Tag(_)
            | GitWrite::Remote(_)
            | GitWrite::Operation(..)
            | GitWrite::Worktree(_)
            | GitWrite::Pick(_)
            | GitWrite::Bisect(_)
            | GitWrite::Rebase { .. }
            | GitWrite::Module(_)
            | GitWrite::CheckoutPull(_) => Scope::ALL,
            _ => Scope::STATUS,
        }
    }

    /// Runs the write; `Ok` carries what git reported worth showing.
    fn run(self, workdir: &Path, remove: Remove) -> Result<Option<String>, String> {
        let git = match self {
            GitWrite::Stage(paths) => git::stage(workdir, &paths),
            GitWrite::StageAll => git::stage_all(workdir),
            GitWrite::Unstage(paths) => git::unstage(workdir, &paths),
            GitWrite::UnstageAll => git::unstage_all(workdir),
            GitWrite::Discard(paths) => git::discard(workdir, &paths),
            GitWrite::Trash(paths) => return remove(&paths).map(|()| None),
            GitWrite::Lines {
                path,
                lines,
                action,
            } => git::apply_lines(workdir, &path, &lines, action),
            GitWrite::Commit { message, options } => git::commit(workdir, &message, options),
            GitWrite::Branch(write) => git::write_branch(workdir, &write),
            GitWrite::Stash(write) => git::write_stash(workdir, &write),
            GitWrite::Tag(write) => git::write_tag(workdir, &write),
            GitWrite::Remote(write) => git::write_remote(workdir, &write),
            GitWrite::Operation(operation, step) => git::step_operation(workdir, operation, step),
            GitWrite::Worktree(write) => git::write_worktree(workdir, &write),
            GitWrite::Pick(write) => git::write_pick(workdir, &write),
            GitWrite::Bisect(write) => {
                return git::write_bisect(workdir, &write).map_err(|err| err.to_string());
            }
            GitWrite::Rebase { base, steps } => git::run_rebase(workdir, &base, &steps),
            GitWrite::Module(write) => git::write_module(workdir, &write),
            GitWrite::CheckoutPull(checkout) => {
                return git::checkout_pull(workdir, &checkout)
                    .map(Some)
                    .map_err(|err| err.to_string());
            }
            GitWrite::RestoreConflict { path, with_base } => {
                git::restore_conflict(workdir, &path, with_base)
            }
            GitWrite::ResolveByFile { path, keep } => git::resolve_by_file(workdir, &path, keep),
            GitWrite::SaveResolved {
                path,
                repo_path,
                expected,
                text,
                stage,
            } => {
                save_over(&path, &expected, &text)?;
                if !stage {
                    return Ok(None);
                }
                git::stage(workdir, &[repo_path])
            }
        };
        git.map(|()| None).map_err(|err| err.to_string())
    }
}

/// Replaces the text of `path`, unless it changed since `expected` was read.
fn save_over(path: &Path, expected: &str, text: &str) -> Result<(), String> {
    let failed = |err: std::io::Error| format!("Couldn't save {}: {err}", path.display());
    let now = std::fs::read(path).map_err(failed)?;
    if now != expected.as_bytes() {
        return Err(
            "The file changed on disk since its conflicts were read, so nothing was saved. Read \
             the file again to work from what it holds now."
                .to_owned(),
        );
    }
    std::fs::write(path, text).map_err(failed)
}

/// A write still going after this long is worth a word, and a way to stop
/// it: a hook or a signing prompt may be waiting for something.
const SLOW: std::time::Duration = std::time::Duration::from_secs(10);

/// The write running now.
pub(super) struct RunningWrite {
    stop: Arc<AtomicBool>,
    slow: bool,
    _slow_timer: Task<()>,
}

impl RepoStore {
    /// The running write has been going for a while.
    pub fn write_is_slow(&self) -> bool {
        self.running_write
            .as_ref()
            .is_some_and(|running| running.slow && !running.stop.load(Ordering::Relaxed))
    }

    /// Ends the running write's `git`.
    pub fn stop_write(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = &self.running_write {
            running.stop.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    /// Queues `write`; writes run one at a time, in order.
    pub fn write(&mut self, write: GitWrite, cx: &mut Context<Self>) {
        self.writes.push_back(write);
        self.next_write(cx);
    }

    /// A write is running.
    pub(super) fn writing(&self) -> bool {
        self.running_write.is_some()
    }

    /// Why the last write failed, until one succeeds.
    pub fn write_error(&self) -> Option<SharedString> {
        self.write_error.clone()
    }

    /// What the last write reported worth showing, such as a bisect's next
    /// step, until another write finishes.
    pub fn write_note(&self) -> Option<SharedString> {
        self.write_note.clone()
    }

    /// Forgets the last write's note (it was closed).
    pub fn dismiss_write_note(&mut self, cx: &mut Context<Self>) {
        if self.write_note.take().is_some() {
            cx.notify();
        }
    }

    /// Forgets the last write's failure (the panel's note was closed).
    pub fn dismiss_write_error(&mut self, cx: &mut Context<Self>) {
        if self.write_error.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn next_write(&mut self, cx: &mut Context<Self>) {
        // A pull changes the index and files too: it goes before the
        // writes queued behind it, and they wait for it.
        if self.writing() || self.sync_holds_writes() || self.start_waiting_pull(cx) {
            return;
        }
        let Some(write) = self.writes.pop_front() else {
            return;
        };
        let Some(workdir) = self.info.as_ref().and_then(|info| info.workdir.clone()) else {
            // Whoever asked for these waits to hear how they went.
            let error: SharedString = "There is no repository here to change any more.".into();
            let dropped = std::iter::once(write).chain(std::mem::take(&mut self.writes));
            for write in dropped.collect::<Vec<_>>() {
                cx.emit(WriteFinished {
                    write,
                    error: Some(error.clone()),
                    note: None,
                });
            }
            self.write_error = Some(error);
            cx.notify();
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let slow_timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            this.update(cx, |this, cx| {
                if let Some(running) = &mut this.running_write {
                    running.slow = true;
                    cx.notify();
                }
            })
            .ok();
        });
        self.running_write = Some(RunningWrite {
            stop: stop.clone(),
            slow: false,
            _slow_timer: slow_timer,
        });
        let remove = self.remove;
        let scope = write.scope();
        let finished = write.clone();
        let run = cx.background_spawn(async move {
            git::cli::stoppable(stop, || write.run(&workdir, remove))
        });
        cx.spawn(async move |this, cx| {
            let result = run.await;
            this.update(cx, |this, cx| {
                this.running_write = None;
                let (note, error) = match result {
                    Ok(note) => (note.map(SharedString::from), None),
                    Err(error) => (None, Some(SharedString::from(error))),
                };
                this.write_error = error;
                this.write_note = note.clone();
                let lfs = matches!(finished, GitWrite::Module(_));
                cx.emit(WriteFinished {
                    write: finished,
                    error: this.write_error.clone(),
                    note,
                });
                if lfs {
                    this.read_lfs(cx);
                }
                // The index and files moved; the watcher would notice too,
                // but later.
                this.request(Want::scope(scope), cx);
                cx.notify();
                this.next_write(cx);
            })
            .ok();
        })
        .detach();
    }
}
