//! Batches file-watcher events: a trailing debounce with a ceiling.
//!
//! Each event restarts a short quiet timer; when it runs out the batch is
//! flushed. Events that keep arriving (a build writing thousands of files)
//! can't hold a batch back forever: it is flushed anyway once the first of
//! its events is `max` old. The caller owns the clock: it pushes events with
//! the time they arrived, sleeps until [`Debouncer::deadline`], then calls
//! [`Debouncer::poll`].
//!
//! It also decides when the watcher must look at everything again. The OS
//! buffers events for the watcher, and a burst can overflow that buffer:
//! on Windows notify gets no word of the lost events at all. So a batch big
//! enough to have overflowed it, or a watcher error, schedules one rescan
//! for once the folder has been quiet for [`SETTLE`].

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// How long the watcher waits after the last event before flushing.
pub const QUIET: Duration = Duration::from_millis(100);
/// The longest a batch waits after its first event.
pub const MAX_WAIT: Duration = Duration::from_millis(500);
/// A batch with this many paths may have overflowed the OS's event buffer
/// (16 KiB on Windows: a couple of hundred paths), so a rescan follows it.
pub const BURST: usize = 200;
/// How long a rescan waits after the last event.
pub const SETTLE: Duration = Duration::from_millis(750);

/// See the module docs.
#[derive(Debug)]
pub struct Debouncer {
    quiet: Duration,
    max_wait: Duration,
    /// When the pending batch's first and latest events arrived.
    first: Option<Instant>,
    last: Option<Instant>,
    /// Pending paths, once each, in arrival order.
    paths: Vec<PathBuf>,
    seen: HashSet<PathBuf>,
    /// When the pending rescan is due, if one is.
    rescan_at: Option<Instant>,
}

impl Default for Debouncer {
    fn default() -> Self {
        Self::new(QUIET, MAX_WAIT)
    }
}

impl Debouncer {
    /// A debouncer that flushes after `quiet` without events, or `max_wait`
    /// after a batch's first event, whichever comes first.
    pub fn new(quiet: Duration, max_wait: Duration) -> Self {
        Self {
            quiet,
            max_wait,
            first: None,
            last: None,
            paths: Vec::new(),
            seen: HashSet::new(),
            rescan_at: None,
        }
    }

    /// Adds the paths of one event that arrived at `now`. A rename's two
    /// paths are both kept: one is a delete, the other a create.
    pub fn push(&mut self, now: Instant, paths: impl IntoIterator<Item = PathBuf>) {
        self.first.get_or_insert(now);
        self.last = Some(now);
        // A rescan waits for the burst to end.
        if self.rescan_at.is_some() {
            self.schedule_rescan(now);
        }
        for path in paths {
            if self.seen.insert(path.clone()) {
                self.paths.push(path);
            }
        }
    }

    /// The watcher lost track of what changed (an error, or the OS said
    /// to rescan): a rescan follows once the folder is quiet.
    pub fn push_rescan(&mut self, now: Instant) {
        self.schedule_rescan(now);
    }

    fn schedule_rescan(&mut self, now: Instant) {
        let due = now + SETTLE;
        self.rescan_at = Some(self.rescan_at.map_or(due, |at| at.max(due)));
    }

    /// When the pending batch or rescan is due, or `None` with nothing
    /// pending.
    pub fn deadline(&self) -> Option<Instant> {
        let batch = self.first.map(|first| {
            let last = self.last.unwrap_or(first);
            (last + self.quiet).min(first + self.max_wait)
        });
        match (batch, self.rescan_at) {
            (Some(batch), Some(rescan)) => Some(batch.min(rescan)),
            (batch, rescan) => batch.or(rescan),
        }
    }

    /// The pending batch, if it is due at `now`. A batch of [`BURST`] paths
    /// or more schedules a rescan.
    pub fn poll(&mut self, now: Instant) -> Option<Vec<PathBuf>> {
        let first = self.first?;
        let last = self.last.unwrap_or(first);
        if (last + self.quiet).min(first + self.max_wait) > now {
            return None;
        }
        self.first = None;
        self.last = None;
        self.seen.clear();
        let batch = std::mem::take(&mut self.paths);
        if batch.len() >= BURST {
            self.schedule_rescan(now);
        }
        Some(batch)
    }

