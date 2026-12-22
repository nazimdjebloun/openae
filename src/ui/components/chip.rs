//! Small labels and counters. Every badge in the app is one shape: a quiet
//! fill, a mark, and words in the mark's color. The mark is a dot, an icon,
//! or an animated glyph for a state that can change.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, ElementId, FontWeight, Hsla, Rgba, SharedString, div, px};

use crate::ui::glyph::{Glyph, glyph, swap};
use crate::ui::tokens::{color, radius, size, space, text};

/// The shape every chip shares; the mark and the words go inside.
fn frame(tint: Rgba) -> Div {
    h_flex()
        .h(size::label_pill())
        .max_w(px(180.))
        .flex_shrink_0()
        .px(space::s2())
        .gap(px(5.))
        .items_center()
        .rounded(radius::MD)
        .bg(color::hover())
        .text_size(text::xs())
        .font_weight(FontWeight::MEDIUM)
        .text_color(tint)
}

fn words(label: SharedString) -> Div {
    div().min_w_0().truncate().child(label)
}

/// `label` in `tint`, with a dot in the same color before it.
pub fn chip(label: impl Into<SharedString>, tint: impl Into<Hsla>) -> AnyElement {
    let tint: Rgba = tint.into().into();
    dot_chip(label, tint, tint)
}

/// A [`chip`] whose words take their own `ink`, for a color that came from
/// outside the theme and may not read as text.
pub fn dot_chip(label: impl Into<SharedString>, tint: Rgba, ink: Rgba) -> AnyElement {
    frame(ink)
        .child(div().flex_shrink_0().size(px(6.)).rounded_full().bg(tint))
        .child(words(label.into()))
        .into_any_element()
}

/// A [`chip`] whose mark is an icon, such as a branch or tag label.
pub fn wash_chip(
    label: impl Into<SharedString>,
    tint: impl Into<Hsla>,
    icon: Option<IconName>,
) -> AnyElement {
    let Some(icon) = icon else {
        return chip(label, tint);
    };
    let tint: Rgba = tint.into().into();
    frame(tint)
        .child(
            Icon::new(icon)
                .size(px(12.))
                .flex_shrink_0()
                .text_color(tint),
        )
        .child(words(label.into()))
        .into_any_element()
}

/// A [`chip`] whose mark is an animated glyph, for a state that changes. The
/// words roll over when they do.
pub fn state_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Glyph,
    tint: Rgba,
) -> AnyElement {
    let label = label.into();
    frame(tint)
        .id(id)
        .pl(px(6.))
        .child(glyph(("state-chip", kind.key()), kind, 13., tint))
        .child(swap(format!("state-chip-{label}"), words(label)))
        .into_any_element()
}

/// A [`chip`] around any small `mark`.
pub fn mark_chip(label: impl Into<SharedString>, mark: impl IntoElement, tint: Rgba) -> AnyElement {
    frame(tint)
        .pl(px(6.))
        .child(mark)
        .child(words(label.into()))
        .into_any_element()
}

/// The number beside a group's or section's title. It rolls when it changes.
pub fn count_pill(count: usize, tint: Rgba) -> Div {
    let label = if count > 999 {
        "999+".to_owned()
    } else {
        count.to_string()
    };
    div()
        .flex_shrink_0()
        .h(px(16.))
        .min_w(px(18.))
        .px(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .bg(color::hover())
        .text_size(text::xs())
        .font_weight(FontWeight::MEDIUM)
        .text_color(tint)
        .child(swap(format!("count-{label}"), label))
}
