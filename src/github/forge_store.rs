//! One repo's remote state on GitHub: which GitHub repo its remotes point
//! at, and that repo's pull requests, issues, CI runs and check summaries.
//! Every repo of a workspace has its own, beside its `RepoStore`, so their
//! remote state never mixes either.
//!
//! Reads happen when something says a part may be stale: an
//! [`Invalidation`], from the poll timer here or from the account (a relay,
//! a new sign-in). Lists are read with their last ETag, so an unchanged list
//! costs GitHub nothing. Each part keeps its last good value through a
//! failed read, with the error beside it, so the panel never blanks.
//!
//! The timer is adaptive: quick while the panel is on show and CI is
//! running, slow while it is hidden, and a safety net only while a relay is
//! live. A rate limit or network failure backs it off.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use forge::{
    CheckState, CheckSummary, Fetched, Forge, ForgeError, Invalidation, Issue, ListState, PrState,
    PullRequest, RemoteRepo, RepoKey, Repository, WorkflowRun, parse_remote,
};
use futures::StreamExt as _;
use gpui_kit::component::dock::{PanelInfo, PanelState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EventEmitter, Global, SharedString, Task};

use super::account::{AccountChanged, Connection, GitHubAccount, RemoteInvalidated};
use super::reads::{SLOW, pause};
use super::sample;
use crate::git::repo_store::{RepoChanged, RepoStore};

/// While the panel shows and CI runs.
const QUICK: Duration = Duration::from_secs(20);
/// While the panel shows.
const SHOWN: Duration = Duration::from_secs(60);
/// While it doesn't.
const HIDDEN: Duration = Duration::from_secs(5 * 60);
/// While a relay is live.
const SAFETY_NET: Duration = Duration::from_secs(10 * 60);
/// Check summaries read per poll at most, for the open pull requests shown
/// first.
const CHECKS_PER_POLL: usize = 15;
/// Requests left below which polling waits for the budget to refill.
const BUDGET_LOW: u32 = 100;
/// Requests left below which polling slows to half speed.
const BUDGET_SHRINKING: u32 = 500;
/// The longest wait for a refill (GitHub's window is an hour).
const BUDGET_WAIT: Duration = Duration::from_secs(15 * 60);

/// One part of the remote state: its last good value, and how reading it
/// is going.
pub struct Part<T> {
    value: Option<T>,
    etag: Option<String>,
    loading: bool,
    /// The read has been out for longer than [`SLOW`].
    slow: bool,
    /// Something changed while a read was running: read once more after it.
    again: bool,
    error: Option<ForgeError>,
    read_at: Option<SystemTime>,
    task: Option<Task<()>>,
    /// The read of its first rows, ahead of the whole.
    newest: Option<Task<()>>,
    clock: Option<Task<()>>,
}

impl<T> Default for Part<T> {
    fn default() -> Self {
        Self {
            value: None,
            etag: None,
            loading: false,
            slow: false,
            again: false,
            error: None,
            read_at: None,
            task: None,
            newest: None,
            clock: None,
        }
    }
}

impl<T> Part<T> {
    /// The last good value.
    pub fn value(&self) -> Option<&T> {
        self.value.as_ref()
    }

    /// A read is running.
    pub fn loading(&self) -> bool {
        self.loading
    }

    /// The read running has been at it for long.
    pub fn slow(&self) -> bool {
        self.slow
    }

    /// Gives a read that looks stuck up, so that another can start at once.
    /// `true` when there was one.
    fn give_up(&mut self) -> bool {
        let stuck = self.loading && self.slow;
        if stuck {
            self.loading = false;
            self.slow = false;
            self.again = false;
            self.task = None;
            self.newest = None;
            self.clock = None;
        }
        stuck
    }

    /// Why the last read failed, if it did.
    pub fn error(&self) -> Option<&ForgeError> {
        self.error.as_ref()
    }

    /// When a read last came back.
    pub fn read_at(&self) -> Option<SystemTime> {
        self.read_at
    }

    /// What was read, for another time: a read under way is given up.
    fn set_aside(&mut self) -> Self {
        let read = std::mem::take(self);
        Self {
            value: read.value,
            etag: read.etag,
            read_at: read.read_at,
            ..Self::default()
        }
    }

    /// The value may have changed just now: a read already running may
    /// have missed it.
    fn stale(&mut self) {
        self.again = self.loading;
    }

    /// The last read failed for a reason that may pass.
    fn failing(&self) -> bool {
        self.error.as_ref().is_some_and(ForgeError::is_transient)
    }
}

