//! The History tab: the commit log on the left, the selected commit's detail
//! on the right.
//!
//! The log is newest first and loads 50 commits at a time as the list
//! nears its end (gpui-component's virtualized `List` asks for more). A
//! search box narrows it (message, author, commit id) and a toggle widens it
//! from the current branch to every branch. Selecting a commit reads its
//! detail; Ctrl+click on a second one compares the two. A changed file opens
//! its diff in a diff tab, between the commit and its first parent or
//! between the two compared commits.
//!
//! A History tab can also follow one file ([`HistoryScope::File`]): the
//! commits that changed it, through its renames, each row saying what the
//! commit did to it and the name it had then. That tab has no search box or
//! branch toggle, and the file's own row comes first in a commit's detail.
//!
//! Git is read on the background executor, through the `git` crate, from the
//! store's [`RepoInfo`]. The log reads again when refs or `HEAD` move, as
//! many commits as were loaded, keeping the selection.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::tab::{TabKind, TabPanel};
use git::{
    CommitDetail, CommitId, Head, LogCursor, LogFilter, LogQuery, LogStart, RepoInfo, TreeDiff,
};
use gpui_kit::AnyElement;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::list::{ListEvent, ListState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription,
    Task, Window,
};
use projects::state::relative_path;

use crate::git::diff_panel::DiffTarget;
use crate::git::history_panel::commit_list::Commits;
use crate::git::history_panel::file_list::Files;
use crate::git::repo_store::{RepoChanged, RepoStore};
use crate::tab::TabActivated;
use crate::when::unix_now;

mod actions;
mod commit_list;
mod file_cards;
mod file_list;
mod graph;
mod pages;
#[cfg(test)]
mod testing;
pub(crate) mod view;

/// Commits read per page.
const PAGE: usize = 50;
/// How long the search box waits after the last key before searching.
const SEARCH_DELAY: Duration = Duration::from_millis(200);

/// What a History tab follows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HistoryScope {
    /// The whole log.
    Repo,
    /// One file, as the open folder spells its path, through its renames.
    File(PathBuf),
}

/// What the tab asks the workspace to do.
#[derive(Debug, Clone, PartialEq)]
pub enum HistoryEvent {
    OpenDiff(DiffTarget),
    /// Open the interactive rebase of the commits after this one.
    Rebase(CommitId),
}

// The commit list ------------------------------------------------------------

// The changed files ----------------------------------------------------------

// The tab --------------------------------------------------------------------

/// What the detail side shows.
#[derive(Clone)]
enum Detail {
    /// Nothing selected yet.
    Empty,
    Loading,
    Note(SharedString),
    Commit(Arc<CommitDetail>),
    Compare {
        from: CommitId,
        to: CommitId,
        diff: Arc<TreeDiff>,
    },
}

