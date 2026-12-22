//! Fetching on its own, so the upstream counts and the remote branches stay
//! current without anyone pressing Fetch.
//!
//! What makes it fetch is a signal that the remote may have moved, from any
//! source. [`AutoFetch::remote_moved`] is that signal. Today the only source is a
//! timer; the relay, later, is a second one that calls `remote_moved` when a
//! push lands, and says so with [`AutoFetch::set_push_source_live`], which
//! slows the timer down to a safety net. Nothing else changes.
//!
//! A background fetch never opens a sign-in window (`SyncWrite::Fetch`'s
//! `background`), never shows an error in the panel (only in the Fetch
//! button's tooltip), is skipped while any fetch, pull or push runs, and is
//! cancelled if it hangs.

use std::time::Duration;

use git::SyncWrite;
use gpui_kit::{Context, Entity, Task};

use crate::git::repo_store::{RepoStore, SyncFinished};

/// How often the timer wakes to re-check the setting while auto-fetch is
/// off, so turning it back on takes effect without a restart.
const POLL_WHEN_OFF: Duration = Duration::from_secs(30);
/// How often once a push source (the relay) is live: a safety net.
const EVERY_WITH_PUSH: Duration = Duration::from_secs(15 * 60);
/// The first fetch after the window opens, once startup has settled.
const FIRST: Duration = Duration::from_secs(10);
/// A background fetch still running after this is stuck on the network.
const GIVE_UP: Duration = Duration::from_secs(2 * 60);

pub struct AutoFetch {
    repo: Entity<RepoStore>,
    /// A push source says when the remote moves, so the timer can wait.
    push_source_live: bool,
    /// The remote moved while something else ran: fetch once it ends.
    wanted: bool,
    /// Cancels the running background fetch if it hangs.
    give_up: Option<Task<()>>,
    _timer: Option<Task<()>>,
    _finished: gpui_kit::Subscription,
}

impl AutoFetch {
    pub fn new(repo: Entity<RepoStore>, cx: &mut Context<Self>) -> Self {
        let finished = cx.subscribe(&repo, |this, _, _: &SyncFinished, cx| {
            this.give_up = None;
            if std::mem::take(&mut this.wanted) {
                this.remote_moved(cx);
            }
        });
        // Tests fetch when they say so, never on a clock.
        let timer = (!cfg!(test)).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FIRST).await;
                loop {
                    let Ok(every) = this.update(cx, |this, cx| {
                        this.due(cx);
                        this.every()
                    }) else {
                        return;
                    };
                    cx.background_executor().timer(every).await;
                }
            })
        });
        Self {
            repo,
            push_source_live: false,
            wanted: false,
            give_up: None,
            _timer: timer,
            _finished: finished,
        }
    }

    /// The remote may have moved: fetch now, or as soon as the running
    /// fetch, pull or push ends.
    pub fn remote_moved(&mut self, cx: &mut Context<Self>) {
        if !self.enabled() {
            return;
        }
        let has_remotes = self
            .repo
            .read(cx)
            .info()
            .is_some_and(|info| !info.remotes.is_empty());
        if !has_remotes {
            return;
        }
        let started = self.repo.update(cx, |repo, cx| {
            repo.sync(SyncWrite::Fetch { background: true }, cx)
        });
        if !started {
            self.wanted = true;
            return;
        }
        let repo = self.repo.downgrade();
        self.give_up = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(GIVE_UP).await;
            repo.update(cx, |repo, cx| {
                let stuck = repo
                    .syncing()
                    .is_some_and(|run| run.write == SyncWrite::Fetch { background: true });
                if stuck {
                    repo.cancel_sync(cx);
                }
            })
            .ok();
        }));
    }

    /// A push source (the relay) is, or stopped being, connected for this
    /// repo; the timer slows down while it is.
    #[allow(dead_code, reason = "the relay will call it; until then only tests do")]
    pub fn set_push_source_live(&mut self, live: bool) {
        self.push_source_live = live;
    }

    /// The timer's cadence from settings: off means no timer fetches at
    /// all (an explicit user choice outranks the push-source slowdown).
    fn interval(&self) -> Option<Duration> {
        let minutes = crate::ui::runtime::with(|runtime| runtime.auto_fetch.minutes())?;
        if self.push_source_live {
            Some(EVERY_WITH_PUSH)
        } else {
            Some(Duration::from_secs(u64::from(minutes) * 60))
        }
    }

    /// Whether automatic fetching is on.
    fn enabled(&self) -> bool {
        self.interval().is_some()
    }

    fn every(&self) -> Duration {
        self.interval().unwrap_or(POLL_WHEN_OFF)
    }

    /// The timer fired: fetch, unless the remotes were fetched lately
    /// anyway (by hand, or by a pull), or one is running.
    fn due(&mut self, cx: &mut Context<Self>) {
        if !self.enabled() || self.repo.read(cx).syncing().is_some() {
            return;
        }
        let recent = self.repo.read(cx).last_fetch().is_some_and(|last| {
            last.at
                .elapsed()
                .is_ok_and(|since| since < self.every() / 2)
        });
        if !recent {
            self.remote_moved(cx);
        }
    }
}
