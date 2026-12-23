//! The interactive rebase tab: the commits after a base, oldest first, each
//! with what happens to it (pick, reword, edit, squash, fixup, drop) and
//! buttons that move it up or down. Starting runs the plan through
//! [`GitWrite::Rebase`]; a conflict or an `edit` leaves the rebase in
//! progress, which Source Control's banner continues or aborts.
//!
//! A reworded commit gets a message box, filled with its message. The plan
//! is checked as it changes ([`rebase_plan_problem`]) and Start stays off
//! while it has a problem.

use std::collections::HashMap;

use crate::tab::TabPanel;
use crate::ui::Button;
use git::{CommitId, RebaseAction, RebaseStep, read_rebase_steps, rebase_plan_problem};
use gpui_kit::AnyElement;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, SharedString, Subscription,
    Task, Window, div,
};

use crate::git::repo_store::{GitWrite, RepoStore, WriteFinished};
use crate::tab::TabActivated;
use crate::ui::tokens;
use crate::ui::{self, color, size, space, text};

/// What the tab shows.
enum State {
    Loading,
    /// Why the commits couldn't be listed (a merge in the range, say).
    Failed(SharedString),
    Ready,
}

pub struct RebasePanel {
    repo: Entity<RepoStore>,
    base: CommitId,
    steps: Vec<RebaseStep>,
    /// The message boxes of reworded commits, by commit.
    messages: HashMap<String, Entity<TextareaState>>,
    state: State,
    /// The plan was changed since the commits were listed.
    edited: bool,
    /// The plan was handed to git and hasn't finished.
    running: bool,
    /// How the last run went.
    outcome: Option<(bool, SharedString)>,
    focus: FocusHandle,
    read: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for RebasePanel {}
impl EventEmitter<TabActivated> for RebasePanel {}

impl Focusable for RebasePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for RebasePanel {
    /// Never restored: the plan is only good for the moment.
    fn panel_name(&self) -> &'static str {
        "git-rebase"
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState::new(self.panel_name())
    }
}

