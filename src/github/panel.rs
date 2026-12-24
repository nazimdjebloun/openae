//! The sidebar's GitHub panel: signing in, then the repo's pull requests,
//! issues, CI runs and the account's inbox, each a list that updates on its
//! own (see [`ForgeStore`]). Each opens in a tab. The checked-out branch's
//! own pull request, or its newest run, sits on a card above its list.
//!
//! Every repo of the workspace has its own panel over its own store, like
//! Source Control.

mod branch;
mod lists;
mod rows;
mod sign_in;

use forge::{CheckState, SourceStatus, WorkflowRun};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Point,
    SharedString, Subscription, Window, div,
};

use super::account::{AccountChanged, Connection, GitHubAccount, LiveStatus};
use super::forge_store::{ForgeChanged, ForgeStore};
use super::widgets::{
    TAB_ICON, TabItem, merged_tint, placeholder, skeleton_list, tab_bar, trouble, verdict,
};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::{self, ActionMenu, color, count_pill, size, space};

pub(crate) use branch::{missing_pull_card, pull_card, run_card};
pub(crate) use rows::{
    Need, checks_words, explain, explain_write, issue_icon, pr_icon, since, since_short,
};
pub(crate) use sign_in::ask_for_token;

/// Which list the panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubTab {
    PullRequests,
    Issues,
    Actions,
    Inbox,
}

impl GitHubTab {
    /// In the order the panel shows them.
    pub const ALL: [Self; 4] = [Self::PullRequests, Self::Issues, Self::Actions, Self::Inbox];

    fn label(self) -> &'static str {
        match self {
            Self::PullRequests => "Pulls",
            Self::Issues => "Issues",
            Self::Actions => "CI",
            Self::Inbox => "Inbox",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::PullRequests => "github-tab-pulls",
            Self::Issues => "github-tab-issues",
            Self::Actions => "github-tab-actions",
            Self::Inbox => "github-tab-inbox",
        }
    }
}

/// Which runs the CI list keeps: every run, or those standing one way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum CiTab {
    #[default]
    All,
    Failed,
    Success,
    Pending,
}

impl CiTab {
    const ALL: [Self; 4] = [Self::All, Self::Failed, Self::Success, Self::Pending];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Failed => "Failed",
            Self::Success => "Passed",
            Self::Pending => "Running",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::All => "github-run-all",
            Self::Failed => "github-run-failed",
            Self::Success => "github-run-success",
            Self::Pending => "github-run-pending",
        }
    }
}

/// The newest CI run on the checked-out branch: its id, where it stands,
/// and its name in words for a tooltip.
#[derive(Debug, Clone)]
pub struct BranchCi {
    pub id: u64,
    pub state: CheckState,
    pub words: String,
}

/// What the panel asks the workspace to open.
#[derive(Debug, Clone)]
pub enum GitHubPanelEvent {
    OpenPullRequest(u64),
    OpenIssue(u64),
    /// A CI run, by id.
    OpenRun(u64),
    /// The form for a new issue.
    NewIssue,
    /// The form for starting a workflow by hand.
    RunWorkflow,
    /// The repository overview tab.
    OpenRepository,
    /// The form for a pull request from the checked-out branch.
    NewPullRequest(String),
    /// Something the sidebar header shows changed: the list on show, the
    /// counts, or the sign-in.
    HeaderChanged,
}

/// Which list item is currently open in a tab, for its persistent highlight.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenedItem {
    Pull(u64),
    Issue(u64),
    Run(u64),
}

