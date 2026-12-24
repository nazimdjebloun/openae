//! The panel's four lists: what narrows them, how they are grouped, and
//! what stands in for one that is empty, failed or still being read.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use forge::{
    CheckState, IssueState, ListState, NotificationSubject, PrState, PullRequest, WorkflowRun,
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, MouseButton, MouseDownEvent, Rgba, SharedString,
    WeakEntity, div,
};

use super::rows::{Need, explain, issue_row, notification_row, pull_row, run_row, since};
use super::{
    CiTab, GitHubPanel, GitHubPanelEvent, OpenedItem, missing_pull_card, pull_card, run_card,
};
use crate::github::forge_store::Part;
use crate::github::widgets::{
    Row, group_label, merged_tint, placeholder, row_button, skeleton_list, trouble,
};
use crate::ui::glyph::Glyph;
use crate::ui::{self, ActionMenu, Button, color, space};

/// What a row stands for: what a click opens, and what its menu offers.
#[derive(Clone)]
struct Target {
    item: OpenedItem,
    url: String,
    branch: Option<String>,
}

impl Target {
    fn event(&self) -> GitHubPanelEvent {
        match self.item {
            OpenedItem::Pull(number) => GitHubPanelEvent::OpenPullRequest(number),
            OpenedItem::Issue(number) => GitHubPanelEvent::OpenIssue(number),
            OpenedItem::Run(id) => GitHubPanelEvent::OpenRun(id),
        }
    }

    fn menu(self, panel: WeakEntity<GitHubPanel>) -> impl FnOnce(ActionMenu) -> ActionMenu {
        move |menu| {
            let (page, link) = (self.url.clone(), self.url.clone());
            let branch = self.branch.clone();
            let menu = menu
                .action(Lucide::PanelTop, "Open", move |_, cx| {
                    panel.update(cx, |panel, cx| panel.open(&self, cx)).ok();
                })
                .action(Lucide::ExternalLink, "Open on GitHub", move |_, cx| {
                    cx.open_url(&page);
                })
                .rule()
                .action(Lucide::Link, "Copy link", move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                });
            match branch {
                Some(branch) => menu.action(Lucide::GitBranch, "Copy branch name", move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(branch.clone()));
                }),
                None => menu,
            }
        }
    }
}

/// A group of rows under one label.
struct Group {
    label: &'static str,
    tint: Rgba,
    rows: Vec<AnyElement>,
}

impl Group {
    fn new(label: &'static str, tint: Rgba) -> Self {
        Self {
            label,
            tint,
            rows: Vec::new(),
        }
    }
}

/// The scrolling list: what is pinned above the rows, then the groups. One
/// group needs no label. A failed refresh is noted on top.
fn list(
    id: &'static str,
    pinned: Option<AnyElement>,
    groups: Vec<Group>,
    error: Option<String>,
) -> AnyElement {
    let mut groups: Vec<Group> = groups
        .into_iter()
        .filter(|group| !group.rows.is_empty())
        .collect();
    let labelled = groups.len() > 1;
    v_flex()
        .flex_1()
        .min_h_0()
        .children(error.map(|error| ui::note_line(error.into())))
        .child(
            div()
                .id(id)
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    v_flex()
                        .pb(space::s4())
                        .gap(space::s2())
                        .children(pinned)
                        .children(groups.drain(..).map(|group| {
                            let count = group.rows.len();
                            v_flex()
                                .children(labelled.then(|| {
                                    group_label(group.label, count, group.tint).px(space::s3())
                                }))
                                .child(
                                    v_flex()
                                        .px(space::s1())
                                        // Room between one row's fill and
                                        // the next one's.
                                        .gap(space::s1())
                                        .children(group.rows),
                                )
                        })),
                ),
        )
        .into_any_element()
}

/// Something the panel has to say in a list's place.
fn say(
    glyph: Glyph,
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    action: Option<AnyElement>,
) -> AnyElement {
    v_flex()
        .flex_1()
        .min_h_0()
        .child(placeholder(glyph, title, detail, action))
        .into_any_element()
}

