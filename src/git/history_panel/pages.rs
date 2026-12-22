//! Reading the log, a file's history and commits on the background executor,
//! and putting what comes back in the lists.

use std::sync::Arc;

use git::{
    Change, CommitId, CommitSummary, FileHistoryPage, GitError, LogCursor, LogPage, LogQuery,
    RepoInfo, compare, read_commit, read_file_history, read_log,
};
use gpui_kit::component::IndexPath;
use gpui_kit::prelude::*;
use gpui_kit::{App, Result, Window};

use super::{Detail, HistoryPanel, HistoryScope};
use crate::when::unix_now;

/// What a commit did to the file a file history follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileStep {
    /// The file's path at that commit, repo-relative with `/`.
    pub(super) path: String,
    pub(super) change: Change,
}

/// One page of rows: the commits, and in a file history what each did to
/// the file (one step per commit).
#[derive(Debug, Default)]
pub(super) struct Page {
    commits: Vec<CommitSummary>,
    steps: Vec<FileStep>,
    has_more: bool,
    /// Where the log's next page resumes (the file history pages by count).
    next: Option<LogCursor>,
}

impl From<LogPage> for Page {
    fn from(page: LogPage) -> Self {
        Self {
            commits: page.commits,
            steps: Vec::new(),
            has_more: page.has_more,
            next: page.next,
        }
    }
}

impl From<FileHistoryPage> for Page {
    fn from(page: FileHistoryPage) -> Self {
        let (commits, steps) = page
            .entries
            .into_iter()
            .map(|entry| {
                let step = FileStep {
                    path: entry.path,
                    change: entry.change,
                };
                (entry.commit, step)
            })
            .unzip();
        Self {
            commits,
            steps,
            has_more: page.has_more,
            next: page.next,
        }
    }
}

/// Reads a page of the log, or of `file`'s history when given.
pub(super) fn read_page(
    info: &RepoInfo,
    file: Option<&str>,
    query: &LogQuery,
) -> Result<Page, GitError> {
    match file {
        Some(path) => read_file_history(info, path, query.skip, query.limit, query.resume.as_ref())
            .map(Page::from),
        None => read_log(info, query).map(Page::from),
    }
}