pub struct GitHubPanel {
    store: Entity<ForgeStore>,
    account: Entity<GitHubAccount>,
    tab: GitHubTab,
    /// The item last opened from a list, highlighted in its row.
    opened: Option<OpenedItem>,
    /// Lists keep only what involves the signed-in account.
    mine: bool,
    /// The CI list's All / Failed / Passed / Running filter.
    ci_tab: CiTab,
    /// The row under the pointer, whose time gives way to buttons.
    hovered: Option<SharedString>,
    /// A row's menu, where it was opened, and what closes it.
    menu: Option<(Point<Pixels>, Entity<ActionMenu>, Subscription)>,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<GitHubPanelEvent> for GitHubPanel {}

impl Focusable for GitHubPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl GitHubPanel {
    pub fn new(store: Entity<ForgeStore>, cx: &mut Context<Self>) -> Self {
        let account = store.read(cx).account().clone();
        let subscriptions = [
            cx.subscribe(&store, |_, _, _: &ForgeChanged, cx| {
                cx.emit(GitHubPanelEvent::HeaderChanged);
                cx.notify();
            }),
            cx.subscribe(&account, |_, _, _: &AccountChanged, cx| {
                cx.emit(GitHubPanelEvent::HeaderChanged);
                cx.notify();
            }),
        ];
        Self {
            store,
            account,
            tab: GitHubTab::PullRequests,
            opened: None,
            mine: false,
            ci_tab: CiTab::All,
            hovered: None,
            menu: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// The panel came on show or went: the store polls faster while shown.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.store
            .update(cx, |store, cx| store.set_visible(visible, cx));
    }

    /// The list on show.
    pub fn tab(&self) -> GitHubTab {
        self.tab
    }

    /// The signed-in login, when connected.
    fn login(&self, cx: &App) -> Option<String> {
        self.account.read(cx).login().map(str::to_owned)
    }

    /// There is a sign-in to read with, checked or not.
    fn can_read(&self, cx: &App) -> bool {
        self.account.read(cx).forge().is_some()
    }

    /// The sidebar header's actions: the repository's own page, reading
    /// everything again, and live updates.
    pub fn header_actions(this: &Entity<Self>, cx: &mut App) -> Option<AnyElement> {
        let panel = this.read(cx);
        if !panel.can_read(cx) {
            return None;
        }
        let store = panel.store.read(cx);
        let loading = store.pulls().loading() || store.issues().loading() || store.runs().loading();
        let slow = store.slow();
        let repo_panel = this.downgrade();
        let refresh = if loading && !slow {
            // The button's place, so nothing beside it moves.
            div()
                .size(size::icon_button())
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(
                    "github-refreshing",
                    Glyph::Spin,
                    13.,
                    color::text_tertiary(),
                ))
                .into_any_element()
        } else {
            let (store, account) = (panel.store.downgrade(), panel.account.downgrade());
            ui::icon_button(
                "github-refresh",
                Lucide::RefreshCw,
                if slow {
                    "GitHub is slow to answer. Try again".to_owned()
                } else {
                    format!("Refresh · updated {}", since(panel.read_at(cx)))
                },
            )
            .on_click(move |_, _, cx| {
                store.update(cx, |store, cx| store.restart(cx)).ok();
                account
                    .update(cx, |account, cx| account.read_inbox(cx))
                    .ok();
            })
            .into_any_element()
        };
        Some(
            h_flex()
                .items_center()
                .gap(space::s1())
                .child(
                    ui::icon_button("github-repo", Lucide::Globe, "Repository overview").on_click(
                        move |_, _, cx| {
                            repo_panel
                                .update(cx, |_, cx| cx.emit(GitHubPanelEvent::OpenRepository))
                                .ok();
                        },
                    ),
                )
                .child(refresh)
                .children(panel.live_button(cx))
                .into_any_element(),
        )
    }

    /// When the list on show was last read.
    fn read_at(&self, cx: &App) -> Option<std::time::SystemTime> {
        let store = self.store.read(cx);
        match self.tab {
            GitHubTab::PullRequests => store.pulls().read_at(),
            GitHubTab::Issues => store.issues().read_at(),
            GitHubTab::Actions => store.runs().read_at(),
            GitHubTab::Inbox => self.account.read(cx).inbox_read_at(),
        }
    }