/// Nothing to list because a read is still out, or failed.
fn missing<T>(
    part: &Part<T>,
    failed: &'static str,
    need: Need,
    cx: &Context<GitHubPanel>,
) -> Option<AnyElement> {
    if part.value().is_some() {
        return None;
    }
    let Some(error) = part.error() else {
        let slow = trouble(
            None,
            part.slow(),
            cx.listener(|this, _, _, cx| {
                this.store.update(cx, |store, cx| store.restart(cx));
            }),
        );
        return Some(
            v_flex()
                .flex_1()
                .min_h_0()
                .children(slow)
                .child(skeleton_list(8))
                .into_any_element(),
        );
    };
    let retry = Button::new("github-list-retry")
        .label("Try again")
        .retry()
        .small()
        .on_click(cx.listener(|this, _, _, cx| {
            this.store.update(cx, |store, cx| store.restart(cx));
        }));
    Some(say(
        Glyph::Error,
        failed,
        Some(explain(error, need).into()),
        Some(retry.into_any_element()),
    ))
}

impl GitHubPanel {
    /// Opens a row's tab and keeps the row lit.
    fn open(&mut self, target: &Target, cx: &mut Context<Self>) {
        self.opened = Some(target.item);
        cx.emit(target.event());
        cx.notify();
    }

