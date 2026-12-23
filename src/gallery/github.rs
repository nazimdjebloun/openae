//! The GitHub sidebar beside its tabs, all real, over a made-up repo
//! (`github::sample`), then the states that repo can't be in at once: what
//! shows while something is read, when a read fails, and the branch cards.

use forge::{PrState, PullRequest, RunConclusion, RunStatus};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, AnyView, Context, Div, Entity, Subscription, Window, div, px};

use super::{exhibit, group_label};
use crate::github::compose_panel::{ComposeKind, ComposePanel};
use crate::github::dispatch_panel::DispatchPanel;
use crate::github::forge_store::ForgeStore;
use crate::github::issue_panel::IssuePanel;
use crate::github::panel::{GitHubPanel, GitHubPanelEvent, missing_pull_card, pull_card, run_card};
use crate::github::pr_panel::{PullRequestEvent, PullRequestPanel};
use crate::github::repo_panel::RepoPanel;
use crate::github::run_panel::{RunEvent, RunPanel};
use crate::github::sample;
use crate::github::widgets::{placeholder, skeleton_cards, skeleton_comments, skeleton_list};
use crate::ui::glyph::Glyph;
use crate::ui::{Button, color, radius, space};

/// The sidebar's width in the app, and the heights the samples get.
const SIDEBAR: f32 = 280.;
const HEIGHT: f32 = 820.;
const STATE_HEIGHT: f32 = 300.;

/// What the sidebar opened, in place of the workspace's tabs.
enum Open {
    Pull(u64),
    Run(u64),
    Issue(u64),
    Compose(ComposeKind),
    Dispatch,
    Repository,
}

pub(super) struct GitHub {
    store: Entity<ForgeStore>,
    panel: Entity<GitHubPanel>,
    tab: AnyView,
    /// Keeps the tab's own links going where they would in the app.
    _tab_events: Option<Subscription>,
    _panel_events: Subscription,
}

impl GitHub {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.new(ForgeStore::sample);
        let panel = cx.new(|cx| GitHubPanel::new(store.clone(), cx));
        panel.update(cx, |panel, cx| panel.set_visible(true, cx));
        let panel_events = cx.subscribe_in(&panel, window, |this, _, event, window, cx| {
            let open = match event {
                GitHubPanelEvent::OpenPullRequest(number) => Open::Pull(*number),
                GitHubPanelEvent::OpenIssue(number) => Open::Issue(*number),
                GitHubPanelEvent::OpenRun(id) => Open::Run(*id),
                GitHubPanelEvent::NewIssue => Open::Compose(ComposeKind::Issue),
                GitHubPanelEvent::NewPullRequest(head) => {
                    Open::Compose(ComposeKind::PullRequest { head: head.clone() })
                }
                GitHubPanelEvent::RunWorkflow => Open::Dispatch,
                GitHubPanelEvent::OpenRepository => Open::Repository,
                GitHubPanelEvent::HeaderChanged => return,
            };
            this.open(open, window, cx);
        });
        let (tab, tab_events) = Self::tab(&store, Open::Pull(sample::PULL), window, cx);
        Self {
            store,
            panel,
            tab,
            _tab_events: tab_events,
            _panel_events: panel_events,
        }
    }

    fn open(&mut self, open: Open, window: &mut Window, cx: &mut Context<Self>) {
        (self.tab, self._tab_events) = Self::tab(&self.store, open, window, cx);
        cx.notify();
    }

    fn tab(
        store: &Entity<ForgeStore>,
        open: Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyView, Option<Subscription>) {
        let store = store.clone();
        match open {
            Open::Pull(number) => {
                let tab = cx.new(|cx| PullRequestPanel::new(store, number, window, cx));
                let events = cx.subscribe_in(&tab, window, |this, _, event, window, cx| {
                    if let PullRequestEvent::OpenRun(id) = event {
                        this.open(Open::Run(*id), window, cx);
                    }
                });
                (tab.into(), Some(events))
            }
            Open::Run(id) => {
                let tab = cx.new(|cx| RunPanel::new(store, id, window, cx));
                let events = cx.subscribe_in(&tab, window, |this, _, event, window, cx| {
                    if let RunEvent::OpenPullRequest(number) = event {
                        this.open(Open::Pull(*number), window, cx);
                    }
                });
                (tab.into(), Some(events))
            }
            Open::Issue(number) => (
                cx.new(|cx| IssuePanel::new(store, number, window, cx))
                    .into(),
                None,
            ),
            Open::Compose(kind) => (
                cx.new(|cx| ComposePanel::new(store, kind, None, window, cx))
                    .into(),
                None,
            ),
            Open::Dispatch => (
                cx.new(|cx| DispatchPanel::new(store, window, cx)).into(),
                None,
            ),
            Open::Repository => (cx.new(|cx| RepoPanel::new(store, window, cx)).into(), None),
        }
    }

    /// The sample branch's pull request, for the cards.
    fn pull(&self, cx: &Context<Self>) -> Option<PullRequest> {
        let pulls = self.store.read(cx).pulls().value()?;
        pulls
            .iter()
            .find(|pull| pull.number == sample::PULL)
            .cloned()
    }

    fn branch_cards(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let mut cards = Vec::new();
        if let Some(pull) = self.pull(cx) {
            let checks = store.checks(&pull.head_sha);
            let merged = PullRequest {
                state: PrState::Merged,
                ..pull.clone()
            };
            cards.push(pull_card(sample::BRANCH, &pull, checks, false, |_, _| {}));
            cards.push(pull_card(sample::BRANCH, &merged, None, false, |_, _| {}));
        }
        cards.push(missing_pull_card(sample::BRANCH, |_, _| {}));
        if let Some(run) = store.runs().value().and_then(|runs| runs.first()).cloned() {
            let mut going = run.clone();
            going.status = RunStatus::InProgress;
            going.conclusion = None;
            let mut passed = run.clone();
            passed.conclusion = Some(RunConclusion::Success);
            for run in [run, going, passed] {
                cards.push(run_card(sample::BRANCH, &run, false, |_, _| {}));
            }
        }
        cards
    }
}

