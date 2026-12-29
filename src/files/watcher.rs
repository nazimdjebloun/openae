//! One recursive watcher for the open folder. Its events are debounced
//! ([`Debouncer`]) into batches; each batch is split into paths under `.git`
//! (for git status) and the rest (for the tree and open documents).
//!
//! A linked worktree, a submodule, or a folder opened inside a repo keeps its
//! git data elsewhere; [`Watcher::watch_git_dirs`] watches it there.
//!
//! When events may have been lost (notify reported an error or asked for a
//! rescan, or a burst may have overflowed the OS's buffer) it says so with
//! [`WatcherEvent::Rescan`] once the folder is quiet, and the app reads
//! everything it shows again.

use std::path::{Path, PathBuf};
use std::time::Instant;

use files_core::debounce::{self, Debouncer, GitChange};
use gpui_kit::prelude::*;
use gpui_kit::{EventEmitter, SharedString, Task};
use host::log::LogErr as _;
use notify::{RecursiveMode, Watcher as _};

/// A debounced batch of changes on disk.
pub enum WatcherEvent {
    /// Paths outside `.git` that changed, each once. Not yet filtered by
    /// the tree's ignore rules.
    Files(Vec<PathBuf>),
    /// Something under a `.git` changed: per repo (the folder holding that
    /// `.git`), the status only or everything.
    Git(Vec<(PathBuf, GitChange)>),
    /// Changes may have been missed: read everything shown again.
    Rescan,
}

/// What notify's thread hands the debouncer.
enum Raw {
    Paths(Vec<PathBuf>),
    /// Notify lost track of what changed.
    Lost,
}

/// What the debouncer hands the UI.
enum Flushed {
    Batch(Vec<PathBuf>),
    Rescan,
}

/// Git data kept outside the open folder, and the repo it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDir {
    /// The git dir, or the shared one of a linked worktree.
    pub dir: PathBuf,
    /// The repo's folder, as [`WatcherEvent::Git`] names it.
    pub repo: PathBuf,
}

pub struct Watcher {
    root: PathBuf,
    git_dirs: Vec<GitDir>,
    /// Why the watcher isn't running, when it isn't.
    error: Option<SharedString>,
    watcher: Option<notify::RecommendedWatcher>,
    _tasks: (Task<()>, Task<()>),
}

impl EventEmitter<WatcherEvent> for Watcher {}

/// The folder `root` really is, when it was opened through a link or, on a
/// Mac, in another case. Macs report changes under that one.
fn real_folder(root: &Path) -> Option<PathBuf> {
    // Windows reports them as the folder was given.
    if cfg!(windows) {
        return None;
    }
    root.canonicalize().ok().filter(|real| real != root)
}

/// `paths` in `real` as paths in `root`, the same folder as it was opened.
fn as_opened(paths: Vec<PathBuf>, real: &Path, root: &Path) -> Vec<PathBuf> {
    paths
        .into_iter()
        .map(|path| match path.strip_prefix(real) {
            Ok(inside) if inside.as_os_str().is_empty() => root.to_path_buf(),
            Ok(inside) => root.join(inside),
            Err(_) => path,
        })
        .collect()
}

