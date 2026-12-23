//! The commit composer at the top of the Source Control panel: one card
//! holding a summary line, a description, the Amend and Sign off toggles and
//! the Commit button.
//!
//! The summary is the commit's first line; the description, when there is
//! one, follows after a blank line, as git expects. Enter in the summary
//! moves to the description; Ctrl+Enter in either commits. A counter beside
//! the summary turns amber past 72 characters, where most tools cut it.
//! The button says why it can't commit when it can't (no summary, nothing
//! staged). Amend fills empty fields with the last commit's message, and
//! takes it out again if it is turned off untouched. The commit goes to
//! [`RepoStore`] as a [`GitWrite::Commit`]; the card clears only once git has
//! made the commit, so a refusing hook leaves the message there to fix and
//! retry, with the hook's words above the list.

use crate::ui::Button;
use git::{CommitOptions, Head, read_message};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, App, Entity, Focusable as _, FontWeight, SharedString, Subscription, Task,
    Window, div,
};

use crate::git::repo_store::{GitWrite, RepoStore, WriteFinished};
use crate::ui::glyph::{on, snap};
use crate::ui::runtime::mix;
use crate::ui::{self, color, radius, size, space, text};

/// Past this many characters the summary's counter warns.
const SUMMARY_LIMIT: usize = 72;

pub struct CommitBox {
    repo: Entity<RepoStore>,
    summary: Entity<InputState>,
    description: Entity<TextareaState>,
    amend: bool,
    signoff: bool,
    /// A commit was sent and hasn't finished.
    committing: bool,
    /// The last commit's message, put in the fields for amending.
    amend_text: Option<String>,
    _amend_read: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl CommitBox {
    pub fn new(repo: Entity<RepoStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let summary = cx.new(|cx| InputState::new(window, cx));
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 10)
                .placeholder("Description")
        });
        let subscriptions = vec![
            cx.subscribe_in(
                &summary,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => this.commit(window, cx),
                    // Enter ends the summary line: on to the description.
                    InputEvent::PressEnter { .. } => {
                        this.description
                            .update(cx, |description, cx| description.focus(window, cx));
                    }
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &description,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => this.commit(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &repo,
                window,
                |this, _, event: &WriteFinished, window, cx| {
                    this.write_finished(event, window, cx);
                },
            ),
            cx.observe(&repo, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            repo,
            summary,
            description,
            amend: false,
            signoff: false,
            committing: false,
            amend_text: None,
            _amend_read: None,
            _subscriptions: subscriptions,
        };
        this.update_placeholder(window, cx);
        this
    }

    /// The message as git gets it: the summary, then a blank line and the
    /// description when there is one.
    pub fn message(&self, cx: &App) -> String {
        let summary = self.summary.read(cx).value();
        let description = self.description.read(cx).value();
        let (summary, description) = (summary.trim(), description.trim_end());
        if description.trim().is_empty() {
            summary.to_owned()
        } else {
            format!("{summary}\n\n{description}")
        }
    }

    /// Puts `text` in the fields: its first line in the summary, the rest
    /// in the description.
    pub fn set_message(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (summary, description) = split_message(text);
        self.summary
            .update(cx, |field, cx| field.set_value(summary, window, cx));
        self.description
            .update(cx, |field, cx| field.set_value(description, window, cx));
    }

    #[cfg(test)]
    pub fn amending(&self) -> bool {
        self.amend
    }

    /// Why the box can't commit right now, in words for the button's
    /// tooltip; `None` when it can.
    pub fn blocker(&self, cx: &App) -> Option<&'static str> {
        let store = self.repo.read(cx);
        if self.committing {
            Some("Committing…")
        } else if self.summary.read(cx).value().trim().is_empty() {
            Some("Write a summary first")
        } else if self.amend {
            let unborn = store
                .info()
                .is_none_or(|info| matches!(info.head, Head::Unborn { .. }));
            unborn.then_some("There is no commit to amend yet")
        } else {
            (!store.has_staged()).then_some("Stage some changes to commit")
        }
    }

    /// Commits what is staged with the message, if it can.
    pub fn commit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.blocker(cx).is_some() {
            return;
        }
        self.committing = true;
        let write = GitWrite::Commit {
            message: self.message(cx),
            options: CommitOptions {
                amend: self.amend,
                signoff: self.signoff,
            },
        };
        self.repo.update(cx, |repo, cx| repo.write(write, cx));
        cx.notify();
    }

    /// Turns Amend on (filling empty fields with the last commit's message)
    /// or off (taking that message out again if it wasn't changed).
    pub fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = !self.amend;
        self.update_placeholder(window, cx);
        cx.notify();
        if !self.amend {
            self._amend_read = None;
            if let Some(text) = self.amend_text.take()
                && self.message(cx) == text.trim_end()
            {
                self.set_message("", window, cx);
            }
            return;
        }
        if !self.message(cx).trim().is_empty() {
            return;
        }
        let Some(info) = self.repo.read(cx).info().cloned() else {
            return;
        };
        let Some(head) = info.head.commit() else {
            return;
        };
        let read = cx.background_spawn(async move { read_message(&info, head) });
        self._amend_read = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(text) = read.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                if this.amend && this.message(cx).trim().is_empty() {
                    this.set_message(&text, window, cx);
                    this.amend_text = Some(text);
                }
            })
            .ok();
        }));
    }

    pub fn toggle_signoff(&mut self, cx: &mut Context<Self>) {
        self.signoff = !self.signoff;
        cx.notify();
    }

    /// A commit went through (empty the fields) or didn't (keep them).
    fn write_finished(
        &mut self,
        event: &WriteFinished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let GitWrite::Commit { message, .. } = &event.write else {
            return;
        };
        self.committing = false;
        if event.error.is_none() {
            self.amend = false;
            self.amend_text = None;
            // Text typed while git was committing is the next message.
            if self.message(cx) == *message {
                self.set_message("", window, cx);
            }
            self.update_placeholder(window, cx);
        }
        cx.notify();
    }

    fn update_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = if self.amend {
            "Amended summary"
        } else {
            "Summary"
        };
        self.summary.update(cx, |summary, cx| {
            summary.set_placeholder(placeholder, window, cx)
        });
    }

    /// How many files the commit would take, for the button.
    fn staged_count(&self, cx: &App) -> usize {
        self.repo
            .read(cx)
            .status()
            .map_or(0, |status| status.staged().count())
    }
}

