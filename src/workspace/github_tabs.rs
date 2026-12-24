//! GitHub tabs: one per pull request, issue, CI run, form and repo, turned
//! to when already open. The `watch_*` functions follow a tab the same way
//! whether it was just opened or came back with the saved layout.

use std::sync::Arc;

use gpui_kit::component::Placement;
use gpui_kit::component::dock::BasePanelView;
use gpui_kit::prelude::*;
use gpui_kit::{Entity, Window};

use super::Workspace;
use crate::agent_tools::PullDraft;
use crate::git::diff_panel::DiffPrefsChanged;
use crate::github::compose_panel::{ComposeEvent, ComposeKind, ComposePanel};
use crate::github::dispatch_panel::DispatchPanel;
use crate::github::forge_store::ForgeStore;
use crate::github::issue_panel::IssuePanel;
use crate::github::pr_file_diff::{PrDiffSource, PrFileDiffPanel};
use crate::github::pr_panel::{PullRequestEvent, PullRequestPanel};
use crate::github::repo_panel::RepoPanel;
use crate::github::run_panel::{RunEvent, RunPanel};

impl Workspace {
    /// Turns to pull request `number`'s tab, or opens one.
    pub(super) fn open_pull_request(
        &mut self,
        store: &Entity<ForgeStore>,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.turn_to(window, cx, |pull: &PullRequestPanel| {
            pull.number() == number && pull.store() == store
        }) {
            return;
        }
        let panel = self.pull_request_panel(store, number, window, cx);
        self.open_tab(panel, window, cx);
    }