impl Watcher {
    /// Watches `root` and everything under it.
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = smol::channel::unbounded::<Raw>();
        // GPUI's test scheduler rejects wake-ups from notify's own thread, so
        // headless UI tests run without a watcher and feed batches by hand.
        let started = if cfg!(test) {
            Ok(None)
        } else {
            let watched = root.clone();
            let real = real_folder(&root);
            let shown = root.clone();
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                // An error or a rescan flag means events were lost; neither
                // carries the paths, so everything is read again.
                let raw = match res {
                    Ok(event) if !event.need_rescan() => Raw::Paths(match &real {
                        Some(real) => as_opened(event.paths, real, &shown),
                        None => event.paths,
                    }),
                    Ok(_) | Err(_) => Raw::Lost,
                };
                // Fails only once the app has dropped the watcher.
                let _ = tx.send_blocking(raw);
            })
            .and_then(|mut watcher| {
                watcher.watch(&watched, RecursiveMode::Recursive)?;
                Ok(Some(watcher))
            })
        };
        let (watcher, error) = match started {
            Ok(watcher) => (watcher, None),
            Err(err) => (
                None,
                Some(format!("Not watching for changes: {err}").into()),
            ),
        };

        // Debounce off the UI thread: a build can send thousands of events
        // a second, and only whole batches should wake the UI.
        let (batch_tx, batch_rx) = smol::channel::unbounded::<Flushed>();
        let executor = cx.background_executor().clone();
        let debounce = cx.background_spawn(async move {
            let mut debouncer = Debouncer::default();
            loop {
                // Wait for the next event, or for the pending batch to be due.
                let next = match debouncer.deadline() {
                    None => rx.recv().await.ok(),
                    Some(deadline) => {
                        let timer =
                            executor.timer(deadline.saturating_duration_since(Instant::now()));
                        smol::future::or(async { rx.recv().await.ok() }, async {
                            timer.await;
                            Some(Raw::Paths(Vec::new()))
                        })
                        .await
                    }
                };
                let Some(raw) = next else {
                    break;
                };
                let now = Instant::now();
                match raw {
                    Raw::Paths(paths) if paths.is_empty() => {}
                    Raw::Paths(paths) => debouncer.push(now, paths),
                    Raw::Lost => debouncer.push_rescan(now),
                }
                if let Some(batch) = debouncer.poll(now)
                    && batch_tx.send(Flushed::Batch(batch)).await.is_err()
                {
                    break;
                }
                if debouncer.poll_rescan(now) && batch_tx.send(Flushed::Rescan).await.is_err() {
                    break;
                }
            }
        });
        let deliver = cx.spawn(async move |this, cx| {
            while let Ok(flushed) = batch_rx.recv().await {
                let delivered = this.update(cx, |this, cx| match flushed {
                    Flushed::Batch(batch) => this.flush(batch, cx),
                    Flushed::Rescan => cx.emit(WatcherEvent::Rescan),
                });
                if delivered.is_err() {
                    break;
                }
            }
        });

        Self {
            root,
            git_dirs: Vec::new(),
            error,
            watcher,
            _tasks: (debounce, deliver),
        }
    }

    /// Why changes on disk aren't being picked up, if they aren't.
    pub fn error(&self) -> Option<SharedString> {
        self.error.clone()
    }

    /// Watches the git data kept in `dirs`, and no longer what was watched
    /// before and isn't among them. The files right in each dir say where
    /// `HEAD`, the index and an operation stand; the rest is in `refs`.
    pub fn watch_git_dirs(&mut self, dirs: Vec<GitDir>) {
        if self.git_dirs == dirs {
            return;
        }
        let before = std::mem::replace(&mut self.git_dirs, dirs);
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        let watched = |list: &[GitDir], dir: &GitDir| list.iter().any(|one| one.dir == dir.dir);
        for gone in before.iter().filter(|dir| !watched(&self.git_dirs, dir)) {
            // Fails when the folder itself is gone, and its watch with it.
            let _ = watcher.unwatch(&gone.dir);
            let _ = watcher.unwatch(&gone.dir.join("refs"));
        }
        for new in self.git_dirs.iter().filter(|dir| !watched(&before, dir)) {
            watcher
                .watch(&new.dir, RecursiveMode::NonRecursive)
                .log_err("files", "watch the repo's git folder");
            let refs = new.dir.join("refs");
            if refs.is_dir() {
                watcher
                    .watch(&refs, RecursiveMode::Recursive)
                    .log_err("files", "watch the repo's refs");
            }
        }
    }

    /// Takes the changes under [`Self::git_dirs`] out of `batch`.
    fn take_git_dir_changes(&self, batch: &mut Vec<PathBuf>) -> Vec<(PathBuf, GitChange)> {
        let mut changes: Vec<(PathBuf, GitChange)> = Vec::new();
        if self.git_dirs.is_empty() {
            return changes;
        }
        batch.retain(|path| {
            let mut outside = false;
            for GitDir { dir, repo } in &self.git_dirs {
                let Ok(inside) = path.strip_prefix(dir) else {
                    continue;
                };
                outside = true;
                let change = debounce::classify_in_git_dir(inside);
                match changes.iter_mut().find(|(known, _)| known == repo) {
                    Some((_, known)) => *known = known.or(change),
                    None if change != GitChange::Nothing => changes.push((repo.clone(), change)),
                    None => {}
                }
            }
            !outside
        });
        changes
    }

    /// Sends a batch on: `.git` paths one way, the rest the other.
    pub fn flush(&mut self, mut batch: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut changes = self.take_git_dir_changes(&mut batch);
        let (git, files) = debounce::split_git(&self.root, batch);
        changes.extend(debounce::classify_git_by_repo(&self.root, &git));
        if !changes.is_empty() {
            cx.emit(WatcherEvent::Git(changes));
        }
        if !files.is_empty() {
            cx.emit(WatcherEvent::Files(files));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_under_the_real_folder_are_reported_as_opened() {
        let real = Path::new("/links/real");
        let root = Path::new("/opened/project");
        let paths = vec![
            real.join("src/main.rs"),
            real.to_path_buf(),
            PathBuf::from("/opened/project/other.txt"),
            PathBuf::from("/elsewhere/file"),
        ];
        assert_eq!(
            as_opened(paths, real, root),
            [
                root.join("src/main.rs"),
                root.to_path_buf(),
                root.join("other.txt"),
                PathBuf::from("/elsewhere/file"),
            ]
        );
    }

    #[test]
    fn a_similar_prefix_is_not_rewritten() {
        // `/links/real-2` is a sibling folder, not under `/links/real`.
        let real = Path::new("/links/real");
        let root = Path::new("/opened/project");
        let other = PathBuf::from("/links/real-2/file");
        assert_eq!(as_opened(vec![other.clone()], real, root), [other]);
        assert!(as_opened(Vec::new(), real, root).is_empty());
    }
}
