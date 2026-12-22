//! A pull request in a tab: a sticky header with its state and branches,
//! and tabs under it — the files it changes first, as cards that open the
//! same diff view the working tree's tabs use, then the conversation, the
//! commits (each opening its own detail, with the files it changed as
//! cards) and the checks. It reads GitHub when opened and again whenever
//! the list shows the pull request changed, keeping what it shows
//! meanwhile. The list's copy of the pull request shows at once, every
//! read goes out together, and each lands into its own section, so a
//! section shows what it has as soon as it has it instead of waiting for
//! the slowest call.
//!
//! The layout saves only which pull request the tab shows; everything in it is
//! read fresh.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

mod cards;
mod discussion;
mod patch;
mod review;
#[cfg(test)]
mod tests;
mod view;
mod writes;

use forge::{
    CheckRun, CheckSummary, Comment, Forge, ForgeCommit, MergeMethod, PrCommit, PrFile, PrState,
    PullRequest, RemoteRepo, Review, ReviewComment, ReviewThread,
};

use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::input::{InputEvent, TextareaState};

use crate::tab::TabPanel;
use gpui_kit::AnyElement;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription,
    Task, Window, px,
};

use super::forge_store::{ForgeChanged, ForgeStore};
use super::panel::{Need, explain, pr_icon};
use super::tools::{self, Host, Tools};
use super::widgets::{Folds, placeholder, width_of};
use super::write::{self, Writes};
use crate::git::repo_store::WriteFinished;
use crate::tab::TabActivated;
use crate::ui::glyph::Glyph;
use crate::ui::{self, Button, DiffCards};

pub(crate) use discussion::{markdown, review_face, section_title};
use patch::parse_patch;

/// Cards drawn at most; a larger pull request says how many more there are.
const MAX_CARDS: usize = 300;

/// What a pull request tab asks the workspace to do.
#[derive(Debug, Clone)]
#[allow(
    clippy::enum_variant_names,
    reason = "each one asks for something to be opened"
)]
pub enum PullRequestEvent {
    /// Open the local copy of a changed file.
    OpenFile(PathBuf),
    /// Open a CI run's tab.
    OpenRun(u64),
    /// Open a changed file's diff as a tab.
    OpenDiffTab(Arc<super::pr_file_diff::PrDiffSource>),
    /// Open a changed file's diff in a pane split right of this one.
    OpenDiffSide(Arc<super::pr_file_diff::PrDiffSource>),
}

/// Everything read for the tab. Each part is its own request: they go out
/// together and land separately, so each section shows what it has as soon
/// as it has it instead of waiting for the slowest call.
#[derive(Clone)]
pub(super) enum Part<T> {
    /// Still being read.
    Waiting,
    /// What the host answered.
    Ready(T),
    /// Why there is nothing to show.
    Failed(SharedString),
}

impl<T> Part<T> {
    /// The part's value, once it landed.
    pub(super) fn value(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }

    /// Why the part has nothing, when its read failed.
    pub(super) fn failed_note(&self) -> Option<&SharedString> {
        match self {
            Self::Failed(note) => Some(note),
            _ => None,
        }
    }
}

/// Everything read for the tab. The header's pull request comes from the
/// list at once; the parts land separately as their reads answer.
#[derive(Clone)]
struct Read {
    pull: PullRequest,
    files: Part<Vec<PrFile>>,
    comments: Part<Vec<Comment>>,
    reviews: Part<Vec<Review>>,
    review_comments: Part<Vec<ReviewComment>>,
    commits: Part<Vec<PrCommit>>,
    checks: Part<CheckSummary>,
    /// Each check on the head commit.
    check_runs: Part<Vec<CheckRun>>,
    /// The diff-line threads, with whether each is resolved. A nicety from
    /// GraphQL: they land late, without a note when they fail.
    threads: Vec<ReviewThread>,
    /// A closed pull request's head branch is gone from GitHub.
    head_gone: bool,
    /// The pull request itself has been read in full: the merge state and
    /// the description are current, not the list's copy.
    pull_landed: bool,
}

/// The tab's first read, from the list's copy of the pull request: the
/// header is real, every part is still being read.
fn seeded_read(pull: PullRequest) -> Read {
    Read {
        pull,
        files: Part::Waiting,
        comments: Part::Waiting,
        reviews: Part::Waiting,
        review_comments: Part::Waiting,
        commits: Part::Waiting,
        checks: Part::Waiting,
        check_runs: Part::Waiting,
        threads: Vec::new(),
        head_gone: false,
        pull_landed: false,
    }
}