    /// `row` with what it does: a click opens it, a right click its menu,
    /// and under the pointer its time gives way to buttons.
    fn wired(&self, id: String, row: Row, target: Target, cx: &Context<Self>) -> AnyElement {
        let id = SharedString::from(id);
        let hovered = self.hovered.as_ref() == Some(&id);
        let actions = if hovered {
            let url = target.url.clone();
            let menu = target.clone();
            vec![
                row_button(format!("{id}-web"), "Open on GitHub", Lucide::ExternalLink)
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        cx.open_url(&url);
                    })
                    .into_any_element(),
                row_button(format!("{id}-more"), "More", Lucide::Ellipsis)
                    .on_click(
                        cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                            cx.stop_propagation();
                            let build = menu.clone().menu(cx.weak_entity());
                            this.open_menu(event.position(), build, window, cx);
                        }),
                    )
                    .into_any_element(),
            ]
        } else {
            Vec::new()
        };
        let menu = target.clone();
        let hover_id = id;
        row.selected(self.opened == Some(target.item))
            .actions(actions)
            .build()
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.hovered = Some(hover_id.clone());
                } else if this.hovered.as_ref() == Some(&hover_id) {
                    this.hovered = None;
                } else {
                    return;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.open(&target, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let build = menu.clone().menu(cx.weak_entity());
                    this.open_menu(event.position, build, window, cx);
                }),
            )
            .into_any_element()
    }

    /// The row above a list: what narrows it at the left, what can be
    /// started at the right.
    fn filters(&self, choices: impl IntoElement, buttons: Vec<AnyElement>) -> AnyElement {
        h_flex()
            .flex_shrink_0()
            .px(space::s2())
            .py(space::s2())
            .gap(space::s1())
            .items_center()
            .child(div().flex_1().min_w_0().child(choices))
            .children(buttons)
            .into_any_element()
    }

    /// Only what involves the signed-in account.
    fn mine_button(&self, tooltip: &'static str, cx: &Context<Self>) -> AnyElement {
        ui::toggle_button("github-mine", Lucide::CircleUser, tooltip, self.mine)
            .on_click(cx.listener(|this, _, _, cx| {
                this.mine = !this.mine;
                cx.notify();
            }))
            .into_any_element()
    }

    /// Open / Closed / All, for pull requests and issues.
    fn states(&self, current: ListState, pulls: bool) -> impl IntoElement + use<> {
        const STATES: [(&str, &str, ListState); 3] = [
            ("github-state-open", "Open", ListState::Open),
            ("github-state-closed", "Closed", ListState::Closed),
            ("github-state-all", "All", ListState::All),
        ];
        let selected = STATES
            .iter()
            .position(|(_, _, state)| *state == current)
            .unwrap_or(0);
        let store = self.store.clone();
        ui::segmented_control(
            STATES.iter().map(|(id, label, state)| {
                let item = ui::SegmentItem::new(*id, *label).compact();
                match state {
                    ListState::Open => item.tint(color::success()),
                    ListState::Closed => item.tint(merged_tint()),
                    ListState::All => item,
                }
            }),
            selected,
            true,
            move |ix, _, cx| {
                let state = STATES[ix].2;
                store.update(cx, |store, cx| {
                    if pulls {
                        store.set_pull_state(state, cx);
                    } else {
                        store.set_issue_state(state, cx);
                    }
                });
            },
        )
    }

    /// Nothing is left after the filters: say which, and the way back.
    fn nothing_left(
        &self,
        title: &'static str,
        detail: Option<&'static str>,
        show_all: Option<fn(&mut Self, &mut App)>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let action = show_all.map(|show_all| {
            Button::new("github-show-all")
                .label("Show all")
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    show_all(this, cx);
                    cx.notify();
                }))
                .into_any_element()
        });
        placeholder(Glyph::Search, title, detail.map(Into::into), action)
    }

    // Pull requests ---------------------------------------------------------

    pub(super) fn pull_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.store.read(cx).pull_state();
        let filters = self.filters(
            self.states(state, true),
            vec![self.mine_button(
                "Only pull requests you opened, are assigned or are asked to review",
                cx,
            )],
        );
        v_flex()
            .flex_1()
            .min_h_0()
            .child(filters)
            .child(self.pull_rows(cx))
            .into_any_element()
    }

    /// The checked-out branch's card: its open pull request, the last one it
    /// had, or where to make one. Only on a branch pull requests come from.
    fn branch_pull(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let store = self.store.read(cx);
        let branch = store.current_branch(cx)?;
        let open = |number: u64| {
            let panel = cx.weak_entity();
            move |_: &mut gpui_kit::Window, cx: &mut App| {
                panel
                    .update(cx, |panel, cx| {
                        panel.opened = Some(OpenedItem::Pull(number));
                        cx.emit(GitHubPanelEvent::OpenPullRequest(number));
                        cx.notify();
                    })
                    .ok();
            }
        };
        let shown = |number| self.opened == Some(OpenedItem::Pull(number));
        if let Some(pull) = store.pull_for_branch(&branch) {
            let checks = store.checks(&pull.head_sha);
            return Some(pull_card(
                &branch,
                pull,
                checks,
                shown(pull.number),
                open(pull.number),
            ));
        }
        if store.default_branch().is_none_or(|main| main == branch) {
            return None;
        }
        match store.past_pull_for_branch(&branch)? {
            Some(pull) => Some(pull_card(
                &branch,
                pull,
                None,
                shown(pull.number),
                open(pull.number),
            )),
            None => {
                let (panel, from) = (cx.weak_entity(), branch.clone());
                Some(missing_pull_card(&branch, move |_, cx| {
                    panel
                        .update(cx, |_, cx| {
                            cx.emit(GitHubPanelEvent::NewPullRequest(from.clone()));
                        })
                        .ok();
                }))
            }
        }
    }

    fn pull_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let part = store.pulls();
        if let Some(missing) = missing(
            part,
            "Couldn't read the pull requests",
            Need::PullRequests,
            cx,
        ) {
            return missing;
        }
        let pulls = part.value().cloned().unwrap_or_else(|| Arc::from([]));
        let wanted = store.pull_state();
        let login = self.login(cx);
        let involves = |pull: &PullRequest, login: &String| {
            pull.author == *login
                || pull.assignees.contains(login)
                || pull.reviewers.contains(login)
        };
        // The branch's own pull request has its card above the list.
        let carded = store
            .current_branch(cx)
            .and_then(|branch| store.pull_for_branch(&branch))
            .map(|pull| pull.number);
        let mut review = Group::new("Needs your review", color::warning());
        let mut yours = Group::new("Yours", color::text_secondary());
        let mut others = Group::new("Others", color::text_tertiary());
        for pull in pulls.iter() {
            let kept = match wanted {
                ListState::Open => pull.state == PrState::Open,
                ListState::Closed => pull.state != PrState::Open,
                ListState::All => true,
            };
            let ours = login.as_ref().is_some_and(|login| involves(pull, login));
            if !kept || carded == Some(pull.number) || (self.mine && login.is_some() && !ours) {
                continue;
            }
            let id = format!("github-pr-{}", pull.number);
            let row = self.wired(
                id.clone(),
                pull_row(&id, pull, store.checks(&pull.head_sha)),
                Target {
                    item: OpenedItem::Pull(pull.number),
                    url: pull.url.clone(),
                    branch: Some(pull.head_branch.clone()),
                },
                cx,
            );
            let asked = login
                .as_ref()
                .is_some_and(|login| pull.reviewers.contains(login) && pull.author != *login);
            // What is over has nobody's turn to take.
            let group = if wanted != ListState::Open {
                &mut others
            } else if asked {
                &mut review
            } else if ours {
                &mut yours
            } else {
                &mut others
            };
            group.rows.push(row);
        }
        let groups = vec![review, yours, others];
        let pinned = self.branch_pull(cx);
        if groups.iter().all(|group| group.rows.is_empty()) {
            let (title, detail) = if self.mine {
                ("None of these involve you", None)
            } else {
                match wanted {
                    ListState::Open if carded.is_some() => ("No other open pull requests", None),
                    ListState::Open => ("No open pull requests", None),
                    ListState::Closed => ("No closed pull requests", None),
                    ListState::All => ("No pull requests yet", None),
                }
            };
            let narrowed = self.mine || wanted != ListState::All;
            let empty = self.nothing_left(
                title,
                detail,
                narrowed.then_some(|this: &mut Self, cx: &mut App| {
                    this.mine = false;
                    this.store.update(cx, |store, cx| {
                        store.set_pull_state(ListState::All, cx);
                    });
                }),
                cx,
            );
            return v_flex()
                .flex_1()
                .min_h_0()
                .children(pinned)
                .child(empty)
                .into_any_element();
        }
        list(
            "github-pulls",
            pinned,
            groups,
            part.error().map(|error| explain(error, Need::PullRequests)),
        )
    }

    // Issues ------------------------------------------------------------------

    pub(super) fn issue_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.store.read(cx).issue_state();
        let new = ui::icon_button("github-new-issue", Lucide::Plus, "New issue")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(GitHubPanelEvent::NewIssue)));
        let filters = self.filters(
            self.states(state, false),
            vec![
                self.mine_button("Only issues you opened or are assigned", cx),
                new.into_any_element(),
            ],
        );
        v_flex()
            .flex_1()
            .min_h_0()
            .child(filters)
            .child(self.issue_rows(cx))
            .into_any_element()
    }

    fn issue_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let part = store.issues();
        if let Some(missing) = missing(part, "Couldn't read the issues", Need::Issues, cx) {
            return missing;
        }
        let issues = part.value().cloned().unwrap_or_else(|| Arc::from([]));
        // GitHub's lists lag a write by a few seconds: keep to the filter.
        let wanted = store.issue_state();
        let login = self.login(cx);
        let mut assigned = Group::new("Assigned to you", color::warning());
        let mut others = Group::new("Others", color::text_tertiary());
        for issue in issues.iter() {
            let kept = match wanted {
                ListState::Open => issue.state == IssueState::Open,
                ListState::Closed => issue.state != IssueState::Open,
                ListState::All => true,
            };
            let ours = login
                .as_ref()
                .is_some_and(|login| issue.author == *login || issue.assignees.contains(login));
            if !kept || (self.mine && login.is_some() && !ours) {
                continue;
            }
            let id = format!("github-issue-{}", issue.number);
            let row = self.wired(
                id.clone(),
                issue_row(&id, issue),
                Target {
                    item: OpenedItem::Issue(issue.number),
                    url: issue.url.clone(),
                    branch: None,
                },
                cx,
            );
            let yours = login
                .as_ref()
                .is_some_and(|login| issue.assignees.contains(login));
            if yours && wanted == ListState::Open {
                assigned.rows.push(row);
            } else {
                others.rows.push(row);
            }
        }
        if assigned.rows.is_empty() && others.rows.is_empty() {
            let title = if self.mine {
                "None of these involve you"
            } else {
                match wanted {
                    ListState::Open => "No open issues",
                    ListState::Closed => "No closed issues",
                    ListState::All => "No issues yet",
                }
            };
            let narrowed = self.mine || wanted != ListState::All;
            let empty = self.nothing_left(
                title,
                None,
                narrowed.then_some(|this: &mut Self, cx: &mut App| {
                    this.mine = false;
                    this.store.update(cx, |store, cx| {
                        store.set_issue_state(ListState::All, cx);
                    });
                }),
                cx,
            );
            return v_flex().flex_1().min_h_0().child(empty).into_any_element();
        }
        list(
            "github-issues",
            None,
            vec![assigned, others],
            part.error().map(|error| explain(error, Need::Issues)),
        )
    }

    // CI runs -----------------------------------------------------------------

    pub(super) fn run_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = CiTab::ALL
            .iter()
            .position(|tab| *tab == self.ci_tab)
            .unwrap_or(0);
        let panel = cx.weak_entity();
        let choices = ui::segmented_control(
            CiTab::ALL.into_iter().map(|tab| {
                let item = ui::SegmentItem::new(tab.id(), tab.label()).compact();
                match tab {
                    CiTab::All => item,
                    CiTab::Failed => item.tint(color::danger()),
                    CiTab::Success => item.tint(color::success()),
                    CiTab::Pending => item.tint(color::warning()),
                }
            }),
            selected,
            true,
            move |ix, _, cx| {
                panel
                    .update(cx, |panel, cx| {
                        panel.ci_tab = CiTab::ALL[ix];
                        cx.notify();
                    })
                    .ok();
            },
        );
        let run = self.store.read(cx).can_push().then(|| {
            ui::icon_button(
                "github-run-workflow",
                Lucide::Play,
                "Start a workflow by hand",
            )
            .on_click(cx.listener(|_, _, _, cx| cx.emit(GitHubPanelEvent::RunWorkflow)))
            .into_any_element()
        });
        v_flex()
            .flex_1()
            .min_h_0()
            .child(self.filters(choices, run.into_iter().collect()))
            .child(self.run_rows(cx))
            .into_any_element()
    }

    fn run_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let part = store.runs();
        if let Some(missing) = missing(part, "Couldn't read the CI runs", Need::Actions, cx) {
            return missing;
        }
        let runs = part.value().cloned().unwrap_or_else(|| Arc::from([]));
        let tab = self.ci_tab;
        let now = SystemTime::now();
        let age = |run: &WorkflowRun| {
            run.updated_at
                .and_then(|at| now.duration_since(at).ok())
                .unwrap_or_default()
        };
        const DAY: Duration = Duration::from_secs(24 * 60 * 60);
        let mut groups = vec![
            Group::new("Running", color::warning()),
            Group::new("Last 24 hours", color::text_secondary()),
            Group::new("This week", color::text_tertiary()),
            Group::new("Earlier", color::text_tertiary()),
        ];
        // The branch's newest run has its card above the list.
        let carded = self.branch_run(cx).map(|run| run.id);
        for run in runs.iter() {
            let state = run.check_state();
            let kept = match tab {
                CiTab::All => true,
                CiTab::Failed => state == CheckState::Failure,
                CiTab::Success => state == CheckState::Success,
                CiTab::Pending => state == CheckState::Pending,
            };
            if !kept || carded == Some(run.id) {
                continue;
            }
            let id = format!("github-run-{}", run.id);
            let row = self.wired(
                id.clone(),
                run_row(&id, run),
                Target {
                    item: OpenedItem::Run(run.id),
                    url: run.url.clone(),
                    branch: run.branch.clone(),
                },
                cx,
            );
            let group = if state == CheckState::Pending {
                0
            } else if age(run) < DAY {
                1
            } else if age(run) < DAY * 7 {
                2
            } else {
                3
            };
            groups[group].rows.push(row);
        }
        let pinned = store
            .current_branch(cx)
            .zip(self.branch_run(cx))
            .map(|(branch, run)| {
                let (id, panel) = (run.id, cx.weak_entity());
                let shown = self.opened == Some(OpenedItem::Run(id));
                run_card(&branch, run, shown, move |_, cx| {
                    panel
                        .update(cx, |panel, cx| {
                            panel.opened = Some(OpenedItem::Run(id));
                            cx.emit(GitHubPanelEvent::OpenRun(id));
                            cx.notify();
                        })
                        .ok();
                })
            });
        if groups.iter().all(|group| group.rows.is_empty()) {
            let title = match tab {
                CiTab::All if carded.is_some() => "No other CI runs",
                CiTab::All => "No CI runs yet",
                CiTab::Failed => "Nothing failed",
                CiTab::Success => "Nothing passed yet",
                CiTab::Pending => "Nothing is running",
            };
            let empty = self.nothing_left(
                title,
                None,
                (tab != CiTab::All).then_some(|this: &mut Self, _: &mut App| {
                    this.ci_tab = CiTab::All;
                }),
                cx,
            );
            return v_flex()
                .flex_1()
                .min_h_0()
                .children(pinned)
                .child(empty)
                .into_any_element();
        }
        list(
            "github-runs",
            pinned,
            groups,
            part.error().map(|error| explain(error, Need::Actions)),
        )
    }

    // Inbox -------------------------------------------------------------------

    pub(super) fn inbox_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let account = self.account.read(cx);
        if account.inbox_unsupported() {
            let host = account.host().to_owned();
            return say(
                Glyph::Ask,
                "This sign-in can't read notifications",
                Some("GitHub only lets classic tokens read them.".into()),
                Some(
                    Button::new("github-open-inbox")
                        .label("Open them on GitHub")
                        .icon(Lucide::ExternalLink)
                        .small()
                        .on_click(move |_, _, cx| {
                            cx.open_url(&format!("https://{host}/notifications"));
                        })
                        .into_any_element(),
                ),
            );
        }
        let error = account.inbox_error();
        let Some(inbox) = account.inbox().cloned() else {
            return match error {
                Some(error) => say(
                    Glyph::Error,
                    "Couldn't read the notifications",
                    Some(error),
                    Some(
                        Button::new("github-inbox-retry")
                            .label("Try again")
                            .retry()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.account
                                    .update(cx, |account, cx| account.read_inbox(cx));
                            }))
                            .into_any_element(),
                    ),
                ),
                None => v_flex()
                    .pt(space::s2())
                    .child(skeleton_list(8))
                    .into_any_element(),
            };
        };
        if inbox.is_empty() {
            return say(
                Glyph::Done,
                "No unread notifications",
                Some(format!("Checked {}.", since(account.inbox_read_at())).into()),
                None,
            );
        }
        let here = self
            .store
            .read(cx)
            .remote()
            .map(|(_, repo)| repo.full_name());
        let host = account.host().to_owned();
        let mut local = Group::new("This repo", color::info());
        let mut elsewhere = Group::new("Other repos", color::text_tertiary());
        for notification in inbox.iter() {
            let id = SharedString::from(format!("github-note-{}", notification.id));
            let inside = here
                .as_deref()
                .is_some_and(|here| here.eq_ignore_ascii_case(&notification.repo));
            let (note, subject, repo) = (
                notification.id.clone(),
                notification.subject.clone(),
                notification.repo.clone(),
            );
            let host = host.clone();
            let row = notification_row(&id, notification)
                .build()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.account
                        .update(cx, |account, cx| account.mark_read(&note, cx));
                    match (&subject, inside) {
                        (NotificationSubject::PullRequest(number), true) => {
                            cx.emit(GitHubPanelEvent::OpenPullRequest(*number));
                        }
                        (NotificationSubject::Issue(number), true) => {
                            cx.emit(GitHubPanelEvent::OpenIssue(*number));
                        }
                        (NotificationSubject::PullRequest(number), false) => {
                            cx.open_url(&format!("https://{host}/{repo}/pull/{number}"));
                        }
                        (NotificationSubject::Issue(number), false) => {
                            cx.open_url(&format!("https://{host}/{repo}/issues/{number}"));
                        }
                        (NotificationSubject::Other(_), _) => {
                            cx.open_url(&format!("https://{host}/notifications"));
                        }
                    }
                }))
                .into_any_element();
            if inside {
                local.rows.push(row);
            } else {
                elsewhere.rows.push(row);
            }
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .pt(space::s2())
            .child(list(
                "github-inbox",
                None,
                vec![local, elsewhere],
                error.map(|error| error.to_string()),
            ))
            .into_any_element()
    }
}
