//! Dialogs for text prompts, confirmations, and alerts.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Focusable as _, SharedString, Window, div, px};

use super::dialog::{
    CONFIRM_WIDTH, DIALOG_WIDTH, confirmation_card, dialog_frame, dialog_primary_button,
    dialog_secondary_button, question_card, styled_dialog,
};
use crate::ui::tokens::{color, space, text};

/// One input of a [`text_prompt`].
pub struct PromptField {
    pub label: SharedString,
    pub placeholder: SharedString,
    /// What it starts with.
    pub value: String,
    /// OK does nothing while this is empty.
    pub required: bool,
    /// Shown as dots: a token or password.
    pub secret: bool,
}

impl PromptField {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            placeholder: SharedString::default(),
            value: String::new(),
            required: true,
            secret: false,
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self
    }

    pub fn optional(mut self) -> Self {
        self.required = false;
        self
    }

    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }
}

/// Opens the dialog. `on_ok` gets the fields' values, trimmed, in order.
pub fn text_prompt(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    ok: impl Into<SharedString>,
    fields: Vec<PromptField>,
    on_ok: impl Fn(Vec<String>, &mut Window, &mut App) + 'static,
) {
    let inputs: Rc<Vec<(PromptField, Entity<InputState>)>> = Rc::new(
        fields
            .into_iter()
            .map(|field| {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(field.placeholder.clone())
                        .default_value(field.value.clone())
                        .masked(field.secret)
                });
                (field, state)
            })
            .collect(),
    );
    let on_ok = Rc::new(on_ok);
    // Why the last submit was refused, shown under the fields; empty when
    // nothing is wrong. A refused submit never fails silently.
    let error: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let submit = Rc::new({
        let inputs = inputs.clone();
        let error = error.clone();
        move |window: &mut Window, cx: &mut App| -> bool {
            let values: Vec<String> = inputs
                .iter()
                .map(|(_, state)| state.read(cx).value().trim().to_owned())
                .collect();
            let missing = inputs
                .iter()
                .zip(&values)
                .find(|((field, _), value)| field.required && value.is_empty());
            if let Some(((field, state), _)) = missing {
                *error.borrow_mut() = format!("{} is required.", field.label);
                state.focus_handle(cx).focus(window, cx);
                window.refresh();
                return false;
            }
            error.borrow_mut().clear();
            on_ok(values, window, cx);
            true
        }
    });
    let (title, ok): (SharedString, SharedString) = (title.into(), ok.into());
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false)
            && let Some((_, state)) = inputs.first()
        {
            state.focus_handle(cx).focus(window, cx);
        }
        let (on_enter, on_button) = (submit.clone(), submit.clone());
        let error_text = error.borrow().clone();
        let body = v_flex()
            .gap(space::s3())
            .children(inputs.iter().map(|(field, state)| {
                v_flex()
                    .gap(px(5.))
                    .child(
                        h_flex()
                            .gap(space::s1())
                            .items_center()
                            .child(
                                div()
                                    .text_size(text::xs())
                                    .text_color(color::text_secondary())
                                    .child(field.label.clone()),
                            )
                            .when(field.required, |label| {
                                label.child(
                                    div()
                                        .text_size(text::xs())
                                        .text_color(color::danger())
                                        .child("*"),
                                )
                            })
                            .when(!field.required, |label| {
                                label.child(
                                    div()
                                        .text_size(text::xs())
                                        .text_color(color::text_tertiary())
                                        .child("(optional)"),
                                )
                            }),
                    )
                    .child(super::field::field(state, cx))
            }))
            .when(!error_text.is_empty(), |body| {
                body.child(
                    div()
                        .text_size(text::xs())
                        .text_color(color::danger())
                        .child(error_text),
                )
            });
        let footer = h_flex()
            .w_full()
            .items_center()
            .justify_end()
            .gap(space::s2())
            .child(dialog_secondary_button(
                "prompt-cancel",
                "Cancel",
                |_, window, cx| window.close_dialog(cx),
            ))
            .child(dialog_primary_button(
                "prompt-ok",
                ok.clone(),
                move |_, window, cx| {
                    if on_button(window, cx) {
                        window.close_dialog(cx);
                    }
                },
            ));
        styled_dialog(dialog, DIALOG_WIDTH)
            .on_ok(move |_, window, cx| on_enter(window, cx))
            .child(dialog_frame(
                title.clone(),
                None,
                body,
                footer,
                |_, window, cx| window.close_dialog(cx),
            ))
    });
}

/// Asks a yes-or-no question using openAE's compact confirmation card.
/// `on_ok` runs on yes; `danger` colors the yes button red.
pub fn confirm(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    ok: impl Into<SharedString>,
    danger: bool,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) {
    let body = body.into();
    let question = Question {
        title: title.into(),
        body: Rc::new(move |_| body.clone()),
        choice: None,
        ok: ok.into(),
        danger,
    };
    ask(window, cx, question, move |_, window, cx| on_ok(window, cx));
}

