//! Drawing the panel: the repo line, the commit box, the rows and the last
//! write's error.

use crate::ui::Button;
use git::{Head, Operation, OperationStep, RepoInfo, RepoKind};
use gpui_kit::component::list::List;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, FontWeight, SharedString, Window, div};

use super::{SourceControl, View};
use crate::ui::{self, color, radius, size, space, text, tight};

impl SourceControl {
    /// Why the last write failed, in the danger color, with a close button.
    fn write_error_line(&self, message: SharedString) -> Div {
        let repo = self.repo.downgrade();
        h_flex()
            .flex_shrink_0()
            .mx(size::panel_inset())
            .mb(space::s2())
            .gap(space::s2())
            .items_start()
            .text_size(text::xs())
            .text_color(color::danger())
            .child(
                div()
                    .id("scm-write-error")
                    .flex_1()
                    .min_w_0()
                    .child(message),
            )
            .child(
                ui::icon_button("scm-write-error-close", IconName::Close, "Dismiss").on_click(
                    move |_, _, cx| {
                        repo.update(cx, |repo, cx| repo.dismiss_write_error(cx))
                            .ok();
                    },
                ),
            )
    }
}

impl SourceControl {
    /// The running write is taking long: what may hold it, and a way out.
    fn slow_write_line(&self) -> Div {
        let repo = self.repo.downgrade();
        h_flex()
            .flex_shrink_0()
            .mx(size::panel_inset())
            .mb(space::s2())
            .gap(space::s2())
            .items_center()
            .text_size(text::xs())
            .text_color(color::text_secondary())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child("Git is still working. A hook or a signing prompt may be waiting."),
            )
            .child(
                Button::new("scm-stop-write")
                    .label("Stop")
                    .ghost()
                    .xsmall()
                    .on_click(move |_, _, cx| {
                        repo.update(cx, |repo, cx| repo.stop_write(cx)).ok();
                    }),
            )
    }

    /// What the last write reported, such as a bisect's next step, with a
    /// close button.
    fn write_note_line(&self, note: SharedString) -> Div {
        let repo = self.repo.downgrade();
        h_flex()
            .flex_shrink_0()
            .mx(size::panel_inset())
            .mb(space::s2())
            .gap(space::s2())
            .items_start()
            .text_size(text::xs())
            .text_color(color::text_secondary())
            .child(
                Icon::new(gpui_kit::assets::IconName::Info)
                    .size(size::icon_sm())
                    .text_color(color::text_tertiary()),
            )
            .child(div().id("scm-write-note").flex_1().min_w_0().child(note))
            .child(
                ui::icon_button("scm-write-note-close", IconName::Close, "Dismiss").on_click(
                    move |_, _, cx| {
                        repo.update(cx, |repo, cx| repo.dismiss_write_note(cx)).ok();
                    },
                ),
            )
    }

    /// Marks `HEAD` in the bisect in progress.
    pub(super) fn mark_bisect(&mut self, verdict: git::BisectVerdict, cx: &mut Context<Self>) {
        let write = crate::git::repo_store::GitWrite::Bisect(git::BisectWrite::Mark {
            commit: None,
            verdict,
        });
        self.repo.update(cx, |repo, cx| repo.write(write, cx));
    }
}

pub(super) fn operation_text(operation: Operation) -> &'static str {
    match operation {
        Operation::Merge => "Merge in progress",
        Operation::Rebase { interactive: true } => "Interactive rebase in progress",
        Operation::Rebase { interactive: false } => "Rebase in progress",
        Operation::CherryPick => "Cherry-pick in progress",
        Operation::Revert => "Revert in progress",
        Operation::Bisect => "Bisecting",
        Operation::ApplyMailbox => "Applying patches (am) in progress",
    }
}