/// The body tab the panel shows under its header. Files changed leads:
/// it is what a pull request is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PrTab {
    Files,
    Conversation,
    Commits,
    Checks,
}

pub struct PullRequestPanel {
    store: Entity<ForgeStore>,
    number: u64,
    read: Option<Read>,
    error: Option<SharedString>,
    /// There was no sign-in to read with: read once there is.
    waiting: bool,
    /// How many of the tab's reads are still out.
    pending: usize,
    /// Asked to read again while reads were going: read once more after
    /// they land, rather than cancel them (polls can ask faster than a
    /// read finishes).
    read_again: bool,
    /// The body tab under the header.
    tab: PrTab,
    /// The files tab's cards and which are open, and the patch each was
    /// built from, to tell a stale one after a read.
    cards: DiffCards,
    patches: HashMap<String, Option<String>>,
    /// The commit detail's cards.
    commit_cards: DiffCards,
    /// The files' cards scroll together.
    files_scroll: ScrollHandle,
    /// The commit detail's cards scroll together.
    commit_scroll: ScrollHandle,
    /// The conversation timeline's scroll.
    conversation_scroll: ScrollHandle,
    /// The commit the detail shows.
    selected_commit: Option<String>,
    /// The commit detail's read.
    commit_detail: Part<Arc<ForgeCommit>>,
    /// The checks' scroll.
    checks_scroll: ScrollHandle,
    /// There is room for the details beside the conversation.
    wide: bool,
    /// The reply box under the conversation.
    reply: Entity<TextareaState>,
    /// How Merge merges.
    merge_method: MergeMethod,
    writes: Writes,
    tools: Tools,
    /// The diff line(s) picked for a comment.
    line_draft: Option<review::LineDraft>,
    line_box: Entity<TextareaState>,
    /// The thread being replied to, by its first comment.
    thread_reply: Option<u64>,
    thread_box: Entity<TextareaState>,
    /// Resolved threads shown open, by their first comment.
    threads: Folds<u64>,
    /// The account may comment on lines (signed in).
    can_comment: bool,
    focus: FocusHandle,
    /// Reads again while GitHub is still working out the merge state.
    recheck: Option<Task<()>>,
    rechecks: u32,
    _subscriptions: Vec<Subscription>,
}

/// Reads again this long after GitHub said the merge state is unknown, up to
/// [`RECHECKS`] times.
const RECHECK_AFTER: std::time::Duration = std::time::Duration::from_secs(3);
const RECHECKS: u32 = 3;

impl Host for PullRequestPanel {
    fn forge_store(&self) -> &Entity<ForgeStore> {
        &self.store
    }

    fn tab_writes(this: &mut Self) -> &mut Writes {
        &mut this.writes
    }

    fn writing(&self, busy: &str) -> bool {
        self.writes.doing(busy)
    }

    fn tools(&self) -> &Tools {
        &self.tools
    }

    fn tools_mut(&mut self) -> &mut Tools {
        &mut self.tools
    }

    fn item_number(&self) -> u64 {
        self.number
    }

    fn need(&self) -> Need {
        Need::PullRequests
    }

    fn reread(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        write::again_soon(cx, Self::refresh);
    }
}

impl EventEmitter<PanelEvent> for PullRequestPanel {}
impl EventEmitter<TabActivated> for PullRequestPanel {}
impl EventEmitter<PullRequestEvent> for PullRequestPanel {}

impl Focusable for PullRequestPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for PullRequestPanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "github-pull-request"
    }

    fn dump(&self, cx: &App) -> PanelState {
        let number = Some(self.number);
        self.store.read(cx).saved_tab(self.panel_name(), number, cx)
    }
}