/// Like [`confirm`] in red, with a checkbox to go further. It starts unticked;
/// `body` and `on_ok` get whether it is ticked.
pub fn confirm_with_choice(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Fn(bool) -> SharedString + 'static,
    choice: impl Into<SharedString>,
    ok: impl Into<SharedString>,
    on_ok: impl Fn(bool, &mut Window, &mut App) + 'static,
) {
    let question = Question {
        title: title.into(),
        body: Rc::new(body),
        choice: Some(choice.into()),
        ok: ok.into(),
        danger: true,
    };
    ask(window, cx, question, on_ok);
}

/// One way out of a [`decide`] dialog: its button, and what that does.
pub type Answer = (SharedString, Rc<dyn Fn(&mut Window, &mut App)>);

/// Tells the user of something with two ways on, besides leaving it: the
/// `first`, which Enter takes, and the `second`.
pub fn decide(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    first: Answer,
    second: Option<Answer>,
) {
    let (title, body): (SharedString, SharedString) = (title.into(), body.into());
    window.open_dialog(cx, move |dialog, _, _| {
        let on_enter = first.1.clone();
        let (first_label, on_first) = first.clone();
        let mut answers = vec![dialog_secondary_button(
            "decide-cancel",
            "Cancel",
            |_, window, cx| window.close_dialog(cx),
        )];
        answers.extend(second.clone().map(|(label, act)| {
            dialog_secondary_button("decide-second", label, move |_, window, cx| {
                window.close_dialog(cx);
                act(window, cx);
            })
        }));
        answers.push(dialog_primary_button(
            "decide-first",
            first_label,
            move |_, window, cx| {
                window.close_dialog(cx);
                on_first(window, cx);
            },
        ));
        styled_dialog(dialog, DIALOG_WIDTH)
            .on_ok(move |_, window, cx| {
                on_enter(window, cx);
                true
            })
            .child(question_card(title.clone(), body.clone(), None, answers))
    });
}

struct Question {
    title: SharedString,
    /// What it says while its choice is ticked or not.
    body: Rc<dyn Fn(bool) -> SharedString>,
    choice: Option<SharedString>,
    ok: SharedString,
    danger: bool,
}

fn ask(
    window: &mut Window,
    cx: &mut App,
    question: Question,
    on_ok: impl Fn(bool, &mut Window, &mut App) + 'static,
) {
    let on_ok = Rc::new(on_ok);
    let ticked = Rc::new(Cell::new(false));
    window.open_dialog(cx, move |dialog, _, _| {
        let danger = question.danger;
        let (on_enter, on_ok) = (on_ok.clone(), on_ok.clone());
        let (enter_ticked, ok_ticked) = (ticked.clone(), ticked.clone());
        let choice = question.choice.clone().map(|label| {
            let ticked = ticked.clone();
            Checkbox::new("confirmation-choice")
                .label(label)
                .checked(ticked.get())
                .on_click(move |checked, window, _| {
                    ticked.set(*checked);
                    window.refresh();
                })
                .into_any_element()
        });
        styled_dialog(dialog, CONFIRM_WIDTH)
            .on_ok(move |_, window, cx| {
                // Enter must never fire a destructive confirm; on a danger
                // dialog it acts as Cancel (the red button is click-only).
                if danger {
                    window.close_dialog(cx);
                } else {
                    on_enter(enter_ticked.get(), window, cx);
                }
                true
            })
            .child(confirmation_card(
                question.title.clone(),
                (question.body)(ticked.get()),
                choice,
                Some((
                    "Cancel".into(),
                    |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                        window.close_dialog(cx)
                    },
                )),
                question.ok.clone(),
                danger,
                move |_, window, cx| {
                    on_ok(ok_ticked.get(), window, cx);
                    window.close_dialog(cx);
                },
            ))
    });
}

/// Shows a single-button notice using openAE's compact confirmation card.
pub fn alert(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    ok: impl Into<SharedString>,
) {
    alert_inner(window, cx, title, body, ok, false);
}

/// Like [`alert`], but the button is danger-red: for errors, so they don't
/// read as neutral information.
pub fn alert_error(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    ok: impl Into<SharedString>,
) {
    alert_inner(window, cx, title, body, ok, true);
}

fn alert_inner(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    ok: impl Into<SharedString>,
    danger: bool,
) {
    let (title, body, ok): (SharedString, SharedString, SharedString) =
        (title.into(), body.into(), ok.into());
    window.open_dialog(cx, move |dialog, _, _| {
        styled_dialog(dialog, CONFIRM_WIDTH)
            .on_ok(|_, _, _| true)
            .child(confirmation_card(
                title.clone(),
                body.clone(),
                None,
                None::<(
                    SharedString,
                    fn(&gpui_kit::ClickEvent, &mut Window, &mut App),
                )>,
                ok.clone(),
                danger,
                |_, window, cx| window.close_dialog(cx),
            ))
    });
}