    pub fn select_tab(&mut self, tab: GitHubTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.hovered = None;
        cx.emit(GitHubPanelEvent::HeaderChanged);
        if tab == GitHubTab::Inbox {
            // Switching back to a fresh inbox needs no network request; the
            // account's own poll and the refresh button keep it current.
            let fresh = self.account.read(cx).inbox_read_at().is_some_and(|at| {
                at.elapsed()
                    .is_ok_and(|since| since < std::time::Duration::from_secs(30))
            });
            if !fresh {
                self.account
                    .update(cx, |account, cx| account.read_inbox(cx));
            }
        }
        cx.notify();
    }

    /// This panel's store, for opening what its lists point at.
    pub fn forge_store(&self) -> Entity<ForgeStore> {
        self.store.clone()
    }

    /// The newest run on the checked-out branch, for the quieter places
    /// that only have room for a dot: the title bar's branch, the rail.
    pub fn branch_ci(&self, cx: &App) -> Option<BranchCi> {
        let run = self.branch_run(cx)?;
        Some(BranchCi {
            id: run.id,
            state: run.check_state(),
            words: format!(
                "{} #{} · {} · {}",
                run.name,
                run.number,
                super::run_panel::status_words(run.status, run.conclusion),
                since(run.updated_at)
            ),
        })
    }

    /// The newest run on the checked-out branch.
    fn branch_run<'a>(&self, cx: &'a App) -> Option<&'a WorkflowRun> {
        let store = self.store.read(cx);
        let branch = store.current_branch(cx)?;
        store
            .runs()
            .value()?
            .iter()
            .filter(|run| run.branch.as_ref() == Some(&branch))
            .max_by_key(|run| run.updated_at)
    }

    /// Opens the menu `build` fills, at `at`. Focus goes back to where it
    /// was when it closes.
    fn open_menu(
        &mut self,
        at: Point<Pixels>,
        build: impl FnOnce(ActionMenu) -> ActionMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = window.focused(cx);
        let menu = cx.new(|cx| build(ActionMenu::new(cx)));
        menu.focus_handle(cx).focus(window, cx);
        let closed = cx.subscribe_in(
            &menu,
            window,
            move |this, _, _: &DismissEvent, window, cx| {
                this.menu = None;
                if let Some(before) = &before {
                    before.focus(window, cx);
                }
                cx.notify();
            },
        );
        self.menu = Some((at, menu, closed));
        cx.notify();
    }

    // Rendering ---------------------------------------------------------------

    /// Live updates through the relay: on, off, and how the connection is
    /// doing. Hidden when this build has no relay.
    fn live_button(&self, cx: &App) -> Option<AnyElement> {
        let status = self.account.read(cx).live_status();
        let (tooltip, on) = match &status {
            LiveStatus::Unavailable => return None,
            LiveStatus::Off { note: Some(note) } => (
                format!("Live updates are off: {note} · click to turn on"),
                false,
            ),
            LiveStatus::Off { note: None } => (
                "Turn on live updates (changes on GitHub show at once instead of every minute)"
                    .to_owned(),
                false,
            ),
            LiveStatus::SigningIn => (
                "Live updates: finish signing in in the browser · click to stop".to_owned(),
                true,
            ),
            LiveStatus::On(SourceStatus::Live) => {
                ("Live updates are on · click to turn off".to_owned(), true)
            }
            LiveStatus::On(SourceStatus::Connecting) => (
                "Live updates: connecting… · click to turn off".to_owned(),
                true,
            ),
            LiveStatus::On(SourceStatus::Retrying { .. }) => (
                "Live updates: reconnecting, polling meanwhile · click to turn off".to_owned(),
                true,
            ),
            LiveStatus::On(SourceStatus::SignInNeeded) => (
                "Live updates need signing in again · click to turn off".to_owned(),
                true,
            ),
            LiveStatus::On(SourceStatus::Stopped { reason }) => (
                format!("Live updates stopped: {reason} · click to turn off"),
                true,
            ),
        };
        let account = self.account.downgrade();
        Some(
            ui::icon_button("github-live", Lucide::Radio, tooltip)
                .selected(status == LiveStatus::On(SourceStatus::Live))
                .on_click(move |_, _, cx| {
                    account
                        .update(cx, |account, cx| {
                            if on {
                                account.turn_off_live(cx);
                            } else {
                                account.turn_on_live(cx);
                            }
                        })
                        .ok();
                })
                .into_any_element(),
        )
    }

    /// The four lists' tabs, each in its own color. CI's is how the branch's
    /// newest run stands, so a failure shows from any list; the inbox says
    /// how much is unread.
    fn tabs(&self, cx: &Context<Self>) -> AnyElement {
        let run = self
            .branch_run(cx)
            .map(|run| verdict(run.status, run.conclusion));
        let unread = self
            .account
            .read(cx)
            .inbox()
            .map_or(0, |inbox| inbox.iter().filter(|note| note.unread).count());
        let unread = (unread > 0).then(|| count_pill(unread, color::info()).into_any_element());
        let mut unread = unread;
        let items = GitHubTab::ALL
            .into_iter()
            .map(|tab| {
                let item = |icon, tint| TabItem::new(tab.id(), tab.label(), icon, tint);
                match tab {
                    GitHubTab::PullRequests => item(Lucide::GitPullRequest, merged_tint()),
                    GitHubTab::Issues => item(Lucide::CircleDot, color::success()),
                    GitHubTab::Actions => match &run {
                        Some(run) => {
                            item(Lucide::Play, run.tint).mark(run.mark("github-tab-ci", TAB_ICON))
                        }
                        None => item(Lucide::Play, color::warning()),
                    },
                    GitHubTab::Inbox => item(Lucide::Inbox, color::info()).trailing(unread.take()),
                }
            })
            .collect();
        let selected = GitHubTab::ALL
            .iter()
            .position(|tab| *tab == self.tab)
            .unwrap_or(0);
        let panel = cx.weak_entity();
        tab_bar(items, selected, true, move |ix, _, cx| {
            panel
                .update(cx, |panel, cx| panel.select_tab(GitHubTab::ALL[ix], cx))
                .ok();
        })
        .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.store.read(cx).remote().is_none() {
            return placeholder(
                Glyph::Search,
                "No GitHub remote",
                Some(
                    "Add a remote that points at github.com to see its pull requests and CI."
                        .into(),
                ),
                None,
            );
        }
        let list = match self.tab {
            GitHubTab::PullRequests => self.pull_list(cx),
            GitHubTab::Issues => self.issue_list(cx),
            GitHubTab::Actions => self.run_list(cx),
            GitHubTab::Inbox => self.inbox_list(cx),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(self.tabs(cx))
            .child(list)
            .into_any_element()
    }
}

