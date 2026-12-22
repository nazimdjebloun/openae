//! Blame for a file tab: which commit last changed each line of the text on
//! show.
//!
//! The slow part, `HEAD`'s blame of the file, is read on the background
//! executor once per `HEAD` commit, through [`RepoStore::head_blame`], so
//! tabs showing the same file share one read. Mapping it onto the text on
//! show is cheap and redone whenever the text changes (task 05's timing). A
//! file that isn't in `HEAD`, or isn't in a repo, has no blame.
//!
//! Nothing is read until the blame is wanted ([`LineBlame::activate`]): a
//! tab with the inline blame off, or not on screen yet, costs no git work.

use std::path::PathBuf;
use std::sync::Arc;

use git::git_status::repo_base;
use git::{Blame, CommitId, HeadBlame, RepoInfo};
use gpui_kit::prelude::*;
use gpui_kit::{Entity, EventEmitter, Subscription, Task};

use crate::git::repo_store::{BlameRead, RepoChanged, RepoStore};

/// The blame changed: lines may name other commits now.
pub struct BlameChanged;

/// Where one line came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineOrigin {
    /// Committed: the commit that last changed it.
    Commit {
        id: CommitId,
        author: String,
        /// When the commit was made, as Unix seconds.
        seconds: i64,
        subject: String,
    },
    /// Changed since `HEAD`.
    Uncommitted,
}

pub struct LineBlame {
    /// The file, as the open folder spells it.
    path: PathBuf,
    root: PathBuf,
    repo: Entity<RepoStore>,
    /// The `HEAD` commit last read, and its blame of the file: `None` when
    /// the file isn't in it.
    head: Option<(CommitId, Option<Arc<HeadBlame>>)>,
    /// The commit being read, so a second request for it waits on the first.
    reading: Option<CommitId>,
    text: Option<Arc<str>>,
    blame: Option<Arc<Blame>>,
    head_read: Option<Task<()>>,
    mapping: Option<Task<()>>,
    /// The blame is wanted: reads run and follow `HEAD`.
    active: bool,
    /// Waiting for the blame on show to be worked out.
    waiters: Vec<smol::channel::Sender<()>>,
    _repo_events: Subscription,
}

impl EventEmitter<BlameChanged> for LineBlame {}

impl LineBlame {
    pub fn new(
        path: PathBuf,
        root: PathBuf,
        repo: Entity<RepoStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let repo_events = cx.subscribe(&repo, |this, _, changed: &RepoChanged, cx| {
            if changed.status && this.active {
                this.read_head(cx);
            }
        });
        Self {
            path,
            root,
            repo,
            head: None,
            reading: None,
            text: None,
            blame: None,
            head_read: None,
            mapping: None,
            active: false,
            waiters: Vec::new(),
            _repo_events: repo_events,
        }
    }

    /// Starts reading the blame, if it hasn't yet, and keeps it following
    /// `HEAD` from now on.
    pub fn activate(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            self.active = true;
            self.read_head(cx);
        }
    }

    /// Resolves once the blame on show is worked out (activating it if
    /// needed): right away if it already is.
    pub fn settled(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.activate(cx);
        if self.is_settled() {
            return Task::ready(());
        }
        let (done, wait) = smol::channel::bounded(1);
        self.waiters.push(done);
        // A closed channel (the tab went) counts as settled too.
        cx.background_spawn(async move {
            wait.recv().await.ok();
        })
    }

    /// Nothing is being read or mapped, and the text has arrived.
    fn is_settled(&self) -> bool {
        self.active
            && self.reading.is_none()
            && self.mapping.is_none()
            // Mapping waits on the text only when there is a blame to map.
            && (self.text.is_some()
                || self.head.as_ref().is_none_or(|(_, blame)| blame.is_none()))
    }

    fn wake_waiters(&mut self) {
        if self.is_settled() {
            for waiter in self.waiters.drain(..) {
                waiter.try_send(()).ok();
            }
        }
    }

    /// The text on show changed (or first arrived).
    pub fn set_text(&mut self, text: Arc<str>, cx: &mut Context<Self>) {
        if self.text.as_deref() == Some(&*text) {
            return;
        }
        self.text = Some(text);
        if self.active {
            self.map_onto_text(cx);
        }
    }

    /// Where line `row` (0-based) of the text on show came from, once known.
    pub fn line(&self, row: usize) -> Option<LineOrigin> {
        let blame = self.blame.as_ref()?;
        let hunk = blame.at(row)?;
        Some(match blame.commit_of(hunk).zip(hunk.commit) {
            Some((commit, id)) => LineOrigin::Commit {
                id,
                author: commit.author.name.clone(),
                seconds: commit.author.seconds,
                subject: commit.subject.clone(),
            },
            None => LineOrigin::Uncommitted,
        })
    }

    /// The file's path in the repo, with `/`.
    fn repo_path(&self, info: &RepoInfo) -> Option<String> {
        let workdir = info.workdir.as_deref()?;
        let base = repo_base(workdir, &self.root);
        let relative = self.path.strip_prefix(&base).ok()?;
        let parts: Vec<String> = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        (!parts.is_empty()).then(|| parts.join("/"))
    }

    /// Reads `HEAD`'s blame again if `HEAD` moved since the last read.
    fn read_head(&mut self, cx: &mut Context<Self>) {
        let info = self.repo.read(cx).info().cloned();
        let target = info.as_ref().and_then(|info| {
            let head = info.head.commit()?;
            Some((head, self.repo_path(info)?))
        });
        let Some((head, path)) = target else {
            // No repo, no commits, or a file outside the work tree.
            self.head = None;
            self.reading = None;
            self.head_read = None;
            return self.set_blame(None, cx);
        };
        let known = self.head.as_ref().map(|(id, _)| *id);
        if known == Some(head) || self.reading == Some(head) {
            return;
        }
        let read: Option<(CommitId, BlameRead)> =
            self.repo.update(cx, |repo, cx| repo.head_blame(&path, cx));
        let Some((head, read)) = read else {
            return;
        };
        self.reading = Some(head);
        self.head_read = Some(cx.spawn(async move |this, cx| {
            let blame = read.await;
            this.update(cx, |this, cx| {
                this.reading = None;
                this.head = Some((head, blame));
                this.map_onto_text(cx);
            })
            .ok();
        }));
    }

    /// Maps `HEAD`'s blame onto the text on show.
    fn map_onto_text(&mut self, cx: &mut Context<Self>) {
        let head = self.head.as_ref().and_then(|(_, blame)| blame.clone());
        let (Some(head), Some(text)) = (head, self.text.clone()) else {
            self.mapping = None;
            return self.set_blame(None, cx);
        };
        let map = cx.background_spawn(async move { head.onto(text.as_bytes()) });
        self.mapping = Some(cx.spawn(async move |this, cx| {
            let blame = map.await;
            this.update(cx, |this, cx| {
                this.mapping = None;
                this.set_blame(Some(Arc::new(blame)), cx);
            })
            .ok();
        }));
    }

    fn set_blame(&mut self, blame: Option<Arc<Blame>>, cx: &mut Context<Self>) {
        if self.blame.is_some() || blame.is_some() {
            self.blame = blame;
            cx.emit(BlameChanged);
        }
        self.wake_waiters();
    }
}