    /// Whether a rescan is due at `now`; it then counts as done. It never
    /// comes before a batch still pending.
    pub fn poll_rescan(&mut self, now: Instant) -> bool {
        if self.first.is_some() || self.rescan_at.is_none_or(|at| at > now) {
            return false;
        }
        self.rescan_at = None;
        true
    }
}

/// What a batch of changes under `.git` can have changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitChange {
    /// Nothing shown: new objects, reflogs, lock files, the commit message
    /// being edited.
    Nothing,
    /// The index or the operation in progress: the status, not the refs.
    Status,
    /// `HEAD`, refs, config or anything not known: read everything.
    Everything,
}

/// Sorts `.git` paths (as [`split_git`] gave them) by what they can change,
/// so another tool refreshing the index or packing objects doesn't make the
/// app read every ref again.
pub fn classify_git(root: &Path, paths: &[PathBuf]) -> GitChange {
    paths
        .iter()
        .map(|path| classify_git_path(path.strip_prefix(root).unwrap_or(path)))
        .fold(GitChange::Nothing, GitChange::or)
}

impl GitChange {
    /// The larger of two changes.
    pub fn or(self, other: Self) -> Self {
        let size = |change| match change {
            Self::Nothing => 0,
            Self::Status => 1,
            Self::Everything => 2,
        };
        if size(other) > size(self) {
            other
        } else {
            self
        }
    }
}

/// [`classify_git`] for each repo the paths fall in: a folder of projects
/// has a `.git` per project. The repo is the folder holding the first
/// `.git` below `root`; repos with nothing shown are left out.
pub fn classify_git_by_repo(root: &Path, paths: &[PathBuf]) -> Vec<(PathBuf, GitChange)> {
    let mut repos: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for path in paths {
        let relative = path.strip_prefix(root).unwrap_or(path);
        let mut repo = root.to_path_buf();
        for component in relative.components() {
            if component == Component::Normal(".git".as_ref()) {
                break;
            }
            repo.push(component);
        }
        match repos.iter_mut().find(|(known, _)| *known == repo) {
            Some((_, group)) => group.push(path.clone()),
            None => repos.push((repo, vec![path.clone()])),
        }
    }
    repos
        .into_iter()
        .map(|(repo, group)| {
            let change = classify_git(root, &group);
            (repo, change)
        })
        .filter(|(_, change)| *change != GitChange::Nothing)
        .collect()
}

fn classify_git_path(path: &Path) -> GitChange {
    // The part inside the innermost `.git`.
    let inside: Vec<&OsStr> = path
        .components()
        .map(Component::as_os_str)
        .rev()
        .take_while(|part| *part != ".git")
        .collect();
    let (Some(first), Some(last)) = (inside.last(), inside.first()) else {
        // The `.git` folder itself: made (`git init`) or removed.
        return GitChange::Everything;
    };
    classify_entry(first, last)
}

/// What a change to `path`, relative to a git dir, can have moved.
pub fn classify_in_git_dir(path: &Path) -> GitChange {
    let mut parts = path.components().map(Component::as_os_str);
    match (parts.next(), path.file_name()) {
        (Some(first), Some(last)) => classify_entry(first, last),
        _ => GitChange::Everything,
    }
}

/// `first` is the name right under the git dir, `last` the changed file's.
fn classify_entry(first: &OsStr, last: &OsStr) -> GitChange {
    let first = first.to_string_lossy();
    // Written next to a file, then renamed over it: the rename reports the
    // file itself.
    if last.to_string_lossy().ends_with(".lock") {
        return GitChange::Nothing;
    }
    if SHOWS_NOTHING.contains(&first.as_ref()) {
        GitChange::Nothing
    } else if STATUS_ONLY.contains(&first.as_ref()) {
        GitChange::Status
    } else {
        GitChange::Everything
    }
}