pub struct HistoryPanel {
    root: PathBuf,
    repo: Entity<RepoStore>,
    scope: HistoryScope,
    search: Entity<InputState>,
    /// Every branch and tag, rather than only `HEAD`.
    all_branches: bool,
    /// Commits per page (smaller in tests).
    page: usize,
    commits: Entity<ListState<Commits>>,
    files: Entity<ListState<Files>>,
    /// The commit the detail is about, or the newer side of a compare.
    selected: Option<CommitId>,
    /// The other side of a compare.
    anchor: Option<CommitId>,
    detail: Detail,
    /// The file cards and which are open, and the reads still running.
    cards: crate::ui::DiffCards,
    /// Past the card cap, the detail shows every file instead of the first
    /// [`file_cards::MAX_CARDS`] when the user asks for the rest.
    show_all_files: bool,
    card_reads: HashMap<String, Task<()>>,
    /// The detail's file cards scroll together.
    files_scroll: ScrollHandle,
    /// Why the log couldn't be read, if it couldn't.
    log_error: Option<SharedString>,
    /// Where the next page of the log resumes, so it doesn't walk the loaded
    /// pages again. `None` falls back to skipping them.
    cursor: Option<LogCursor>,
    /// `HEAD` when the log was last read, to read it again when it moves.
    head: Option<Head>,
    /// The repo top as the open folder spells it, for the worktree folder it
    /// was worked out from.
    base: Option<(PathBuf, PathBuf)>,
    focus: FocusHandle,
    /// The newest log read, page read, detail read and pending search.
    /// Replacing one drops the older.
    log_read: Option<Task<()>>,
    page_read: Option<Task<()>>,
    detail_read: Option<Task<()>>,
    search_wait: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for HistoryPanel {}
impl EventEmitter<TabActivated> for HistoryPanel {}
impl EventEmitter<HistoryEvent> for HistoryPanel {}

impl Focusable for HistoryPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl HistoryPanel {
    pub fn new(
        root: PathBuf,
        repo: Entity<RepoStore>,
        scope: HistoryScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panel = cx.entity().downgrade();
        let commits = cx.new(|cx| {
            let rows = Commits {
                commits: Vec::new(),
                steps: Vec::new(),
                current: None,
                has_more: false,
                graph: Vec::new(),
                graph_width: 0,
                loading: false,
                secondary: false,
                anchor: None,
                panel,
                now: unix_now(),
            };
            ListState::new(rows, window, cx)
        });
        let files = cx.new(|cx| ListState::new(Files { files: Vec::new() }, window, cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search commits"));
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.subscribe_in(
                &repo,
                window,
                |this, repo, changed: &RepoChanged, window, cx| {
                    let head = repo.read(cx).info().map(|info| info.head.clone());
                    if changed.refs || head != this.head {
                        this.reload(true, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &commits,
                window,
                |this, list, event: &ListEvent, window, cx| {
                    if let ListEvent::Confirm(ix) = event {
                        let delegate = list.read(cx).delegate();
                        let secondary = delegate.secondary;
                        if let Some(id) = delegate.commits.get(ix.row).map(|commit| commit.id) {
                            this.select(id, secondary, window, cx);
                        }
                    }
                },
            ),
            cx.subscribe(&files, |this, _, event: &ListEvent, cx| {
                if let ListEvent::Confirm(ix) = event {
                    this.open_file(ix.row, cx);
                }
            }),
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::Change = event {
                        this.search_wait = Some(cx.spawn_in(window, async move |this, cx| {
                            cx.background_executor().timer(SEARCH_DELAY).await;
                            this.update_in(cx, |this, window, cx| this.reload(false, window, cx))
                                .ok();
                        }));
                    }
                },
            ),
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
        ];
        let mut this = Self {
            root,
            repo,
            scope,
            search,
            all_branches: false,
            page: PAGE,
            commits,
            files,
            selected: None,
            anchor: None,
            detail: Detail::Empty,
            cards: crate::ui::DiffCards::default(),
            show_all_files: false,
            card_reads: HashMap::new(),
            files_scroll: ScrollHandle::new(),
            log_error: None,
            cursor: None,
            head: None,
            base: None,
            focus,
            log_read: None,
            page_read: None,
            detail_read: None,
            search_wait: None,
            _subscriptions: subscriptions,
        };
        this.reload(false, window, cx);
        this
    }

    /// The log's query: where it starts and what the search box asks for.
    fn query(&self, skip: usize, limit: usize, cx: &App) -> LogQuery {
        let text = self.search.read(cx).value().trim().to_owned();
        LogQuery {
            start: if self.all_branches {
                LogStart::AllRefs
            } else {
                LogStart::Head
            },
            filter: LogFilter {
                query: (!text.is_empty()).then_some(text),
                ..LogFilter::default()
            },
            skip,
            limit,
            resume: None,
        }
    }

    fn info(&self, cx: &App) -> Option<Arc<RepoInfo>> {
        self.repo.read(cx).info().cloned()
    }

    /// The store it reads, which says which repo it is the log of.
    pub fn repo(&self) -> &Entity<RepoStore> {
        &self.repo
    }

    pub fn scope(&self) -> &HistoryScope {
        &self.scope
    }

    /// In a file history, the file's path in the repo, with `/`.
    fn file_path(&mut self, cx: &App) -> Option<String> {
        let HistoryScope::File(path) = &self.scope else {
            return None;
        };
        let path = path.clone();
        let base = self.base(cx)?;
        let parts: Vec<String> = path
            .strip_prefix(&base)
            .ok()?
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        Some(parts.join("/"))
    }

    /// What to read: `Some(None)` for the log, `Some(Some(path))` for a
    /// file's history, `None` for a file outside the repo.
    fn target(&mut self, cx: &App) -> Option<Option<String>> {
        match self.scope {
            HistoryScope::Repo => Some(None),
            HistoryScope::File(_) => self.file_path(cx).map(Some),
        }
    }

    // Rendering ----------------------------------------------------------
}

impl BasePanel for HistoryPanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "history"
    }

    /// A file history saves its file's path relative to its repo.
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        if let HistoryScope::File(path) = &self.scope {
            let path = relative_path(&self.root, path);
            state.info = PanelInfo::panel(serde_json::json!({ "path": path, "repo": self.root }));
        }
        state
    }
}

impl TabPanel for HistoryPanel {
    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        let icon = crate::tab::tab_icon(gpui_kit::assets::IconName::GitCommitHorizontal);
        let label = match self.scope() {
            HistoryScope::Repo => "History".to_owned(),
            HistoryScope::File(path) => {
                let name = path.file_name().map(|name| name.to_string_lossy());
                format!("{} · History", name.unwrap_or_default())
            }
        };
        (label.into(), icon.into_any_element())
    }

    fn tab_kind(&self) -> Option<TabKind> {
        Some(TabKind::History)
    }
}