impl Render for SourceControl {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.view == View::Changes {
            self.repo.update(cx, |store, cx| store.show_line_counts(cx));
        }
        let store = self.repo.read(cx);
        let error = store.error();
        let Some(info) = store.info().cloned() else {
            let message = if store.last_read().is_none() {
                "Loading…"
            } else {
                "This folder isn't in a git repository."
            };
            return v_flex()
                .size_full()
                .children(error.map(ui::note_line))
                .child(ui::note(message))
                .into_any_element();
        };
        if info.workdir.is_none() {
            return ui::note("A bare repository has no working tree.").into_any_element();
        }
        let this = cx.entity().downgrade();
        let (list, root) = (self.list.clone(), self.root.clone());
        let pan_list = self.list.read(cx).scroll_handle().clone();
        let changes = self.view == View::Changes;
        v_flex()
            .size_full()
            .child(self.repo_line(&info, cx))
            .children(error.map(ui::note_line))
            .children(
                store
                    .write_error()
                    .map(|message| self.write_error_line(message)),
            )
            .when(store.write_is_slow(), |panel| {
                panel.child(self.slow_write_line())
            })
            .children(store.write_note().map(|note| self.write_note_line(note)))
            .child(self.view_tabs(cx))
            .when(changes, |panel| panel.child(self.commit_box.clone()))
            .when(self.view == View::Stashes && self.totals.1 > 0, |panel| {
                panel.child(
                    div()
                        .flex_shrink_0()
                        .mx(size::panel_inset())
                        .mb(space::s1())
                        .child(
                            Button::new("scm-stash-changes")
                                .label("Stash changes…")
                                .icon(gpui_kit::assets::IconName::Archive)
                                .ghost()
                                .small()
                                .w_full()
                                .disabled(self.totals.0 == 0)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.stash_changes(window, cx);
                                })),
                        ),
                )
            })
            .child(
                v_flex()
                    .id("scm-list")
                    .flex_1()
                    .min_h_0()
                    .pb(size::panel_inset())
                    .on_mouse_down(
                        gpui_kit::MouseButton::Middle,
                        move |event: &gpui_kit::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            ui::scroll_pan::begin(event, &pan_list, window);
                        },
                    )
                    .child(List::new(&self.list).flex_1().min_h_0())
                    .context_menu(move |menu, _, cx| Self::menu_for(&this, &list, &root, menu, cx))
                    // No row under the open menu shows its tooltip.
                    .occlude(true),
            )
            .into_any_element()
    }
}

impl SourceControl {
    /// The tabs under the branch: Changes and Stashes with their counts,
    /// then Repo (tags, worktrees, submodules, LFS).
    fn view_tabs(&self, cx: &mut Context<Self>) -> ui::SegmentedControl {
        let (files, stashes) = self.totals;
        let selected = View::ALL
            .iter()
            .position(|view| *view == self.view)
            .unwrap_or(0);
        let items = View::ALL.into_iter().enumerate().map(|(ix, view)| {
            let count = match view {
                View::Changes => files,
                View::Stashes => stashes,
                View::Repo => 0,
            };
            let item = ui::SegmentItem::new(("scm-view", ix), view.label()).compact();
            if count > 0 {
                item.trailing(
                    div()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(if count > 999 {
                            "999+".to_owned()
                        } else {
                            count.to_string()
                        }),
                )
            } else {
                item
            }
        });
        let weak = cx.entity().downgrade();
        ui::segmented_control(items, selected, true, move |ix, window, cx| {
            let view = View::ALL[ix];
            weak.update(cx, |this, cx| this.set_view(view, window, cx))
                .ok();
        })
        .flex_shrink_0()
        .mx(size::panel_inset())
        .mb(space::s2())
    }
}