impl PullRequestPanel {
    pub fn new(
        store: Entity<ForgeStore>,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let reply = write::reply_state("Leave a comment (Markdown)", window, cx);
        let line_box = write::reply_state("Comment on the line (Markdown)", window, cx);
        let thread_box = write::reply_state("Reply (Markdown)", window, cx);
        let repo_store = store.read(cx).repo_store().clone();
        let typed =
            |_: &mut Self, _: Entity<TextareaState>, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            };
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            cx.subscribe(&reply, typed),
            cx.subscribe(&line_box, typed),
            cx.subscribe(&thread_box, typed),
            cx.subscribe(
                &repo_store,
                |this: &mut Self, _, finished: &WriteFinished, cx| {
                    this.checkout_finished(finished, cx);
                },
            ),
            cx.subscribe(&store, |this: &mut Self, store, _: &ForgeChanged, cx| {
                if this.waiting {
                    this.refresh(cx);
                    return;
                }
                // The list says it changed since the read: read again.
                let listed = store.read(cx).pulls().value().and_then(|pulls| {
                    pulls
                        .iter()
                        .find(|pull| pull.number == this.number)
                        .map(|pull| pull.updated_at)
                });
                let shown = this.read.as_ref().map(|read| read.pull.updated_at);
                if let (Some(listed), Some(shown)) = (listed, shown)
                    && listed > shown
                {
                    this.refresh(cx);
                }
            }),
        ];
        let seeded = store
            .read(cx)
            .pulls()
            .value()
            .and_then(|pulls| pulls.iter().find(|pull| pull.number == number).cloned())
            .map(seeded_read);
        let mut this = Self {
            store,
            number,
            read: seeded,
            error: None,
            waiting: false,
            pending: 0,
            read_again: false,
            tab: PrTab::Files,
            cards: DiffCards::default(),
            patches: HashMap::new(),
            commit_cards: DiffCards::default(),
            files_scroll: ScrollHandle::new(),
            commit_scroll: ScrollHandle::new(),
            conversation_scroll: ScrollHandle::new(),
            selected_commit: None,
            commit_detail: Part::Waiting,
            checks_scroll: ScrollHandle::new(),
            wide: true,
            reply,
            merge_method: MergeMethod::default(),
            writes: Writes::default(),
            tools: Tools::new(window, cx),
            line_draft: None,
            line_box,
            thread_reply: None,
            thread_box,
            threads: Folds::default(),
            can_comment: false,
            focus,
            recheck: None,
            rechecks: 0,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    pub fn store(&self) -> &Entity<ForgeStore> {
        &self.store
    }

    /// The tab's label.
    pub fn title(&self) -> SharedString {
        match &self.read {
            Some(read) => format!("#{} {}", self.number, read.pull.title).into(),
            None => format!("Pull request #{}", self.number).into(),
        }
    }

    /// Reads the pull request, its files, comments and checks.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let client = self.store.read(cx).client(cx);
        self.waiting = client.is_err();
        let (repo, forge) = match client {
            Ok(client) => client,
            Err(note) => {
                self.error = Some(note);
                cx.notify();
                return;
            }
        };
        let number = self.number;
        if self.pending > 0 {
            self.read_again = true;
            return;
        }
        if self.read.is_none() {
            self.read = self
                .store
                .read(cx)
                .pulls()
                .value()
                .and_then(|pulls| {
                    pulls
                        .iter()
                        .find(|pull| pull.number == self.number)
                        .cloned()
                })
                .map(seeded_read);
        }
        // Opened from somewhere other than the list: the pull request
        // itself first, since every part lands in it.
        if self.read.is_none() {
            self.pending = 1;
            self.error = None;
            self.read_part(
                cx,
                forge,
                repo,
                move |forge, repo| forge.pull_request(repo, number),
                |this, answer, cx| match answer {
                    Ok(pull) => {
                        this.read = Some(seeded_read(pull));
                        this.refresh(cx);
                    }
                    Err(message) => this.error = Some(message),
                },
            );
            cx.notify();
            return;
        }
        // Each part is its own request, run on its own: they land one by
        // one, and each section shows what it has as soon as it has it
        // instead of when the slowest call comes back.
        self.pending = 7;
        self.error = None;
        self.read_part(
            cx,
            forge.clone(),
            repo.clone(),
            move |forge, repo| {
                forge.pull_request(repo, number).map(|pull| {
                    // Checks are a nicety: a failure leaves them out.
                    let (checks, check_runs, head_gone) = std::thread::scope(|inner| {
                        let checks = inner.spawn(|| forge.checks(repo, &pull.head_sha).ok());
                        let runs = inner
                            .spawn(|| forge.check_runs(repo, &pull.head_sha).unwrap_or_default());
                        let gone = inner.spawn(|| {
                            pull.state != PrState::Open
                                && !pull.head.contains(':')
                                && !forge.branch_exists(repo, &pull.head_branch).unwrap_or(true)
                        });
                        (
                            checks.join().unwrap_or_default(),
                            runs.join().unwrap_or_default(),
                            gone.join().unwrap_or(false),
                        )
                    });
                    (pull, checks, check_runs, head_gone)
                })
            },
            |this, answer, cx| {
                if let Some(read) = this.read.as_mut() {
                    read.head_gone = false;
                    match answer {
                        Ok((pull, checks, check_runs, head_gone)) => {
                            read.pull = pull;
                            read.checks = checks.map_or(
                                Part::Failed("Checks couldn't be read".into()),
                                Part::Ready,
                            );
                            read.check_runs = Part::Ready(check_runs);
                            read.head_gone = head_gone;
                            read.pull_landed = true;
                        }
                        Err(message) => {
                            // Without the pull request itself the tab is
                            // stuck: say so above everything.
                            this.error = Some(message.clone());
                            read.checks = Part::Failed("Checks couldn't be read".into());
                            read.check_runs = Part::Failed(message);
                        }
                    }
                }
                cx.notify();
            },
        );
        self.read_part(
            cx,
            forge.clone(),
            repo.clone(),
            move |forge, repo| forge.pull_request_files(repo, number),
            |this, answer, cx| {
                if let Some(read) = this.read.as_mut() {
                    read.files = match answer {
                        Ok(files) => Part::Ready(files),
                        Err(message) => Part::Failed(message),
                    };
                }
                this.reconcile_files(cx);
                cx.notify();
            },
        );
        self.read_part(
            cx,
            forge.clone(),
            repo.clone(),
            move |forge, repo| forge.comments(repo, number),
            |this, answer, cx| {
                if let Some(read) = this.read.as_mut() {
                    read.comments = match answer {
                        Ok(comments) => Part::Ready(comments),
                        Err(message) => Part::Failed(message),
                    };
                }
                cx.notify();
            },
        );
        self.read_part(
            cx,
            forge.clone(),
            repo.clone(),
            move |forge, repo| forge.reviews(repo, number),
            |this, answer, cx| {
                if let Some(read) = this.read.as_mut() {
                    read.reviews = match answer {
                        Ok(reviews) => Part::Ready(reviews),
                        Err(message) => Part::Failed(message),
                    };
                }
                cx.notify();
            },
        );
        self.read_part(
            cx,
            forge.clone(),
            repo.clone(),
            move |forge, repo| forge.review_comments(repo, number),
            |this, answer, cx| {
                if let Some(read) = this.read.as_mut() {
                    read.review_comments = match answer {
                        Ok(review_comments) => Part::Ready(review_comments),
                        Err(message) => Part::Failed(message),
                    };
                }
                cx.notify();
            },
        );
        self.read_part(
            cx,
            forge.clone(),
            repo.clone(),
            move |forge, repo| forge.pull_request_commits(repo, number),
            |this, answer, cx| {
                if let Some(read) = this.read.as_mut() {
                    read.commits = match answer {
                        Ok(commits) => Part::Ready(commits),
                        Err(message) => Part::Failed(message),
                    };
                }
                cx.notify();
            },
        );
        // Resolved-or-not comes from GraphQL; without it threads show
        // without Resolve. A nicety: it lands late, without a note.
        self.read_part(
            cx,
            forge,
            repo,
            move |forge, repo| Ok(forge.review_threads(repo, number).unwrap_or_default()),
            |this, answer, cx| {
                if let Some(read) = this.read.as_mut()
                    && let Ok(threads) = answer
                {
                    read.threads = threads;
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Sends one part's read out, and lands its answer into the read when
    /// it comes back. A failure lands as the part's note; the rest of the
    /// tab carries on.
    fn read_part<T, F, L>(
        &mut self,
        cx: &mut Context<Self>,
        forge: Arc<dyn Forge>,
        repo: RemoteRepo,
        read: F,
        land: L,
    ) where
        T: Send + 'static,
        F: FnOnce(&dyn Forge, &RemoteRepo) -> Result<T, forge::ForgeError> + Send + 'static,
        L: Fn(&mut Self, Result<T, SharedString>, &mut Context<Self>) + 'static,
    {
        cx.spawn(async move |this, cx| {
            let answer = smol::unblock(move || read(&*forge, &repo))
                .await
                .map_err(|error| SharedString::from(explain(&error, Need::PullRequests)));
            this.update(cx, |this, cx| {
                this.read_landed(cx);
                land(this, answer, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// One read landed: fewer are out, and when the last one has, an
    /// asked-for read goes out, and GitHub's half-worked-out merge state
    /// may ask for another.
    fn read_landed(&mut self, cx: &mut Context<Self>) {
        self.pending = self.pending.saturating_sub(1);
        if self.pending > 0 {
            return;
        }
        if std::mem::take(&mut self.read_again) {
            self.refresh(cx);
            return;
        }
        // GitHub works the merge state out after it's asked: ask again
        // shortly, a few times at most.
        let unknown = self.read.as_ref().is_some_and(|read| {
            read.pull.state == PrState::Open
                && read
                    .pull
                    .merge_state
                    .as_deref()
                    .is_none_or(|state| state == "unknown")
        });
        if unknown && self.rechecks < RECHECKS {
            self.rechecks += 1;
            self.recheck = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RECHECK_AFTER).await;
                this.update(cx, |this, cx| this.refresh(cx)).ok();
            }));
        } else if !unknown {
            self.rechecks = 0;
        }
        tools::load_choices(self, cx);
    }
}

impl Render for PullRequestPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.can_comment = self.store.read(cx).login(cx).is_some();
        // Measured before anything is read too, so what stands in for the
        // page takes the shape the page will.
        let view = cx.weak_entity();
        let room = width_of(move |width, window, cx| {
            let wide = width >= px(tools::WIDE);
            view.update(cx, |this, cx| {
                if this.wide != wide {
                    this.wide = wide;
                    cx.notify();
                    window.request_animation_frame();
                }
            })
            .ok();
        });
        let Some(read) = self.read.clone() else {
            // Opened from somewhere other than the list: nothing is known
            // of it yet.
            let body = match self.error.clone() {
                Some(error) => placeholder(
                    Glyph::Error,
                    format!("Couldn't read pull request #{}", self.number),
                    Some(error),
                    Some(
                        Button::new("pr-retry")
                            .label("Try again")
                            .retry()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                            .into_any_element(),
                    ),
                ),
                None => self.skeleton(),
            };
            return v_flex()
                .relative()
                .size_full()
                .track_focus(&self.focus)
                .child(room)
                .child(body)
                .into_any_element();
        };
        // Landing on the Commits tab opens its first commit, the top of the
        // list, to be read in order.
        if self.tab == PrTab::Commits
            && self.selected_commit.is_none()
            && let Part::Ready(commits) = &read.commits
            && let Some(first) = commits.first()
        {
            let sha = first.sha.clone();
            self.select_commit(&sha, window, cx);
        }
        // The header and the tab bar stay put; each body tab arranges its
        // own scrolling, so data arriving never moves the title or tabs.
        let strip = write::strip(self, Self::tab_writes, window, cx);
        let body = match self.tab {
            PrTab::Files => self.files(&read, window, cx),
            PrTab::Conversation => self.conversation(&read, window, cx),
            PrTab::Commits => self.commits(&read, window, cx),
            PrTab::Checks => self.checks(&read, cx),
        };
        v_flex()
            .id("pr-panel")
            .relative()
            .size_full()
            .min_w_0()
            .track_focus(&self.focus)
            .child(room)
            .child(self.header(&read, cx))
            .child(strip)
            .child(self.tab_bar(&read, cx))
            .children(self.error.clone().map(ui::note_line))
            .child(
                v_flex()
                    .id("pr-body")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(body),
            )
            .into_any_element()
    }
}

impl TabPanel for PullRequestPanel {
    fn unsaved(&self, cx: &App) -> Option<SharedString> {
        let written = write::has_text(&self.reply, cx)
            || write::has_text(&self.line_box, cx)
            || write::has_text(&self.thread_box, cx)
            || self.tools.has_draft(cx);
        written.then(|| "What you've written here hasn't been sent. It will be lost.".into())
    }

    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        let icon = crate::tab::tab_icon(gpui_kit::assets::IconName::GitPullRequest);
        let icon = match &self.read {
            Some(read) => {
                let (state, tint) = pr_icon(&read.pull);
                crate::tab::tab_icon(state).text_color(tint)
            }
            None => icon,
        };
        (self.title(), icon.into_any_element())
    }
}