    /// A new tab for pull request `number`.
    pub(super) fn pull_request_panel(
        &mut self,
        store: &Entity<ForgeStore>,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PullRequestPanel> {
        let panel = cx.new(|cx| PullRequestPanel::new(store.clone(), number, window, cx));
        self.watch_pull_request(&panel, window, cx);
        panel
    }

    /// Tracks a pull request's tab, and opens what it asks for.
    pub(super) fn watch_pull_request(
        &mut self,
        panel: &Entity<PullRequestPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.watch_panel(panel, cx);
        let store = panel.read(cx).store().clone();
        cx.subscribe_in(
            panel,
            window,
            move |this, _, event: &PullRequestEvent, window, cx| match event {
                PullRequestEvent::OpenFile(path) => this.open_file(path, window, cx),
                PullRequestEvent::OpenRun(id) => this.open_run(&store, *id, window, cx),
                PullRequestEvent::OpenDiffTab(source) => {
                    this.open_pr_diff(source.clone(), false, window, cx);
                }
                PullRequestEvent::OpenDiffSide(source) => {
                    this.open_pr_diff(source.clone(), true, window, cx);
                }
            },
        )
        .detach();
    }

    /// Turns to a pull request file's diff tab, or opens one. With `split`,
    /// it lands in a new pane right of the active one instead.
    pub(super) fn open_pr_diff(
        &mut self,
        source: Arc<PrDiffSource>,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.turn_to(window, cx, |diff: &PrFileDiffPanel| {
            diff.source().same_tab(&source)
        }) {
            return;
        }
        let prefs = self.diff_prefs;
        let panel = cx.new(|cx| PrFileDiffPanel::new(source, prefs, window, cx));
        self.watch_panel(&panel, cx);
        cx.subscribe(&panel, |this, _, changed: &DiffPrefsChanged, cx| {
            this.diff_prefs = changed.0;
            this.schedule_save(cx);
        })
        .detach();
        let panel: Arc<dyn BasePanelView> = Arc::new(panel);
        let id = panel.panel_id(cx);
        let pane = self.active_pane(cx);
        self.add_panel(panel, pane.as_ref().map(|pane| pane.node), window, cx);
        if split && let Some(pane) = pane {
            self.dock.update(cx, |dock, cx| {
                dock.split_at(pane.node, id, Placement::Right, window, cx);
            });
            self.activate(id, window, cx);
        }
        self.focus_active(window, cx);
    }

    /// Turns to issue `number`'s tab, or opens one.
    pub(super) fn open_issue(
        &mut self,
        store: &Entity<ForgeStore>,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.turn_to(window, cx, |issue: &IssuePanel| {
            issue.number() == number && issue.store() == store
        }) {
            return;
        }
        let panel = self.issue_panel(store, number, window, cx);
        self.open_tab(panel, window, cx);
    }

    /// A new tab for issue `number`.
    pub(super) fn issue_panel(
        &mut self,
        store: &Entity<ForgeStore>,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<IssuePanel> {
        let panel = cx.new(|cx| IssuePanel::new(store.clone(), number, window, cx));
        self.watch_panel(&panel, cx);
        panel
    }

    /// Turns to CI run `id`'s tab, or opens one.
    pub(super) fn open_run(
        &mut self,
        store: &Entity<ForgeStore>,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.turn_to(window, cx, |run: &RunPanel| {
            run.id() == id && run.store() == store
        }) {
            return;
        }
        let panel = self.run_panel(store, id, window, cx);
        self.open_tab(panel, window, cx);
    }

    /// A new tab for CI run `id`.
    pub(super) fn run_panel(
        &mut self,
        store: &Entity<ForgeStore>,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<RunPanel> {
        let panel = cx.new(|cx| RunPanel::new(store.clone(), id, window, cx));
        self.watch_run(&panel, window, cx);
        panel
    }

    /// Tracks a CI run's tab, and opens what it asks for.
    pub(super) fn watch_run(
        &mut self,
        panel: &Entity<RunPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.watch_panel(panel, cx);
        let store = panel.read(cx).store().clone();
        cx.subscribe_in(
            panel,
            window,
            move |this, _, event: &RunEvent, window, cx| match event {
                RunEvent::OpenPullRequest(number) => {
                    this.open_pull_request(&store, *number, window, cx);
                }
                RunEvent::OpenFile(path, line) => this.open_file_at(path, *line, window, cx),
                RunEvent::OpenFileSplit(path, line) => {
                    this.open_file_split(path, *line, window, cx);
                }
            },
        )
        .detach();
    }

    /// Turns to the repo overview's tab, or opens one.
    pub(super) fn open_overview(
        &mut self,
        store: &Entity<ForgeStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.turn_to(window, cx, |repo: &RepoPanel| repo.store() == store) {
            return;
        }
        let panel = cx.new(|cx| RepoPanel::new(store.clone(), window, cx));
        self.watch_panel(&panel, cx);
        self.open_tab(panel, window, cx);
    }

    /// Turns to the Run workflow form, or opens one.
    pub(super) fn open_dispatch(
        &mut self,
        store: &Entity<ForgeStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.turn_to(window, cx, |form: &DispatchPanel| form.store() == store) {
            return;
        }
        let panel = cx.new(|cx| DispatchPanel::new(store.clone(), window, cx));
        self.watch_panel(&panel, cx);
        self.open_tab(panel, window, cx);
    }

    /// Turns to the form for `kind`, or opens one.
    pub(super) fn open_compose(
        &mut self,
        store: &Entity<ForgeStore>,
        kind: ComposeKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.turn_to(window, cx, |form: &ComposePanel| {
            form.store() == store && *form.kind() == kind
        }) {
            return;
        }
        let panel = self.compose_panel(store, kind, None, window, cx);
        self.open_tab(panel, window, cx);
    }

    /// A new tab with the form for `kind`, filled in from `draft`.
    pub(super) fn compose_panel(
        &mut self,
        store: &Entity<ForgeStore>,
        kind: ComposeKind,
        draft: Option<&PullDraft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ComposePanel> {
        let store = store.clone();
        let panel = cx.new(|cx| ComposePanel::new(store.clone(), kind, draft, window, cx));
        self.watch_panel(&panel, cx);
        cx.subscribe_in(
            &panel,
            window,
            move |this, form, event: &ComposeEvent, window, cx| {
                // Sent from another folder than the one on show by now.
                if this.let_go_of_kept(form.entity_id().into(), cx) {
                    return;
                }
                match event {
                    ComposeEvent::CreatedIssue(number) => {
                        this.open_issue(&store, *number, window, cx);
                    }
                    ComposeEvent::CreatedPull(number) => {
                        this.open_pull_request(&store, *number, window, cx);
                    }
                    ComposeEvent::Cancel => {}
                }
                // The form is done with: nothing in it is lost.
                this.remove_panel(form.entity_id().into(), window, cx);
                cx.notify();
            },
        )
        .detach();
        panel
    }
}
