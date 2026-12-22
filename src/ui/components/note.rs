use gpui_kit::prelude::*;
use gpui_kit::{Div, SharedString, Stateful, div, px};

use crate::ui::glyph::{Glyph, glyph, shimmer};
use crate::ui::tokens::{color, radius, space, text};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, h_flex};

/// One line of muted, centered text, for loading and empty notes. A message
/// that ends in an ellipsis is about something still going on, so it moves:
/// a reading glyph, and a light passing over the words.
pub fn note(message: impl Into<SharedString>) -> Div {
    let message = message.into();
    let row = h_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(space::s2())
        .px(space::s6())
        .text_size(text::sm())
        .text_color(color::text_secondary());
    match message.strip_suffix('…') {
        Some(words) => row
            .child(glyph(
                "note-glyph",
                Glyph::Read,
                16.,
                color::text_secondary(),
            ))
            .child(shimmer(
                "note-words",
                words.to_owned(),
                color::text_tertiary(),
                color::text(),
                0.,
            )),
        None => row.child(message),
    }
}

/// Like [`note`], but for failures: a danger mark beside the reason, so an
/// error never reads as a loading state.
pub fn note_error(message: impl Into<SharedString>) -> Div {
    h_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(space::s2())
        .px(space::s6())
        .text_size(text::sm())
        .text_color(color::text())
        .child(glyph("note-error", Glyph::Error, 16., color::danger()))
        .child(div().min_w_0().child(message.into()))
}

/// A one-line warning above a list, such as the explorer's when changes on
/// disk aren't being watched. The full text shows on hover. Add the button
/// that fixes it, when there is one, as its last child.
pub fn note_line(message: SharedString) -> Stateful<Div> {
    h_flex()
        .id("note-line")
        .flex_shrink_0()
        .min_h(px(30.))
        .mx(space::s2())
        .my(space::s1())
        .pl(px(10.))
        .pr(space::s1())
        .gap(space::s2())
        .items_center()
        .rounded(radius::MENU)
        .bg(color::warning().opacity(0.1))
        .text_size(text::xs())
        .text_color(color::text())
        .child(
            Icon::new(IconName::TriangleAlert)
                .size(px(13.))
                .flex_shrink_0()
                .text_color(color::warning()),
        )
        .child(div().flex_1().min_w_0().truncate().child(message.clone()))
        .tooltip(move |window, cx| Tooltip::new(message.clone()).build(window, cx))
}