/// The remote state changed (or how reading it is going).
#[derive(Debug, Clone, Copy)]
pub struct ForgeChanged;

pub struct ForgeStore {
    repo_store: Entity<RepoStore>,
    account: Entity<GitHubAccount>,
    /// The sign-in the state was read with.
    session: Option<u64>,
    /// The lists in the states that aren't on show, as last read.
    pull_lists: HashMap<ListState, Part<Arc<[PullRequest]>>>,
    issue_lists: HashMap<ListState, Part<Arc<[Issue]>>>,
    /// The made-up repo of [`Self::sample`]: its remote and branch are the
    /// sample's, not the local repo's.
    sample: bool,
    /// The remote picked by hand, if any.
    chosen_remote: Option<String>,
    /// The remote in use and the GitHub repo it names.
    remote: Option<(String, RemoteRepo)>,
    repository: Part<Repository>,
    pulls: Part<Arc<[PullRequest]>>,
    issues: Part<Arc<[Issue]>>,
    runs: Part<Arc<[WorkflowRun]>>,
    /// Check summaries by commit.
    checks: HashMap<String, CheckSummary>,
    /// Commits whose summary is to be read again, showing meanwhile.
    checks_stale: HashSet<String>,
    checks_reading: HashSet<String>,
    /// The latest pull request from a branch in any state, by branch, for
    /// branches the open list has none for; `None` when it has never had one.
    branch_pulls: HashMap<String, Option<PullRequest>>,
    branch_reading: HashSet<String>,
    pull_state: ListState,
    issue_state: ListState,
    /// The repo the account's relay watches for this store.
    watched: Option<RepoKey>,
    /// The panel is on show.
    visible: bool,
    /// Something changed while the panel was hidden; read on next show.
    dirty: bool,
    /// Polls failed in a row.
    failures: u32,
    /// How long to wait before the next one then.
    backoff: Duration,
    /// The current poll has been counted in `failures`.
    poll_failed: bool,
    _timer: Option<Task<()>>,
    _subscriptions: Vec<gpui_kit::Subscription>,
}

impl EventEmitter<ForgeChanged> for ForgeStore {}

/// What was last read of each repo whose store went away, by its folder: a
/// window that turns back to a project shows it while it is read again.
#[derive(Default)]
struct Memory(HashMap<PathBuf, Known>);

impl Global for Memory {}

/// How many repos are remembered.
const REMEMBERED: usize = 16;

struct Known {
    /// Whose sign-in read it, and from which GitHub repo.
    session: Option<u64>,
    remote: Option<(String, RemoteRepo)>,
    repository: Part<Repository>,
    pulls: Part<Arc<[PullRequest]>>,
    issues: Part<Arc<[Issue]>>,
    runs: Part<Arc<[WorkflowRun]>>,
    checks: HashMap<String, CheckSummary>,
    branch_pulls: HashMap<String, Option<PullRequest>>,
    pull_state: ListState,
    issue_state: ListState,
}

impl ForgeStore {
    pub fn new(repo_store: Entity<RepoStore>, cx: &mut Context<Self>) -> Self {
        let account = GitHubAccount::global(cx);
        Self::over(repo_store, account, false, cx)
    }

    /// A store over the made-up repo in [`sample`], for the gallery.
    pub fn sample(cx: &mut Context<Self>) -> Self {
        // No folder: the sample has no local side, and must not find one.
        let nowhere = std::env::temp_dir().join("openae-sample-repo");
        let repo_store = cx.new(|cx| RepoStore::new(nowhere, cx));
        let (forge, account) = sample::forge();
        let account = cx.new(|cx| GitHubAccount::sample(forge, account, cx));
        Self::over(repo_store, account, true, cx)
    }