impl RebasePanel {
    pub fn new(
        repo: Entity<RepoStore>,
        base: CommitId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            cx.subscribe(&repo, |this, _, finished: &WriteFinished, cx| {
                if matches!(finished.write, GitWrite::Rebase { .. }) && this.running {
                    this.running = false;
                    this.outcome = Some(match &finished.error {
                        None => (true, "Rebased. The list now shows the new commits.".into()),
                        Some(error) => (false, error.clone()),
                    });
                    this.reload(cx);
                }
            }),
        ];
        let mut this = Self {
            repo,
            base,
            steps: Vec::new(),
            messages: HashMap::new(),
            state: State::Loading,
            edited: false,
            running: false,
            outcome: None,
            focus,
            read: None,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    /// The tab's title.
    pub fn title(&self) -> SharedString {
        format!("Rebase onto {}", self.base.short()).into()
    }

    /// The store it rebases in.
    pub fn repo(&self) -> &Entity<RepoStore> {
        &self.repo
    }

    pub fn base(&self) -> CommitId {
        self.base
    }

    /// Lists the commits after the base again.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(workdir) = self
            .repo
            .read(cx)
            .info()
            .and_then(|info| info.workdir.clone())
        else {
            self.state = State::Failed("This repository has no working tree.".into());
            return;
        };
        let base = self.base.hex();
        let read = cx.background_spawn(async move { read_rebase_steps(&workdir, &base) });
        self.read = Some(cx.spawn(async move |this, cx| {
            let steps = read.await;
            this.update(cx, |this, cx| {
                match steps {
                    Ok(steps) => {
                        this.steps = steps;
                        this.messages.clear();
                        this.edited = false;
                        this.state = State::Ready;
                    }
                    Err(err) => this.state = State::Failed(err.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The plan as it stands, with the message boxes' text in it.
    fn plan(&self, cx: &App) -> Vec<RebaseStep> {
        self.steps
            .iter()
            .map(|step| {
                let mut step = step.clone();
                if step.action == RebaseAction::Reword {
                    step.new_message = self
                        .messages
                        .get(&step.commit)
                        .map(|input| input.read(cx).value().to_string());
                }
                step
            })
            .collect()
    }

    fn set_action(
        &mut self,
        ix: usize,
        action: RebaseAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(step) = self.steps.get_mut(ix) else {
            return;
        };
        step.action = action;
        self.edited = true;
        if action == RebaseAction::Reword && !self.messages.contains_key(&step.commit) {
            let message = step.message.clone();
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 10)
                    .default_value(message)
            });
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            self.messages.insert(step.commit.clone(), input);
        }
        cx.notify();
    }

    /// Moves commit `ix` one place up (earlier) or down (later).
    fn shift(&mut self, ix: usize, earlier: bool, cx: &mut Context<Self>) {
        let other = if earlier {
            ix.checked_sub(1)
        } else {
            Some(ix + 1).filter(|other| *other < self.steps.len())
        };
        if let Some(other) = other {
            self.steps.swap(ix, other);
            self.edited = true;
            cx.notify();
        }
    }

    /// Hands the plan to git, asking first.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let steps = self.plan(cx);
        if rebase_plan_problem(&steps).is_some() || steps.is_empty() {
            return;
        }
        let pushed = self
            .repo
            .read(cx)
            .refs()
            .and_then(|refs| refs.head_branch())
            .is_some_and(|branch| branch.upstream.is_some());
        let body = format!(
            "{} commits are made again on top of {}, in the order shown: their ids change.{}",
            steps.len(),
            self.base.short(),
            if pushed {
                " The branch has an upstream: if these commits were pushed, pushing again \
                 needs a force push."
            } else {
                ""
            }
        );
        let write = GitWrite::Rebase {
            base: self.base.hex(),
            steps,
        };
        let this = cx.weak_entity();
        ui::confirm(
            window,
            cx,
            "Start the rebase?",
            body,
            "Rebase",
            false,
            move |_, cx| {
                let write = write.clone();
                this.update(cx, |this, cx| {
                    this.running = true;
                    this.outcome = None;
                    this.repo.update(cx, |repo, cx| repo.write(write, cx));
                    cx.notify();
                })
                .ok();
            },
        );
    }

    fn step_row(&self, ix: usize, step: &RebaseStep, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let action = step.action;
        let short: String = step.commit.chars().take(7).collect();
        let actions = Button::new(("rebase-action", ix))
            .label(action.word())
            .icon(Lucide::ChevronDown)
            .xsmall()
            .ghost()
            .dropdown_menu(move |mut menu, _, _| {
                for choice in RebaseAction::ALL {
                    let this = this.clone();
                    let words = match choice {
                        RebaseAction::Pick => "pick: keep it",
                        RebaseAction::Reword => "reword: keep it, new message",
                        RebaseAction::Edit => "edit: stop after it to change it",
                        RebaseAction::Squash => "squash: fold into the one above, both messages",
                        RebaseAction::Fixup => "fixup: fold into the one above, its message",
                        RebaseAction::Drop => "drop: leave it out",
                    };
                    menu = menu.item(
                        PopupMenuItem::new(words)
                            .checked(choice == action)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| this.set_action(ix, choice, window, cx))
                                    .ok();
                            }),
                    );
                }
                menu
            });
        let mover = |id: &'static str, icon: Lucide, tip: &'static str, earlier: bool| {
            let this = cx.weak_entity();
            ui::icon_button((id, ix), icon, tip).on_click(move |_, _, cx| {
                this.update(cx, |this, cx| this.shift(ix, earlier, cx)).ok();
            })
        };
        let dropped = action == RebaseAction::Drop;
        let folded = action.folds();
        v_flex()
            .px(space::s3())
            .py(space::s1())
            .gap(space::s1())
            .border_b_1()
            .border_color(color::border_subtle())
            .child(
                h_flex()
                    .gap(space::s2())
                    .items_center()
                    .child(mover(
                        "rebase-up",
                        Lucide::ArrowUp,
                        "Move up (earlier)",
                        true,
                    ))
                    .child(mover(
                        "rebase-down",
                        Lucide::ArrowDown,
                        "Move down (later)",
                        false,
                    ))
                    .child(
                        div()
                            .w(tokens::git::REBASE_ACTION)
                            .flex_shrink_0()
                            .child(actions),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(crate::ui::fonts::code())
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(short),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(folded, |subject| subject.pl(space::s3()))
                            .when(dropped, |subject| {
                                subject.line_through().text_color(color::text_tertiary())
                            })
                            .child(step.subject.clone()),
                    ),
            )
            .children(
                (action == RebaseAction::Reword)
                    .then(|| self.messages.get(&step.commit))
                    .flatten()
                    .map(|input| {
                        div()
                            .pl(tokens::git::REBASE_ACTION + tokens::git::REBASE_MOVERS)
                            .child(crate::ui::text_area(input, cx))
                    }),
            )
    }
}

impl Render for RebasePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let plan = self.plan(cx);
        let problem = rebase_plan_problem(&plan);
        let ready = matches!(self.state, State::Ready) && !self.steps.is_empty();
        let busy = self.running
            || self
                .repo
                .read(cx)
                .info()
                .is_some_and(|info| info.operation.is_some());
        let start = Button::new("rebase-start")
            .label(if self.running {
                "Rebasing…"
            } else {
                "Start rebase"
            })
            .primary()
            .small()
            .disabled(!ready || problem.is_some() || busy)
            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)));
        let reload = ui::icon_button("rebase-reload", Lucide::RefreshCw, "List the commits again")
            .on_click(cx.listener(|this, _, _, cx| this.reload(cx)));
        let head = h_flex()
            .h(size::toolbar())
            .flex_shrink_0()
            .px(space::s3())
            .gap(space::s2())
            .items_center()
            .border_b_1()
            .border_color(color::border_subtle())
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("Interactive rebase onto {}", self.base.short())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(match self.steps.len() {
                        1 => "1 commit, oldest first".to_owned(),
                        n => format!("{n} commits, oldest first"),
                    }),
            )
            .child(reload)
            .child(start);
        let note = |message: SharedString, tone: gpui_kit::Rgba| {
            div()
                .px(space::s3())
                .py(space::s1())
                .text_size(text::xs())
                .text_color(tone)
                .child(message)
        };
        let body = match &self.state {
            State::Loading => ui::note("Loading…").into_any_element(),
            State::Failed(error) => ui::note(error.clone()).into_any_element(),
            State::Ready if self.steps.is_empty() => {
                ui::note("No commits after this one: nothing to rebase.").into_any_element()
            }
            State::Ready => {
                let rows: Vec<_> = self
                    .steps
                    .clone()
                    .iter()
                    .enumerate()
                    .map(|(ix, step)| self.step_row(ix, step, cx).into_any_element())
                    .collect();
                v_flex()
                    .id("rebase-steps")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .child(head)
            .children(problem.map(|problem| note(problem.into(), color::warning())))
            .children((busy && !self.running).then(|| {
                note(
                    "Another operation is in progress: finish or abort it in Source Control first."
                        .into(),
                    color::warning(),
                )
            }))
            .children(self.outcome.clone().map(|(good, message)| {
                note(
                    message,
                    if good {
                        color::success()
                    } else {
                        color::danger()
                    },
                )
            }))
            .child(body)
    }
}

impl TabPanel for RebasePanel {
    fn unsaved(&self, _: &App) -> Option<SharedString> {
        (self.edited && !self.running)
            .then(|| "The rebase you planned hasn't been started. The plan will be lost.".into())
    }

    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        let icon = crate::tab::tab_icon(gpui_kit::assets::IconName::ListOrdered);
        (self.title(), icon.into_any_element())
    }
}