/// Names right under `.git` that change nothing the app shows: objects,
/// reflogs, hooks, the commit message being edited, fetch bookkeeping.
const SHOWS_NOTHING: &[&str] = &[
    "objects",
    "logs",
    "lfs",
    "hooks",
    "fsmonitor--daemon",
    "fsmonitor--daemon.ipc",
    "COMMIT_EDITMSG",
    "FETCH_HEAD",
    "description",
    "gc.log",
];

/// Names right under `.git` that can change the status but not the refs: the
/// index and ignore rules, and the files of an operation in progress (which
/// every read looks at).
const STATUS_ONLY: &[&str] = &[
    "index",
    "info",
    "sparse-checkout",
    "MERGE_HEAD",
    "MERGE_MSG",
    "MERGE_MODE",
    "MERGE_RR",
    "AUTO_MERGE",
    "ORIG_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
    "BISECT_START",
    "BISECT_TERMS",
    "BISECT_EXPECTED_REV",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
    "SQUASH_MSG",
];

/// Splits a batch into paths under a `.git` folder (below `root`) and the
/// rest, keeping each part's order.
pub fn split_git(root: &Path, paths: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    paths.into_iter().partition(|path| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .components()
            .any(|component| component == Component::Normal(".git".as_ref()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn nothing_pending_means_no_deadline() {
        let mut debouncer = Debouncer::default();
        assert_eq!(debouncer.deadline(), None);
        assert_eq!(debouncer.poll(Instant::now()), None);
    }

    #[test]
    fn a_batch_flushes_after_the_quiet_period() {
        let t = Instant::now();
        let mut debouncer = Debouncer::default();
        debouncer.push(t, paths(&["a"]));
        assert_eq!(debouncer.deadline(), Some(t + QUIET));
        assert_eq!(debouncer.poll(t + ms(99)), None);
        assert_eq!(debouncer.poll(t + ms(100)), Some(paths(&["a"])));
        // Flushed: nothing left.
        assert_eq!(debouncer.deadline(), None);
    }

    #[test]
    fn each_event_restarts_the_quiet_timer() {
        let t = Instant::now();
        let mut debouncer = Debouncer::default();
        debouncer.push(t, paths(&["a"]));
        debouncer.push(t + ms(80), paths(&["b"]));
        assert_eq!(debouncer.poll(t + ms(150)), None);
        assert_eq!(debouncer.deadline(), Some(t + ms(180)));
        assert_eq!(debouncer.poll(t + ms(180)), Some(paths(&["a", "b"])));
    }

    #[test]
    fn steady_events_flush_at_the_ceiling() {
        let t = Instant::now();
        let mut debouncer = Debouncer::default();
        let mut now = t;
        while now < t + ms(500) {
            debouncer.push(now, paths(&["target/out"]));
            assert_eq!(debouncer.poll(now), None);
            now += ms(50);
        }
        assert_eq!(debouncer.deadline(), Some(t + MAX_WAIT));
        assert_eq!(debouncer.poll(now), Some(paths(&["target/out"])));
        // The next batch starts its own clock.
        debouncer.push(now, paths(&["x"]));
        assert_eq!(debouncer.deadline(), Some(now + QUIET));
    }

    #[test]
    fn duplicate_paths_are_kept_once_in_arrival_order() {
        let t = Instant::now();
        let mut debouncer = Debouncer::default();
        debouncer.push(t, paths(&["b", "a"]));
        debouncer.push(t, paths(&["a", "c", "b"]));
        assert_eq!(debouncer.poll(t + QUIET), Some(paths(&["b", "a", "c"])));
        // A path seen in an earlier batch counts again in the next.
        debouncer.push(t + QUIET, paths(&["a"]));
        assert_eq!(debouncer.poll(t + QUIET * 2), Some(paths(&["a"])));
    }

    #[test]
    fn both_paths_of_a_rename_are_kept() {
        let t = Instant::now();
        let mut debouncer = Debouncer::default();
        // Reported as one event with both paths, or as two events.
        debouncer.push(t, paths(&["old.rs", "new.rs"]));
        debouncer.push(t, paths(&["dir/a"]));
        debouncer.push(t, paths(&["dir/b"]));
        assert_eq!(
            debouncer.poll(t + QUIET),
            Some(paths(&["old.rs", "new.rs", "dir/a", "dir/b"]))
        );
    }

    #[test]
    fn git_paths_are_split_off() {
        let root = Path::new("/p");
        let batch = vec![
            root.join(".git/index"),
            root.join("src/main.rs"),
            root.join(".git"),
            root.join("vendor/lib/.git/HEAD"),
            root.join(".gitignore"),
        ];
        let (git, rest) = split_git(root, batch);
        assert_eq!(
            git,
            [
                root.join(".git/index"),
                root.join(".git"),
                root.join("vendor/lib/.git/HEAD")
            ]
        );
        assert_eq!(rest, [root.join("src/main.rs"), root.join(".gitignore")]);
        // A `.git` above the root doesn't count.
        let nested = Path::new("/repo/.git/worktree");
        let (git, rest) = split_git(nested, vec![nested.join("a.rs")]);
        assert!(git.is_empty());
        assert_eq!(rest, [nested.join("a.rs")]);
    }

    #[test]
    fn a_burst_is_followed_by_one_rescan_once_quiet() {
        let t = Instant::now();
        let mut debouncer = Debouncer::default();
        let burst: Vec<PathBuf> = (0..BURST).map(|i| PathBuf::from(format!("f{i}"))).collect();
        debouncer.push(t, burst);
        assert_eq!(debouncer.poll(t + QUIET).map(|b| b.len()), Some(BURST));
        assert_eq!(debouncer.deadline(), Some(t + QUIET + SETTLE));
        // More events push the rescan back.
        debouncer.push(t + ms(400), paths(&["late"]));
        assert!(!debouncer.poll_rescan(t + QUIET + SETTLE));
        assert_eq!(debouncer.poll(t + ms(500)), Some(paths(&["late"])));
        assert_eq!(debouncer.deadline(), Some(t + ms(400) + SETTLE));
        assert!(debouncer.poll_rescan(t + ms(400) + SETTLE));
        // Done: nothing left.
        assert_eq!(debouncer.deadline(), None);
        assert!(!debouncer.poll_rescan(t + ms(5000)));
    }

    #[test]
    fn a_small_batch_needs_no_rescan() {
        let t = Instant::now();
        let mut debouncer = Debouncer::default();
        debouncer.push(t, paths(&["a", "b"]));
        assert!(debouncer.poll(t + QUIET).is_some());
        assert_eq!(debouncer.deadline(), None);
    }

    #[test]
    fn a_watcher_error_asks_for_a_rescan() {
        let t = Instant::now();
        let mut debouncer = Debouncer::default();
        debouncer.push_rescan(t);
        assert_eq!(debouncer.deadline(), Some(t + SETTLE));
        assert!(!debouncer.poll_rescan(t + ms(10)));
        assert!(debouncer.poll_rescan(t + SETTLE));
    }

    #[test]
    fn git_paths_are_sorted_by_what_they_change() {
        let root = Path::new("/p");
        let change = |names: &[&str]| {
            let paths: Vec<PathBuf> = names.iter().map(|name| root.join(name)).collect();
            classify_git(root, &paths)
        };
        assert_eq!(change(&[]), GitChange::Nothing);
        assert_eq!(
            change(&[".git/objects/ab/cdef", ".git/logs/HEAD", ".git/index.lock"]),
            GitChange::Nothing
        );
        assert_eq!(change(&[".git/refs/heads/main.lock"]), GitChange::Nothing);
        assert_eq!(
            change(&[".git/objects/ab/cd", ".git/index"]),
            GitChange::Status
        );
        assert_eq!(change(&[".git/MERGE_HEAD"]), GitChange::Status);
        assert_eq!(change(&[".git/info/exclude"]), GitChange::Status);
        assert_eq!(change(&[".git/index", ".git/HEAD"]), GitChange::Everything);
        assert_eq!(change(&[".git/refs/heads/topic"]), GitChange::Everything);
        assert_eq!(change(&[".git/packed-refs"]), GitChange::Everything);
        assert_eq!(change(&[".git/config"]), GitChange::Everything);
        assert_eq!(change(&[".git"]), GitChange::Everything);
        // A nested repo's `.git` counts from its own `.git`.
        assert_eq!(change(&["vendor/lib/.git/index"]), GitChange::Status);
    }
}