impl SourceControl {
    /// The branch line: name, fetch/pull/push with ahead and behind, the
    /// upstream, the operation in progress, and the worktree when it is a
    /// linked one.
    pub(super) fn repo_line(&self, info: &RepoInfo, cx: &App) -> Div {
        let store = self.repo.read(cx);
        let upstream = store
            .refs()
            .and_then(|refs| refs.head_branch())
            .and_then(|branch| branch.upstream.clone());
        let upstream_text: Option<SharedString> = match (&info.head, &upstream) {
            (_, Some(upstream)) => Some(upstream.name.clone().into()),
            (Head::Branch { .. }, None) => Some("No upstream".into()),
            _ => None,
        };
        let operation = info.operation;
        let owner = self.list.read(cx).delegate().owner.clone();
        let worktree = (info.kind == RepoKind::Linked)
            .then(|| info.workdir.as_ref().and_then(|dir| dir.file_name()))
            .flatten()
            .map(|name| format!("worktree {}", name.to_string_lossy()));
        let upstream_text: Option<SharedString> = match (upstream_text, worktree) {
            (Some(upstream), Some(worktree)) => Some(format!("{upstream} · {worktree}").into()),
            (Some(upstream), None) => Some(upstream),
            (None, Some(worktree)) => Some(worktree.into()),
            (None, None) => None,
        };

        v_flex()
            .flex_shrink_0()
            .pl(space::s3())
            .pr(space::s2())
            .pb(space::s2())
            .gap(tight::HAIR)
            .text_size(text::sm())
            .child(
                h_flex()
                    .id("scm-branch")
                    .gap(space::s1())
                    .items_center()
                    .child(
                        Icon::new(gpui_kit::assets::IconName::GitBranch)
                            .size(size::icon_sm())
                            .text_color(color::text_tertiary()),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .child(self.branch_picker.clone()),
                    ),
            )
            .child(
                h_flex()
                    .gap(space::s1())
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pl(size::icon_sm() + space::s1() + tight::XXS)
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .truncate()
                            .children(upstream_text),
                    )
                    .child(self.sync_buttons.clone()),
            )
            .children(operation.map(|operation| {
                let step =
                    |id: &'static str, label: &'static str, step: OperationStep| {
                        let owner = owner.clone();
                        Button::new(id).label(label).ghost().xsmall().on_click(
                            move |_, window, cx| {
                                owner
                                    .update(cx, |this, cx| {
                                        this.step_operation(operation, step, window, cx);
                                    })
                                    .ok();
                            },
                        )
                    };
                h_flex()
                    .mt(space::s1())
                    .px(space::s2())
                    .py(tight::XS)
                    .gap(space::s1())
                    .items_center()
                    .flex_wrap()
                    .rounded(radius::CARD_ROW)
                    .border_1()
                    .border_color(color::warning())
                    .bg(color::panel())
                    // Its own line, so the buttons wrap under it instead of
                    // cutting off what is in progress.
                    .child(
                        div()
                            .w_full()
                            .text_size(text::xs())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::warning())
                            .child(operation_text(operation)),
                    )
                    .when(OperationStep::Continue.applies_to(operation), |line| {
                        line.child(step("scm-op-continue", "Continue", OperationStep::Continue))
                    })
                    .when(OperationStep::Skip.applies_to(operation), |line| {
                        line.child(step("scm-op-skip", "Skip", OperationStep::Skip))
                    })
                    .when(operation == Operation::Bisect, |line| {
                        use git::BisectVerdict;
                        line.children(
                            [
                                ("scm-bisect-good", "Good", BisectVerdict::Good),
                                ("scm-bisect-bad", "Bad", BisectVerdict::Bad),
                                ("scm-bisect-skip", "Skip", BisectVerdict::Skip),
                            ]
                            .map(|(id, label, verdict)| {
                                let owner = owner.clone();
                                Button::new(id)
                                    .label(label)
                                    .ghost()
                                    .xsmall()
                                    .tooltip(match verdict {
                                        BisectVerdict::Good => {
                                            "The problem isn't in the checked-out commit"
                                        }
                                        BisectVerdict::Bad => {
                                            "The problem is in the checked-out commit"
                                        }
                                        BisectVerdict::Skip => {
                                            "This commit can't be tested: try a neighbour"
                                        }
                                    })
                                    .on_click(move |_, _, cx| {
                                        owner
                                            .update(cx, |this, cx| this.mark_bisect(verdict, cx))
                                            .ok();
                                    })
                            }),
                        )
                    })
                    .child(step(
                        "scm-op-abort",
                        if operation == Operation::Bisect {
                            "End"
                        } else {
                            "Abort…"
                        },
                        OperationStep::Abort,
                    ))
            }))
    }
}