    fn over(
        repo_store: Entity<RepoStore>,
        account: Entity<GitHubAccount>,
        sample: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.subscribe(&repo_store, |this, _, _: &RepoChanged, cx| this.remap(cx)),
            cx.subscribe(&account, |this, account, _: &AccountChanged, cx| {
                // Signed in: read at once when shown; signed out: drop what
                // was read. Every read of the inbox says so too, and changes
                // nothing here.
                let session = account.read(cx).session();
                let same = std::mem::replace(&mut this.session, session) == session;
                if same {
                    cx.emit(ForgeChanged);
                    cx.notify();
                } else if session.is_none() {
                    this.clear(cx);
                } else if this.visible {
                    this.refresh(cx);
                } else {
                    this.dirty = true;
                    cx.emit(ForgeChanged);
                }
            }),
            cx.subscribe(&account, |this, _, event: &RemoteInvalidated, cx| {
                this.invalidate(&event.0, cx);
            }),
        ];
        let session = account.read(cx).session();
        let mut this = Self {
            repo_store,
            account,
            session,
            pull_lists: HashMap::new(),
            issue_lists: HashMap::new(),
            sample,
            chosen_remote: None,
            remote: None,
            repository: Part::default(),
            pulls: Part::default(),
            issues: Part::default(),
            runs: Part::default(),
            checks: HashMap::new(),
            checks_stale: HashSet::new(),
            checks_reading: HashSet::new(),
            branch_pulls: HashMap::new(),
            branch_reading: HashSet::new(),
            pull_state: ListState::Open,
            issue_state: ListState::Open,
            watched: None,
            visible: false,
            dirty: false,
            failures: 0,
            backoff: SHOWN,
            poll_failed: false,
            _timer: None,
            _subscriptions: subscriptions,
        };
        this.remote = this.pick_remote(cx);
        if !sample {
            this.recall(cx);
            cx.on_release(|this, cx| this.remember(cx)).detach();
        }
        this.start_timer(cx);
        this
    }

    /// Keeps what was read for the next store of this repo.
    fn remember(&mut self, cx: &mut App) {
        if self.remote.is_none() || self.repository.value.is_none() {
            return;
        }
        let known = Known {
            session: self.session,
            remote: self.remote.take(),
            repository: self.repository.set_aside(),
            pulls: self.pulls.set_aside(),
            issues: self.issues.set_aside(),
            runs: self.runs.set_aside(),
            checks: std::mem::take(&mut self.checks),
            branch_pulls: std::mem::take(&mut self.branch_pulls),
            pull_state: self.pull_state,
            issue_state: self.issue_state,
        };
        let root = self.repo_store.read(cx).root().to_path_buf();
        cx.update_default_global(|memory: &mut Memory, _| {
            let known_repos = &mut memory.0;
            if known_repos.len() >= REMEMBERED && !known_repos.contains_key(&root) {
                let oldest = known_repos
                    .iter()
                    .min_by_key(|(_, known)| known.repository.read_at)
                    .map(|(root, _)| root.clone());
                if let Some(oldest) = oldest {
                    known_repos.remove(&oldest);
                }
            }
            known_repos.insert(root, known);
        });
    }

    /// Starts from what the last store of this repo read, if that was the
    /// same GitHub repo under the same sign-in. It is read again once shown.
    fn recall(&mut self, cx: &mut Context<Self>) {
        if self.remote.is_none() {
            return;
        }
        // The remote was known from the start, so nothing else will say that
        // there is something to read.
        self.dirty = true;
        let root = self.repo_store.read(cx).root().to_path_buf();
        let known = cx.update_default_global(|memory: &mut Memory, _| memory.0.remove(&root));
        if let Some(known) = known
            && known.session == self.session
            && known.remote == self.remote
        {
            self.repository = known.repository;
            self.pulls = known.pulls;
            self.issues = known.issues;
            self.runs = known.runs;
            self.checks_stale = known.checks.keys().cloned().collect();
            self.checks = known.checks;
            self.branch_pulls = known.branch_pulls;
            self.pull_state = known.pull_state;
            self.issue_state = known.issue_state;
        }
        self.sync_watch(cx);
    }

    /// Polls from now on, as often as [`Self::every`] says at each turn.
    fn start_timer(&mut self, cx: &mut Context<Self>) {
        // Tests poll when they say so.
        if cfg!(test) {
            return;
        }
        self._timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(every) = this.update(cx, |this, cx| this.every(cx)) else {
                    return;
                };
                cx.background_executor().timer(every).await;
                let polled = this.update(cx, |this, cx| {
                    if this.visible {
                        this.poll(cx);
                    }
                });
                if polled.is_err() {
                    return;
                }
            }
        }));
    }

    // Reading -----------------------------------------------------------------

    /// The local repo this GitHub side belongs to.
    pub fn repo_store(&self) -> &Entity<RepoStore> {
        &self.repo_store
    }

    /// The GitHub repo and the client to read it with, or why there is
    /// nothing to read with right now.
    pub fn client(&self, cx: &App) -> Result<(RemoteRepo, Arc<dyn Forge>), SharedString> {
        let Some((_, repo)) = &self.remote else {
            return Err("This repository has no GitHub remote".into());
        };
        if let Some(forge) = self.forge(cx) {
            return Ok((repo.clone(), forge));
        }
        Err(match self.account.read(cx).connection() {
            Connection::Loading | Connection::Validating => "Connecting to GitHub…".into(),
            Connection::Offline { note } => format!("Can't reach GitHub: {note}").into(),
            _ => "Not signed in to GitHub".into(),
        })
    }

    /// How a tab of this repo is saved in a layout: the repo's folder and
    /// what the tab shows of it.
    pub fn saved_tab(&self, name: &str, number: Option<u64>, cx: &App) -> PanelState {
        let mut state = PanelState::new(name);
        state.info = PanelInfo::panel(serde_json::json!({
            "repo": self.repo_store.read(cx).root(),
            "number": number,
        }));
        state
    }

    /// The remote in use and the GitHub repo it names; `None` when no remote
    /// points at GitHub.
    pub fn remote(&self) -> Option<&(String, RemoteRepo)> {
        self.remote.as_ref()
    }

    /// The remotes that point at GitHub, by name, to pick from.
    pub fn github_remotes(&self, cx: &App) -> Vec<(String, RemoteRepo)> {
        let host = self.account.read(cx).host().to_owned();
        let Some(info) = self.repo_store.read(cx).info() else {
            return Vec::new();
        };
        info.remotes
            .iter()
            .filter_map(|remote| {
                let url = remote.fetch.as_ref()?;
                let repo = parse_remote(url.host.as_deref()?, &url.path)?;
                (repo.host == host).then(|| (remote.name.clone(), repo))
            })
            .collect()
    }

    pub fn pulls(&self) -> &Part<Arc<[PullRequest]>> {
        &self.pulls
    }

    pub fn issues(&self) -> &Part<Arc<[Issue]>> {
        &self.issues
    }

    pub fn runs(&self) -> &Part<Arc<[WorkflowRun]>> {
        &self.runs
    }

    /// The checks on `sha`, once read.
    pub fn checks(&self, sha: &str) -> Option<CheckSummary> {
        self.checks.get(sha).copied()
    }

    pub fn pull_state(&self) -> ListState {
        self.pull_state
    }

    pub fn issue_state(&self) -> ListState {
        self.issue_state
    }

    /// The open pull request from `branch`, if the list has one.
    pub fn pull_for_branch(&self, branch: &str) -> Option<&PullRequest> {
        self.pulls.value.as_ref()?.iter().find(|pull| {
            pull.state == PrState::Open && pull.head_branch == branch && !pull.head.contains(':')
        })
    }

    /// For a branch with no open pull request: the latest one it had
    /// (merged or closed); `Some(None)` when it never had one, `None` while
    /// that isn't known yet.
    pub fn past_pull_for_branch(&self, branch: &str) -> Option<Option<&PullRequest>> {
        self.branch_pulls.get(branch).map(Option::as_ref)
    }

    /// The client, while signed in.
    pub fn forge(&self, cx: &App) -> Option<Arc<dyn Forge>> {
        self.account.read(cx).forge()
    }

    /// Has the next reads go out on new connections (see
    /// [`Forge::reconnect`]).
    pub fn reconnect(&self, cx: &App) {
        if let Some(forge) = self.forge(cx) {
            forge.reconnect();
        }
    }

    /// Some list has been read, at some point.
    pub fn has_read(&self) -> bool {
        self.pulls.value.is_some() || self.issues.value.is_some() || self.runs.value.is_some()
    }

    /// Reading a list takes long.
    pub fn slow(&self) -> bool {
        self.pulls.slow || self.issues.slow || self.runs.slow
    }

    pub fn account(&self) -> &Entity<GitHubAccount> {
        &self.account
    }

    /// The repo's key for invalidations: by GitHub's id once read.
    pub fn key(&self) -> Option<RepoKey> {
        let (_, repo) = self.remote.as_ref()?;
        Some(RepoKey {
            host: repo.host.clone(),
            full_name: repo.full_name(),
            id: self
                .repository
                .value
                .as_ref()
                .map(|repository| repository.id),
        })
    }

    /// The local branch, if `HEAD` is on one.
    pub fn current_branch(&self, cx: &App) -> Option<String> {
        if self.sample {
            return Some(sample::BRANCH.to_owned());
        }
        let refs = self.repo_store.read(cx).refs()?;
        refs.head_branch().map(|branch| branch.name.clone())
    }

    /// The signed-in login, when connected.
    pub fn login(&self, cx: &App) -> Option<String> {
        self.account.read(cx).login().map(str::to_owned)
    }

    /// The account may push here (merge, close, re-run). Unknown until the
    /// repo is read: then no.
    pub fn can_push(&self) -> bool {
        self.repository
            .value
            .as_ref()
            .is_some_and(|repository| repository.can_push && !repository.archived)
    }

    /// The repo's default branch, once read.
    pub fn default_branch(&self) -> Option<String> {
        self.repository
            .value
            .as_ref()
            .map(|repository| repository.default_branch.clone())
    }

    /// Whether the checked-out branch tracks a remote branch: one a pull
    /// request can start from.
    pub fn head_pushed(&self, cx: &App) -> bool {
        self.repo_store
            .read(cx)
            .refs()
            .and_then(|refs| refs.head_branch())
            .is_some_and(|branch| branch.upstream.is_some())
    }

    /// The local repo's folder, for opening a pull request's files.
    pub fn workdir(&self, cx: &App) -> Option<std::path::PathBuf> {
        self.repo_store.read(cx).info()?.workdir.clone()
    }

    // Changing what is shown ------------------------------------------------

    /// Shows `state`'s pull requests.
    pub fn set_pull_state(&mut self, state: ListState, cx: &mut Context<Self>) {
        if self.pull_state != state {
            let shown = self.pulls.set_aside();
            self.pull_lists.insert(self.pull_state, shown);
            self.pull_state = state;
            self.pulls = self.pull_lists.remove(&state).unwrap_or_default();
            self.read_pulls(cx);
        }
    }

    /// Shows `state`'s issues.
    pub fn set_issue_state(&mut self, state: ListState, cx: &mut Context<Self>) {
        if self.issue_state != state {
            let shown = self.issues.set_aside();
            self.issue_lists.insert(self.issue_state, shown);
            self.issue_state = state;
            self.issues = self.issue_lists.remove(&state).unwrap_or_default();
            self.read_issues(cx);
        }
    }

    /// Uses `name`'s remote from now on.
    pub fn choose_remote(&mut self, name: String, cx: &mut Context<Self>) {
        self.chosen_remote = Some(name);
        self.remap(cx);
    }

    /// The panel came on show, or went: polling speeds up or slows down. On
    /// show, stale parts are read at once.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        self.start_timer(cx);
        let stale = self
            .pulls
            .read_at
            .is_none_or(|at| at.elapsed().is_ok_and(|since| since > SHOWN));
        if visible {
            let was_dirty = std::mem::take(&mut self.dirty);
            if was_dirty || stale {
                self.poll(cx);
            }
        }
    }

    /// The user asks for it all anew: reads that look stuck are given up
    /// first, with the connections they were stuck on.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        let stuck = [
            self.repository.give_up(),
            self.pulls.give_up(),
            self.issues.give_up(),
            self.runs.give_up(),
        ];
        if stuck.contains(&true) {
            self.checks_reading.clear();
            self.branch_reading.clear();
            self.reconnect(cx);
        }
        self.refresh(cx);
    }

    /// Reads everything shown again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.dirty = false;
        self.checks_stale.extend(self.checks.keys().cloned());
        self.branch_pulls.clear();
        self.repository.stale();
        self.pulls.stale();
        self.issues.stale();
        self.runs.stale();
        self.read_repository(cx);
        self.poll(cx);
    }

    // Invalidations -----------------------------------------------------------

    /// Reads what `invalidation` says may be stale, if it is this repo's.
    /// While the panel is hidden the read is deferred to the next show.
    pub fn invalidate(&mut self, invalidation: &Invalidation, cx: &mut Context<Self>) {
        if !self.visible {
            self.dirty = true;
            return;
        }
        let ours = |key: &RepoKey| self.is_ours(key);
        match invalidation {
            Invalidation::Everything => self.refresh(cx),
            Invalidation::Notifications => {}
            Invalidation::Repository(key) if ours(key) => self.read_repository(cx),
            Invalidation::PullRequests(key) | Invalidation::PullRequest(key, _) if ours(key) => {
                self.pulls.stale();
                self.read_pulls(cx);
            }
            Invalidation::Issues(key) | Invalidation::Issue(key, _) if ours(key) => {
                self.issues.stale();
                self.read_issues(cx);
            }
            Invalidation::Runs(key) if ours(key) => {
                self.runs.stale();
                self.read_runs(cx);
            }
            Invalidation::Checks(key, sha) if ours(key) => {
                self.read_checks(vec![sha.clone()], cx);
            }
            _ => {}
        }
    }

    fn is_ours(&self, key: &RepoKey) -> bool {
        let Some(mine) = self.key() else {
            return false;
        };
        match (mine.id, key.id) {
            (Some(mine), Some(theirs)) => mine == theirs,
            _ => mine.host == key.host && mine.full_name.eq_ignore_ascii_case(&key.full_name),
        }
    }

    // Polling -----------------------------------------------------------------

    /// The poll interval, stretched when the account's request budget runs
    /// low: other apps and scripts share it, and a poll that finds it empty
    /// only fails.
    fn every(&self, cx: &App) -> Duration {
        let every = self.usual_every(cx);
        let Some(limit) = self.forge(cx).and_then(|forge| forge.rate_limit()) else {
            return every;
        };
        if limit.remaining < BUDGET_LOW {
            let refill = limit
                .reset
                .duration_since(SystemTime::now())
                .unwrap_or_default()
                + Duration::from_secs(5);
            return refill.clamp(every, BUDGET_WAIT.max(every));
        }
        if limit.remaining < BUDGET_SHRINKING {
            return every * 2;
        }
        every
    }

    fn usual_every(&self, cx: &App) -> Duration {
        if self.failures > 0 {
            return self.backoff;
        }
        if self.account.read(cx).push_live() {
            return SAFETY_NET;
        }
        if !self.visible {
            return HIDDEN;
        }
        let running = self.runs.value.as_ref().is_some_and(|runs| {
            runs.iter()
                .any(|run| run.check_state() == CheckState::Pending)
        });
        if running { QUICK } else { SHOWN }
    }

    /// One poll: the lists, then checks for the open pull requests.
    fn poll(&mut self, cx: &mut Context<Self>) {
        if self.remote.is_none() || self.forge(cx).is_none() {
            return;
        }
        self.poll_failed = false;
        if self.repository.value.is_none() {
            self.read_repository(cx);
        }
        self.read_pulls(cx);
        self.read_issues(cx);
        self.read_runs(cx);
    }

    /// Check summaries for the open pull requests near the top whose head
    /// hasn't been read, or was still pending.
    fn read_pull_checks(&mut self, cx: &mut Context<Self>) {
        let Some(pulls) = self.pulls.value.clone() else {
            return;
        };
        let wanted: Vec<String> = pulls
            .iter()
            .filter(|pull| pull.state == PrState::Open)
            .map(|pull| pull.head_sha.clone())
            .filter(|sha| {
                self.checks_stale.contains(sha)
                    || self
                        .checks
                        .get(sha)
                        .is_none_or(|summary| summary.state() == CheckState::Pending)
            })
            .take(CHECKS_PER_POLL)
            .collect();
        self.read_checks(wanted, cx);
    }

    /// When `HEAD`'s branch (not the default) has no open pull request:
    /// whether it had one, so the panel doesn't offer to open a second.
    fn read_branch_pull(&mut self, cx: &mut Context<Self>) {
        let Some(branch) = self.current_branch(cx) else {
            return;
        };
        if self.default_branch().as_deref() == Some(branch.as_str())
            || self.pull_for_branch(&branch).is_some()
            || self.branch_pulls.contains_key(&branch)
            || !self.branch_reading.insert(branch.clone())
        {
            return;
        }
        let (Some((_, repo)), Some(forge)) = (self.remote.clone(), self.forge(cx)) else {
            self.branch_reading.remove(&branch);
            return;
        };
        cx.spawn(async move |this, cx| {
            let asked = branch.clone();
            let read = smol::unblock(move || forge.branch_pull_requests(&repo, &asked)).await;
            this.update(cx, |this, cx| {
                this.branch_reading.remove(&branch);
                if let Ok(pulls) = read {
                    this.branch_pulls.insert(branch, pulls.into_iter().next());
                    cx.emit(ForgeChanged);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // Reads -------------------------------------------------------------------

    /// Runs `call` in the background for the part `part` picks, keeping the
    /// last good value through a failure. `reread` is the call that got
    /// here, for a change that lands while the read runs.
    fn read_part<T: Send + 'static>(
        &mut self,
        part: fn(&mut Self) -> &mut Part<T>,
        call: impl FnOnce(&dyn Forge, &RemoteRepo, Option<&str>) -> Result<Fetched<T>, ForgeError>
        + Send
        + 'static,
        then_checks: bool,
        reread: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        let (Some((_, repo)), Some(forge)) = (self.remote.clone(), self.forge(cx)) else {
            return;
        };
        let slot = part(self);
        if slot.loading {
            return;
        }
        slot.loading = true;
        let etag = slot.etag.clone();
        slot.clock = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            this.update(cx, |this, cx| {
                let slot = part(this);
                if slot.loading {
                    slot.slow = true;
                    cx.emit(ForgeChanged);
                    cx.notify();
                }
            })
            .ok();
        }));
        slot.task = Some(cx.spawn(async move |this, cx| {
            let read = smol::unblock(move || call(forge.as_ref(), &repo, etag.as_deref())).await;
            this.update(cx, |this, cx| {
                let failed = read.as_ref().err().cloned();
                let slot = part(this);
                slot.loading = false;
                slot.slow = false;
                slot.clock = None;
                let again = std::mem::take(&mut slot.again);
                slot.read_at = Some(SystemTime::now());
                match read {
                    Ok(Fetched::NotModified) => slot.error = None,
                    Ok(Fetched::Fresh { value, etag }) => {
                        slot.value = Some(value);
                        slot.etag = etag;
                        slot.error = None;
                        // Pull requests came and went: ask about branches
                        // again.
                        if then_checks {
                            this.branch_pulls.clear();
                        }
                    }
                    Err(error) => slot.error = Some(error),
                }
                match failed {
                    Some(error) if error.needs_sign_in() => {
                        this.account.update(cx, |account, cx| account.refused(cx));
                    }
                    Some(error) if error.is_transient() => {
                        if !std::mem::replace(&mut this.poll_failed, true) {
                            this.failures = this.failures.saturating_add(1);
                            this.backoff = pause(&error, this.failures);
                            // The timer still waits for the usual turn.
                            this.start_timer(cx);
                        }
                    }
                    _ if !this.failing() => this.failures = 0,
                    _ => {}
                }
                // Checks follow the list: once it is back, its heads are
                // known.
                if then_checks {
                    this.read_pull_checks(cx);
                    this.read_branch_pull(cx);
                }
                this.sync_watch(cx);
                cx.emit(ForgeChanged);
                cx.notify();
                if again {
                    reread(this, cx);
                }
            })
            .ok();
        }));
        cx.emit(ForgeChanged);
        cx.notify();
    }

    /// Reads the first rows of a list that was never read, to show them
    /// while the whole of it is on its way: that takes seconds in a busy
    /// repo.
    fn read_newest<T: Send + Sync + 'static>(
        &mut self,
        part: fn(&mut Self) -> &mut Part<Arc<[T]>>,
        call: impl FnOnce(&dyn Forge, &RemoteRepo) -> Result<Vec<T>, ForgeError> + Send + 'static,
        then: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        let slot = part(self);
        if slot.value.is_some() || slot.loading {
            return;
        }
        let (Some((_, repo)), Some(forge)) = (self.remote.clone(), self.forge(cx)) else {
            return;
        };
        part(self).newest = Some(cx.spawn(async move |this, cx| {
            let read = smol::unblock(move || call(forge.as_ref(), &repo)).await;
            this.update(cx, |this, cx| {
                // The whole list says what went wrong, and that there is
                // nothing in it.
                let Ok(rows) = read else { return };
                let slot = part(this);
                if rows.is_empty() || slot.value.is_some() || !slot.loading {
                    return;
                }
                slot.value = Some(rows.into());
                then(this, cx);
                cx.emit(ForgeChanged);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Some part's last read failed for a reason that may pass.
    fn failing(&self) -> bool {
        self.repository.failing()
            || self.pulls.failing()
            || self.issues.failing()
            || self.runs.failing()
    }

    fn read_repository(&mut self, cx: &mut Context<Self>) {
        self.read_part(
            |this| &mut this.repository,
            |forge, repo, _| {
                forge
                    .repository(repo)
                    .map(|value| Fetched::Fresh { value, etag: None })
            },
            false,
            Self::read_repository,
            cx,
        );
    }

    fn read_pulls(&mut self, cx: &mut Context<Self>) {
        let state = self.pull_state;
        self.read_newest(
            |this| &mut this.pulls,
            move |forge, repo| forge.newest_pull_requests(repo, state),
            Self::read_pull_checks,
            cx,
        );
        self.read_part(
            |this| &mut this.pulls,
            move |forge, repo, etag| {
                Ok(match forge.pull_requests(repo, state, etag)? {
                    Fetched::Fresh { value, etag } => Fetched::Fresh {
                        value: value.into(),
                        etag,
                    },
                    Fetched::NotModified => Fetched::NotModified,
                })
            },
            true,
            Self::read_pulls,
            cx,
        );
    }

    fn read_issues(&mut self, cx: &mut Context<Self>) {
        let state = self.issue_state;
        self.read_newest(
            |this| &mut this.issues,
            move |forge, repo| forge.newest_issues(repo, state),
            |_, _| {},
            cx,
        );
        self.read_part(
            |this| &mut this.issues,
            move |forge, repo, etag| {
                Ok(match forge.issues(repo, state, etag)? {
                    Fetched::Fresh { value, etag } => Fetched::Fresh {
                        value: value.into(),
                        etag,
                    },
                    Fetched::NotModified => Fetched::NotModified,
                })
            },
            false,
            Self::read_issues,
            cx,
        );
    }

    fn read_runs(&mut self, cx: &mut Context<Self>) {
        self.read_part(
            |this| &mut this.runs,
            |forge, repo, etag| {
                Ok(match forge.workflow_runs(repo, None, etag)? {
                    Fetched::Fresh { value, etag } => Fetched::Fresh {
                        value: value.into(),
                        etag,
                    },
                    Fetched::NotModified => Fetched::NotModified,
                })
            },
            false,
            Self::read_runs,
            cx,
        );
    }

    /// Reads the check summaries of `shas`, one request pair each.
    fn read_checks(&mut self, shas: Vec<String>, cx: &mut Context<Self>) {
        let (Some((_, repo)), Some(forge)) = (self.remote.clone(), self.forge(cx)) else {
            return;
        };
        let shas: Vec<String> = shas
            .into_iter()
            .filter(|sha| self.checks_reading.insert(sha.clone()))
            .collect();
        if shas.is_empty() {
            return;
        }
        // Each summary shows as soon as it is here: one that takes long, or
        // can't be read, holds none of the others up.
        let (sender, mut landed) = futures::channel::mpsc::unbounded();
        cx.spawn(async move |this, cx| {
            let reading = smol::unblock(move || {
                // One pair of requests per commit (see `Forge::checks`), a
                // few commits at a time; each call uses its own two reads
                // side by side.
                const PARALLEL: usize = 4;
                let left = parking_lot::Mutex::new(shas.into_iter());
                let next = || left.lock().next();
                std::thread::scope(|scope| {
                    for _ in 0..PARALLEL {
                        scope.spawn(|| {
                            while let Some(sha) = next() {
                                let summary = forge.checks(&repo, &sha);
                                // Gone receiver: nobody is waiting for it.
                                sender.unbounded_send((sha, summary)).ok();
                            }
                        });
                    }
                });
            });
            while let Some((sha, summary)) = landed.next().await {
                let shown = this.update(cx, |this, cx| {
                    this.checks_reading.remove(&sha);
                    // A failed read keeps the last good one; the next poll
                    // asks again.
                    if let Ok(summary) = summary {
                        this.checks_stale.remove(&sha);
                        this.checks.insert(sha, summary);
                        cx.emit(ForgeChanged);
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    break;
                }
            }
            reading.await;
        })
        .detach();
    }

    /// Tells the account which repo this store shows, once its id is known,
    /// so live updates cover it.
    fn sync_watch(&mut self, cx: &mut Context<Self>) {
        let key = self.key().filter(|key| key.id.is_some());
        if key == self.watched {
            return;
        }
        self.watched = key.clone();
        let store = cx.entity();
        self.account
            .update(cx, |account, cx| account.watch_repo(&store, key, cx));
    }

    // Mapping -----------------------------------------------------------------

    /// The remote to use: the one picked by hand, else `upstream` (where a
    /// fork's pull requests live), else `origin`, else the first that
    /// points at GitHub.
    fn pick_remote(&self, cx: &App) -> Option<(String, RemoteRepo)> {
        if self.sample {
            return Some(("origin".to_owned(), sample::remote()));
        }
        let remotes = self.github_remotes(cx);
        let named = |name: &str| remotes.iter().find(|(remote, _)| remote == name).cloned();
        self.chosen_remote
            .as_deref()
            .and_then(named)
            .or_else(|| named("upstream"))
            .or_else(|| named("origin"))
            .or_else(|| remotes.first().cloned())
    }

    /// The remotes may have changed: when the GitHub repo did, start over.
    fn remap(&mut self, cx: &mut Context<Self>) {
        let remote = self.pick_remote(cx);
        if remote == self.remote {
            return;
        }
        self.remote = remote;
        self.clear(cx);
        if self.visible {
            self.refresh(cx);
        } else {
            self.dirty = true;
        }
    }

    /// Drops everything read.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.repository = Part::default();
        self.pulls = Part::default();
        self.issues = Part::default();
        self.runs = Part::default();
        self.pull_lists.clear();
        self.issue_lists.clear();
        self.checks.clear();
        self.checks_stale.clear();
        self.checks_reading.clear();
        self.branch_pulls.clear();
        self.failures = 0;
        self.dirty = false;
        self.sync_watch(cx);
        cx.emit(ForgeChanged);
        cx.notify();
    }
}