/// A message's first line, and the rest without the blank lines after it.
fn split_message(text: &str) -> (String, String) {
    let text = text.trim_end();
    match text.split_once('\n') {
        Some((summary, rest)) => (
            summary.trim_end().to_owned(),
            rest.trim_start_matches(['\n', '\r']).to_owned(),
        ),
        None => (text.to_owned(), String::new()),
    }
}

/// A small on/off control under the message, such as Amend. Uses the shared
/// switch component with its label beside it.
fn toggle_chip(
    id: &'static str,
    label: &'static str,
    tooltip: &'static str,
    on: bool,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    use gpui_kit::component::tooltip::Tooltip;
    h_flex()
        .id(id)
        .gap(space::s1())
        .items_center()
        .flex_shrink_0()
        .cursor_pointer()
        .child(ui::switch(id, on, label))
        .child(
            div()
                .text_size(text::xs())
                .text_color(if on {
                    color::text()
                } else {
                    color::text_tertiary()
                })
                .child(label),
        )
        .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
}

impl Render for CommitBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let blocker = self.blocker(cx);
        let staged = self.staged_count(cx);
        let label: SharedString = match (self.amend, staged) {
            (true, _) => "Amend".into(),
            (false, 0) => "Commit".into(),
            (false, 1) => "Commit 1 file".into(),
            (false, n) => format!("Commit {n} files").into(),
        };
        let length = self.summary.read(cx).value().chars().count();
        let focused = self.summary.focus_handle(cx).is_focused(window)
            || self.description.focus_handle(cx).is_focused(window);
        let card = v_flex()
            .rounded(radius::LG)
            .border_1()
            .bg(color::panel())
            .overflow_hidden()
            .child(
                h_flex()
                    .pl(space::s1())
                    .pr(space::s2())
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .child(Input::new(&self.summary).appearance(false)),
                    )
                    .when(length > 0, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_size(text::xs())
                                .text_color(if length > SUMMARY_LIMIT {
                                    color::warning()
                                } else {
                                    color::text_tertiary()
                                })
                                .child(format!("{length}/{SUMMARY_LIMIT}")),
                        )
                    }),
            )
            .child(
                div()
                    .h(size::hairline())
                    .mx(space::s2())
                    .bg(color::border_subtle()),
            )
            .child(
                div()
                    .px(space::s1())
                    .text_color(color::text_secondary())
                    .child(Textarea::new(&self.description).appearance(false).small()),
            )
            .child(
                h_flex()
                    .px(space::s2())
                    .pb(space::s2())
                    .gap(space::s1())
                    .items_center()
                    .child(
                        toggle_chip(
                            "scm-amend",
                            "Amend",
                            "Rewrite the last commit with what is staged",
                            self.amend,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_amend(window, cx))),
                    )
                    .child(
                        toggle_chip(
                            "scm-signoff",
                            "Sign off",
                            "Add a Signed-off-by line",
                            self.signoff,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_signoff(cx))),
                    ),
            )
            .with_spring("commit-box-edge", snap(on(focused)), |card, v| {
                card.border_color(mix(
                    color::border_subtle(),
                    color::accent(),
                    0.45 * v.clamp(0., 1.),
                ))
            });
        v_flex()
            .flex_shrink_0()
            .mx(size::panel_inset())
            .mb(space::s2())
            .gap(space::s2())
            .child(card)
            // The reason lives under the box, not only in the button's
            // tooltip, so a grey Commit button explains itself at rest.
            .when(blocker.is_some(), |col| {
                col.child(
                    div()
                        .px(space::s2())
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(blocker.unwrap_or_default()),
                )
            })
            .child(
                Button::new("scm-commit")
                    .label(label)
                    .icon(IconName::Check)
                    .primary()
                    .small()
                    .w_full()
                    .disabled(blocker.is_some())
                    .tooltip(blocker.unwrap_or("Commit what is staged (Ctrl+Enter)"))
                    .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::split_message;

    #[test]
    fn a_message_splits_into_summary_and_description() {
        assert_eq!(
            split_message("Fix the thing\n\nIt was broken.\n"),
            ("Fix the thing".to_owned(), "It was broken.".to_owned())
        );
        assert_eq!(
            split_message("One line"),
            ("One line".to_owned(), String::new())
        );
    }
}
