//! History tab management.

use std::path::{Path, PathBuf};

use git::CommitId;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window};

use crate::editor::file_panel::FilePanel;
use crate::editor::file_view::FileView;
use crate::git::diff_panel::{DiffPanel, DiffSource, DiffTarget};
use crate::git::history_panel::{HistoryEvent, HistoryPanel, HistoryScope};
use crate::git::merge_panel::MergePanel;
use crate::git::rebase_panel::RebasePanel;
use crate::git::repo_store::RepoStore;
use crate::tab::TabKind;

use super::Workspace;

impl Workspace {
    /// Turns to the History tab, wherever it is, or opens one in the active
    /// pane. With `commit`, that commit is selected and shown.
    pub(super) fn open_history(
        &mut self,
        commit: Option<CommitId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_history_tab(HistoryScope::Repo, commit, window, cx);
    }

    /// Turns to `path`'s file history tab, or opens one in the active pane.
    pub(super) fn open_file_history(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = HistoryScope::File(path.to_path_buf());
        self.open_history_tab(scope, None, window, cx);
    }

    /// Turns to the History tab for `scope`, or opens one.
    pub(super) fn open_history_tab(
        &mut self,
        scope: HistoryScope,
        commit: Option<CommitId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (_, repo) = self.history_repo(&scope);
        let existing = self
            .find_tab(cx, |history: &HistoryPanel| {
                *history.scope() == scope && *history.repo() == repo
            })
            .and_then(|id| {
                let panel = self.panel(id, cx)?;
                let history = panel.as_any().downcast_ref::<Entity<HistoryPanel>>()?;
                Some((id, history.clone()))
            });
        let history = match existing {
            Some((panel, history)) => {
                self.activate(panel, window, cx);
                history
            }
            None => {
                let history = self.history_panel(scope, window, cx);
                self.open_tab(history.clone(), window, cx);
                history
            }
        };
        if let Some(commit) = commit {
            history.update(cx, |history, cx| history.show_commit(commit, window, cx));
        }
    }

    /// The folder and the repo of a history tab for `scope`: a repo log is
    /// the selected repo's, a file's is its own repo's.
    pub(super) fn history_repo(&self, scope: &HistoryScope) -> (PathBuf, Entity<RepoStore>) {
        let slot = match scope {
            HistoryScope::File(path) => self.repo_slot(path),
            HistoryScope::Repo => self.selected_repo(),
        };
        (slot.root.clone(), slot.store.clone())
    }

    /// A new History tab for `scope`.
    pub(super) fn history_panel(
        &mut self,
        scope: HistoryScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<HistoryPanel> {
        let (root, repo) = self.history_repo(&scope);
        let history = cx.new(|cx| HistoryPanel::new(root, repo, scope, window, cx));
        self.watch_history(&history, window, cx);
        history
    }

    /// Turns to the interactive rebase onto `base` in `repo`, or opens one.
    pub(super) fn open_rebase(
        &mut self,
        repo: Entity<RepoStore>,
        base: CommitId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.turn_to(window, cx, |rebase: &RebasePanel| {
            rebase.base() == base && *rebase.repo() == repo
        }) {
            return;
        }
        let panel = cx.new(|cx| RebasePanel::new(repo, base, window, cx));
        self.watch_panel(&panel, cx);
        self.open_tab(panel, window, cx);
    }

    /// Turns to `path`'s merge editor, or opens one.
    pub(super) fn open_merge(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let slot = self.repo_slot(path);
        let (root, repo) = (slot.root.clone(), slot.store.clone());
        if self.turn_to(window, cx, |merge: &MergePanel| merge.path() == path) {
            return;
        }
        let path = path.to_path_buf();
        let panel = cx.new(|cx| MergePanel::new(repo, root, path, window, cx));
        self.watch_panel(&panel, cx);
        self.open_tab(panel, window, cx);
    }

    /// The file the active pane's file or diff tab shows.
    pub(super) fn active_file_path(&self, cx: &App) -> Option<PathBuf> {
        match self.active_kind(cx)? {
            TabKind::File(id) | TabKind::Diff(id, _) => self.document_path(id, cx),
            _ => None,
        }
    }

    /// The active pane's file tab's view, if it shows one.
    pub(super) fn active_file_view(&self, cx: &App) -> Option<Entity<FileView>> {
        Some(self.active_file(cx)?.read(cx).view().clone())
    }

    /// The file tab the active pane shows, if it shows one.
    pub(super) fn active_file(&self, cx: &App) -> Option<Entity<FilePanel>> {
        let shown = self.active_pane(cx)?.displayed()?;
        let panel = self.panel(shown, cx)?;
        panel.as_any().downcast_ref::<Entity<FilePanel>>().cloned()
    }

    /// Opens a diff tab for the active file tab's file and focuses it.
    pub(super) fn open_diff_for_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(TabKind::File(id)) = self.active_kind(cx) else {
            return;
        };
        let Some(path) = self.document_path(id, cx) else {
            return;
        };
        let slot = self.repo_slot(&path);
        let store = slot.store.read(cx);
        if store.info().is_none() {
            let message = if store.last_read().is_none() {
                "Git is still reading this folder. Try again in a moment."
            } else {
                "This folder isn't in a Git repository, so it has no diff."
            };
            window.push_notification(Notification::warning(message).autohide(true), cx);
            return;
        }
        self.open_diff(DiffTarget::new(path, DiffSource::Head), window, cx);
        self.focus_active(window, cx);
    }

    /// The active pane's displayed tab, if it is a diff.
    pub(super) fn active_diff(&self, cx: &App) -> Option<Entity<DiffPanel>> {
        let panel = self
            .active_pane(cx)
            .and_then(|pane| pane.displayed())
            .and_then(|panel| self.panel(panel, cx))?;
        panel.as_any().downcast_ref::<Entity<DiffPanel>>().cloned()
    }

    /// Tracks a History tab: which pane is active, and the diffs it opens.
    pub(super) fn watch_history(
        &mut self,
        history: &Entity<HistoryPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.watch_panel(history, cx);
        cx.subscribe_in(
            history,
            window,
            |this, history, event: &HistoryEvent, window, cx| match event {
                HistoryEvent::OpenDiff(target) => {
                    this.open_diff(target.clone(), window, cx);
                    // The new tab covers the file list that had focus.
                    this.focus_active(window, cx);
                }
                HistoryEvent::Rebase(base) => {
                    let repo = history.read(cx).repo().clone();
                    this.open_rebase(repo, *base, window, cx);
                }
            },
        )
        .detach();
    }
}