impl Render for GitHubPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.account.read(cx).connection().clone() {
            // The saved sign-in is read with while GitHub is asked about it.
            Connection::Validating if self.can_read(cx) => self.body(cx),
            Connection::Loading | Connection::Validating | Connection::Starting => v_flex()
                .flex_1()
                .min_h_0()
                .pt(space::s2())
                .child(skeleton_list(7))
                .into_any_element(),
            Connection::SignedOut { note } => self.signed_out(note, cx),
            // The sidebar has no room for the reason: the log has it.
            Connection::Offline { .. } if self.store.read(cx).has_read() => v_flex()
                .flex_1()
                .min_h_0()
                .children(trouble(
                    Some("Can't reach GitHub".into()),
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.account
                            .update(cx, |account, cx| account.connect_saved(cx));
                    }),
                ))
                .child(self.body(cx))
                .into_any_element(),
            Connection::Offline { note } => self.offline(note, cx),
            Connection::WaitingForCode {
                code,
                uri,
                expires_at,
            } => self.waiting(code, uri, expires_at, cx),
            Connection::Connected { .. } => self.body(cx),
        };
        v_flex()
            .size_full()
            .min_w_0()
            .track_focus(&self.focus)
            .child(content)
            .children(
                self.menu
                    .as_ref()
                    .map(|(at, menu, _)| ui::menu_at(menu, *at, window)),
            )
    }
}