fn frame() -> Div {
    v_flex()
        .h_full()
        .rounded(radius::LG)
        .border_1()
        .border_color(color::border_subtle())
        .bg(color::panel())
        .overflow_hidden()
}

/// One state in its own small frame, under its name.
fn state(label: &'static str, content: AnyElement) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(space::s2())
        .child(group_label(label))
        .child(
            div()
                .w_full()
                .h(px(STATE_HEIGHT))
                .child(frame().w_full().child(content)),
        )
}

impl Render for GitHub {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failed = placeholder(
            Glyph::Error,
            "Couldn't read pull requests",
            Some("couldn't reach GitHub: the connection timed out".into()),
            Some(
                Button::new("gallery-github-retry")
                    .label("Try again")
                    .small()
                    .into_any_element(),
            ),
        );
        let padded = |content| div().p(space::s4()).child(content).into_any_element();
        let live = h_flex()
            .w_full()
            .h(px(HEIGHT))
            .gap(space::s3())
            .child(
                frame()
                    .w(px(SIDEBAR))
                    .flex_shrink_0()
                    .child(self.panel.clone()),
            )
            .child(frame().flex_1().min_w_0().child(self.tab.clone()));
        let reading = h_flex()
            .w_full()
            .gap(space::s3())
            .child(
                state("Reading a list", skeleton_list(6))
                    .flex_none()
                    .w(px(SIDEBAR)),
            )
            .child(state("Reading jobs or files", padded(skeleton_cards(4))))
            .child(state(
                "Reading a conversation",
                padded(skeleton_comments(2)),
            ));
        let cards = h_flex()
            .w_full()
            .gap(space::s3())
            .items_start()
            .child(
                v_flex()
                    .w(px(SIDEBAR))
                    .flex_shrink_0()
                    .gap(space::s2())
                    .child(group_label("Branch cards"))
                    .children(self.branch_cards(cx)),
            )
            .child(state("A read failed", failed));
        v_flex()
            .w_full()
            .gap(space::s4())
            .child(exhibit("Sidebar and tabs", live))
            .child(exhibit("While something is read", reading))
            .child(exhibit("Branch cards and a failure", cards))
    }
}