impl HistoryPanel {
    /// Reads the log from the top again. `keep` reads as many commits as are
    /// loaded (the repo moved); otherwise one page (a new search or scope).
    pub(super) fn reload(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let info = self.info(cx);
        self.head = info.as_ref().map(|info| info.head.clone());
        self.page_read = None;
        let loaded = self.commits.read(cx).delegate().commits.len();
        let limit = if keep {
            loaded.max(self.page)
        } else {
            self.page
        };
        let (Some(info), Some(file)) = (info, self.target(cx)) else {
            self.log_read = None;
            if matches!(self.scope, HistoryScope::File(_)) && self.info(cx).is_some() {
                self.log_error = Some("This file isn't in the repository.".into());
            }
            self.set_commits(Page::default(), false, window, cx);
            return;
        };
        let query = self.query(0, limit, cx);
        self.cursor = None;
        self.commits
            .update(cx, |list, _| list.delegate_mut().current = file.clone());
        let read = cx.background_spawn(async move { read_page(&info, file.as_deref(), &query) });
        self.log_read = Some(cx.spawn_in(window, async move |this, cx| {
            let page = read.await;
            this.update_in(cx, |this, window, cx| match page {
                Ok(page) => {
                    this.log_error = None;
                    this.set_commits(page, false, window, cx);
                }
                Err(err) => {
                    this.log_error = Some(err.to_string().into());
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Reads the next page; the list asks when it nears its end.
    pub(super) fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(info), Some(file)) = (self.info(cx), self.target(cx)) else {
            return;
        };
        let loaded = self.commits.read(cx).delegate().commits.len();
        let mut query = self.query(loaded, self.page, cx);
        // Taken, not cloned: the page hands back the next one.
        query.resume = self.cursor.take();
        let read = cx.background_spawn(async move { read_page(&info, file.as_deref(), &query) });
        self.page_read = Some(cx.spawn_in(window, async move |this, cx| {
            let page = read.await;
            this.update_in(cx, |this, window, cx| match page {
                Ok(page) => this.set_commits(page, true, window, cx),
                Err(err) => {
                    this.log_error = Some(err.to_string().into());
                    this.commits
                        .update(cx, |list, _| list.delegate_mut().loading = false);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Puts `page` in the list, after what is there when `append`, keeping
    /// the selection on the same commit.
    pub(super) fn set_commits(
        &mut self,
        page: Page,
        append: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (selected, anchor) = (self.selected, self.anchor);
        // A search or a file history skips commits: lines between the
        // ones shown would be made up.
        let show_graph = matches!(self.scope, HistoryScope::Repo)
            && self.search.read(cx).value().trim().is_empty();
        self.cursor = page.next;
        self.commits.update(cx, |list, cx| {
            let rows = list.delegate_mut();
            if append {
                rows.commits.extend(page.commits);
                rows.steps.extend(page.steps);
            } else {
                rows.commits = page.commits;
                rows.steps = page.steps;
            }
            rows.has_more = page.has_more;
            rows.graph = if show_graph {
                git::graph(&rows.commits)
            } else {
                Vec::new()
            };
            // Capped: a history with dozens of lanes open at once would
            // push the subjects out of sight.
            rows.graph_width = rows
                .graph
                .iter()
                .map(|row| row.width)
                .max()
                .unwrap_or(0)
                .min(12);
            rows.loading = false;
            rows.anchor = anchor;
            rows.now = unix_now();
            let ix = selected
                .and_then(|id| rows.commits.iter().position(|commit| commit.id == id))
                .map(IndexPath::new);
            list.set_selected_index(ix, window, cx);
            cx.notify();
        });
        cx.notify();
    }

    /// A click or Enter on commit `id`; with Ctrl, a compare with the
    /// commit selected before.
    pub(super) fn select(
        &mut self,
        id: CommitId,
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (secondary, self.selected) {
            (true, Some(previous)) if previous != id => {
                // Ctrl+click after a compare keeps its first side.
                let anchor = self.anchor.unwrap_or(previous);
                if anchor == id {
                    return self.show_commit(id, window, cx);
                }
                self.anchor = Some(anchor);
                self.selected = Some(id);
                self.commits
                    .update(cx, |list, _| list.delegate_mut().anchor = Some(anchor));
                self.read_compare(anchor, id, window, cx);
            }
            _ => self.show_commit(id, window, cx),
        }
    }

    /// Shows `id`'s detail, whether or not the log lists it (a stash).
    pub fn show_commit(&mut self, id: CommitId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.anchor = None;
        self.commits.update(cx, |list, cx| {
            let rows = list.delegate_mut();
            rows.anchor = None;
            let ix = rows
                .commits
                .iter()
                .position(|commit| commit.id == id)
                .map(IndexPath::new);
            list.set_selected_index(ix, window, cx);
            cx.notify();
        });
        let Some(info) = self.info(cx) else {
            return;
        };
        // Commits don't change: one read before (in any History tab) shows
        // again at once.
        if let Some(detail) = self.repo.read(cx).commit_detail(id) {
            self.detail_read = None;
            self.show_detail(Ok(Detail::Commit(detail)), window, cx);
            return cx.notify();
        }
        self.detail = Detail::Loading;
        let read = cx.background_spawn(async move { read_commit(&info, id) });
        self.detail_read = Some(cx.spawn_in(window, async move |this, cx| {
            let detail = read.await.map(Arc::new);
            this.update_in(cx, |this, window, cx| {
                if let Ok(detail) = &detail {
                    let detail = detail.clone();
                    this.repo
                        .update(cx, |repo, _| repo.keep_commit_detail(detail));
                }
                this.show_detail(detail.map(Detail::Commit), window, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// Shows what changed from the older of `a` and `b` to the newer.
    pub(super) fn read_compare(
        &mut self,
        a: CommitId,
        b: CommitId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(info) = self.info(cx) else {
            return;
        };
        // The list is newest first: the one further down is older.
        let position = |id: CommitId, cx: &App| {
            let rows = self.commits.read(cx).delegate();
            rows.commits.iter().position(|commit| commit.id == id)
        };
        let (from, to) = match (position(a, cx), position(b, cx)) {
            (Some(pa), Some(pb)) if pa < pb => (b, a),
            _ => (a, b),
        };
        self.detail = Detail::Loading;
        let read = cx.background_spawn(async move { compare(&info, from, to) });
        self.detail_read = Some(cx.spawn_in(window, async move |this, cx| {
            let diff = read.await;
            this.update_in(cx, |this, window, cx| {
                let detail = diff.map(|diff| Detail::Compare {
                    from,
                    to,
                    diff: Arc::new(diff),
                });
                this.show_detail(detail, window, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn show_detail(
        &mut self,
        detail: Result<Detail, GitError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let detail = detail.unwrap_or_else(|err| Detail::Note(err.to_string().into()));
        let (mut files, newer) = match &detail {
            Detail::Commit(commit) => (commit.diff.files.clone(), Some(commit.summary.id)),
            Detail::Compare { diff, to, .. } => (diff.files.clone(), Some(*to)),
            _ => (Vec::new(), None),
        };
        // A file history puts its file first, under the name it had then.
        if let Some(path) = newer.and_then(|id| self.step_path(id, cx))
            && let Some(ix) = files.iter().position(|file| file.path == path)
        {
            let file = files.remove(ix);
            files.insert(0, file);
        }
        let first = files.first().cloned();
        let shown_before = match &self.detail {
            Detail::Commit(commit) => Some(commit.summary.id),
            _ => None,
        };
        let same =
            shown_before.is_some() && shown_before == newer && matches!(detail, Detail::Commit(_));
        self.files.update(cx, |list, cx| {
            list.delegate_mut().files = files;
            list.set_selected_index(None, window, cx);
            cx.notify();
        });
        self.detail = detail;
        if same {
            // The same commit read again (the refs moved): keep its cards.
            return cx.notify();
        }
        // Another commit: its own cards, the first one open.
        self.show_all_files = false;
        self.cards.clear();
        self.card_reads.clear();
        self.files_scroll
            .set_offset(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(0.)));
        if let Some(first) = first {
            self.open_card(&first, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_all_branches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.all_branches = !self.all_branches;
        self.reload(false, window, cx);
    }
}
