//! openAE's reusable dialog component built on `gpui_kit::component::dialog::Dialog`.

use gpui_kit::assets::IconName;
use gpui_kit::component::dialog::{Dialog, DialogEntrance};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Div, FontWeight, SharedString, Window, div, px};

use crate::ui::tokens::{color, radius, space, text};

use super::Button;

/// Width of compact confirmation and alert cards.
pub const CONFIRM_WIDTH: f32 = 380.;

/// Width of standard form dialogs.
pub const DIALOG_WIDTH: f32 = 440.;

/// Applies openAE's shared card styling to a `gpui_kit` [`Dialog`].
///
/// The card sits in the middle of the window and settles the last few pixels
/// into place as it fades in.
pub fn styled_dialog(dialog: Dialog, width: f32) -> Dialog {
    dialog
        .w(px(width))
        .centered()
        .entrance(DialogEntrance::FadeSlide)
        .p_0()
        .bg(color::dialog())
        .border_1()
        .border_color(color::border())
        .rounded(radius::XL)
        .overflow_hidden()
        .shadow_lg()
        .close_button(false)
        .overlay(true)
}

/// The band under a dialog's body that holds its buttons: a step darker than
/// the card, behind a hairline, its buttons on the right.
fn footer_band() -> Div {
    h_flex()
        .w_full()
        .px(space::s4())
        .py(space::s3())
        .gap(space::s2())
        .items_center()
        .justify_end()
        .border_t_1()
        .border_color(color::border_subtle())
        .bg(color::sunken())
        .rounded_b(radius::XL - px(1.))
}

fn title_line(title: SharedString) -> Div {
    div()
        .text_size(text::base())
        .font_weight(FontWeight::MEDIUM)
        .text_color(color::text())
        .child(title)
}

fn description_line(description: SharedString) -> Div {
    div()
        .text_size(text::sm())
        .text_color(color::text_secondary())
        .child(description)
}

/// Builds a normal dialog's inner chrome: header with title and close button,
/// optional description, body content, and the footer band with its buttons.
pub fn dialog_frame(
    title: SharedString,
    description: Option<SharedString>,
    body: impl IntoElement,
    footer: impl IntoElement,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    v_flex()
        .w_full()
        .bg(color::dialog())
        // The card's own content clips to the same corner radius as the
        // surface, so a full-width band cannot paint a square corner.
        .rounded(radius::XL)
        .overflow_hidden()
        .child(
            v_flex()
                .p(space::s4())
                .gap(space::s4())
                .child(
                    v_flex()
                        .gap(px(4.))
                        .child(
                            h_flex()
                                .w_full()
                                .h(px(20.))
                                .items_center()
                                .justify_between()
                                .gap(space::s2())
                                .child(title_line(title).flex_1().min_w_0().truncate())
                                .child(
                                    crate::ui::icon_button(
                                        "dialog-header-close",
                                        IconName::Close,
                                        "Close",
                                    )
                                    .on_click(on_close),
                                ),
                        )
                        .children(
                            description
                                .filter(|description| !description.is_empty())
                                .map(description_line),
                        ),
                )
                .child(body),
        )
        .child(footer_band().child(footer))
}

/// Builds the compact card used by confirmation and alert dialogs: what is
/// being asked, with a `choice` to make about it if there is one, and the
/// answers on the right of the footer band. A notice has no `cancel`.
pub fn confirmation_card(
    title: SharedString,
    description: SharedString,
    choice: Option<AnyElement>,
    cancel: Option<(
        SharedString,
        impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    )>,
    confirm_label: SharedString,
    danger: bool,
    on_confirm: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let cancel = cancel.map(|(label, on_cancel)| {
        Button::new("confirmation-cancel")
            .label(label)
            .secondary()
            .dialog()
            .on_click(on_cancel)
    });
    let confirm = Button::new("confirmation-confirm")
        .label(confirm_label)
        .dialog();
    let confirm = if danger {
        confirm.danger()
    } else {
        confirm.primary()
    };
    question_card(
        title,
        description,
        choice,
        cancel.into_iter().chain([confirm.on_click(on_confirm)]),
    )
}

/// The compact card with any `answers`, the main one last.
pub(super) fn question_card(
    title: SharedString,
    description: SharedString,
    choice: Option<AnyElement>,
    answers: impl IntoIterator<Item = Button>,
) -> Div {
    v_flex()
        .w_full()
        .bg(color::dialog())
        .rounded(radius::XL)
        .overflow_hidden()
        .child(
            v_flex()
                .p(space::s4())
                .gap(px(6.))
                .child(title_line(title))
                .when(!description.is_empty(), |card| {
                    card.child(description_line(description))
                })
                .children(choice.map(|choice| div().pt(space::s2()).child(choice))),
        )
        .child(footer_band().children(answers))
}

/// Secondary button for dialog footers, in the shared dialog size.
pub fn dialog_secondary_button(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .label(label)
        .secondary()
        .dialog()
        .on_click(on_click)
}

/// Primary button for dialog footers, in the shared dialog size.
pub fn dialog_primary_button(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .label(label)
        .primary()
        .dialog()
        .on_click(on_click)
}
