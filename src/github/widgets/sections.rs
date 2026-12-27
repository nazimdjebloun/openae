//! What holds other things: the card, the label over a group, the banner
//! for something that needs a look, and what a list says when it is empty.

use gpui_kit::base::ScrollBounce;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, ClickEvent, Div, FontWeight, MouseButton, MouseDownEvent,
    Pixels, Rgba, ScrollHandle, SharedString, Window, canvas, div, ease_out_quint, px,
};

use crate::ui::glyph::{Glyph, glyph, once, ongoing};
use crate::ui::tokens;
use crate::ui::{self, Button, color, count_pill, radius, size, space, text};

/// A hairline card, the same as a changed file's.
pub(crate) fn framed() -> Div {
    v_flex()
        .min_w_0()
        .rounded(radius::LG)
        .border_1()
        .border_color(color::border_subtle())
        .bg(color::panel())
        .overflow_hidden()
}

/// Rows inside one card, with a hairline between them. The outer rows take
/// the card's corners, so their hover fill follows it.
pub(crate) fn ruled<E>(rows: Vec<E>) -> Div
where
    E: Styled + IntoElement + 'static,
{
    let last = rows.len().saturating_sub(1);
    framed()
        .w_full()
        .children(rows.into_iter().enumerate().map(move |(ix, row)| {
            div()
                .w_full()
                .when(ix > 0, |line| {
                    line.border_t_1().border_color(color::border_subtle())
                })
                .child(
                    row.when(ix == 0, |row| row.rounded_t(radius::LG))
                        .when(ix == last, |row| row.rounded_b(radius::LG)),
                )
        }))
}

/// The label over a group of rows or cards, with how many there are.
pub(crate) fn group_label(label: impl Into<SharedString>, count: usize, tint: Rgba) -> Div {
    h_flex()
        .flex_shrink_0()
        .h(size::control_sm())
        .gap(space::s2())
        .items_center()
        .text_size(text::xs())
        .font_weight(FontWeight::MEDIUM)
        .text_color(color::text_secondary())
        .child(label.into())
        .child(count_pill(count, tint))
}

/// Something that needs a look: `mark` and words on a wash of `tint` that
/// flashes as it arrives, then settles.
pub(crate) fn banner(
    id: impl Into<SharedString>,
    tint: Rgba,
    mark: AnyElement,
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    action: Option<AnyElement>,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .px(space::s3())
        .py(space::s2())
        .gap(space::s3())
        .items_center()
        .rounded(radius::LG)
        .child(mark)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(text::sm())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text())
                        .child(title.into()),
                )
                .children(detail.map(|detail| {
                    div()
                        .text_size(text::xs())
                        .text_color(color::text_secondary())
                        .child(detail)
                })),
        )
        .children(action)
        .with_animation(
            id.into(),
            once(700).with_easing(ease_out_quint()),
            move |banner, t| banner.bg(tint.opacity(0.24 - 0.14 * t)),
        )
        .into_any_element()
}

/// The line over a page whose reads failed (`error`) or take long, with the
/// way to ask anew. `None` when all is well.
pub(crate) fn trouble(
    error: Option<SharedString>,
    slow: bool,
    ask_again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let words = error.or_else(|| slow.then(|| "GitHub is slow".into()))?;
    Some(
        ui::note_line(words)
            .child(
                Button::new("ask-again")
                    .label("Try again")
                    .retry()
                    .ghost()
                    .xsmall()
                    .on_click(ask_again),
            )
            .into_any_element(),
    )
}

/// What a list or a page says when there is nothing to list. A title that
/// ends in `…` is something still going on.
pub(crate) fn placeholder(
    kind: Glyph,
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    action: Option<AnyElement>,
) -> AnyElement {
    let title = title.into();
    let words = if title.ends_with('…') {
        ongoing(title, color::text_tertiary())
    } else {
        div()
            .text_center()
            .text_color(color::text())
            .child(title)
            .into_any_element()
    };
    v_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .px(space::s6())
        .py(space::s6())
        .gap(space::s3())
        .child(
            div()
                .flex_shrink_0()
                .size(tokens::github::BLANK_MARK)
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius::LG)
                .bg(color::hover())
                .child(glyph(
                    ("placeholder", kind.key()),
                    kind,
                    18.,
                    color::text_secondary(),
                )),
        )
        .child(
            v_flex()
                .items_center()
                .gap(space::s1())
                .text_size(text::sm())
                .child(div().font_weight(FontWeight::MEDIUM).child(words))
                .children(detail.map(|detail| {
                    div()
                        .max_w(tokens::github::BLANK_WIDTH)
                        .text_center()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(detail)
                })),
        )
        .children(action)
        .into_any_element()
}

/// A tab's scrolling body: `content` in a centered column no wider than
/// `width`, with the scrollbar at the tab's own edge.
pub(crate) fn page(
    id: &'static str,
    scroll: &ScrollHandle,
    width: f32,
    content: impl IntoElement,
) -> AnyElement {
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        // Gives the wheel to whatever scrolls inside it first, and hands it
        // on at its own edges.
        .child(ScrollBounce::new(
            SharedString::from(format!("{id}-wheel")),
            scroll,
            div()
                .id(id)
                // Pinned to the box around it: a percentage height would
                // grow to the content here, and leave nothing to scroll.
                .absolute()
                .inset_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .flex()
                .flex_col()
                .items_center()
                .on_mouse_down(MouseButton::Middle, {
                    let pan = scroll.clone();
                    move |event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        ui::scroll_pan::begin(event, &pan, window);
                    }
                })
                .child(
                    v_flex()
                        .w_full()
                        .flex_shrink_0()
                        .max_w(px(width))
                        .pl(space::s4())
                        .pr(space::s4().max(size::scrollbar_lane()))
                        .py(space::s4())
                        .child(content),
                ),
        ))
        .child(
            div().absolute().inset_0().child(
                Scrollbar::vertical(scroll)
                    .viewport_from_layout()
                    .mode(ScrollbarMode::Always),
            ),
        )
        .into_any_element()
}

/// Measures the box it is put in, for layouts that change with the room
/// they have.
pub(crate) fn width_of(on_width: impl Fn(Pixels, &mut Window, &mut App) + 'static) -> AnyElement {
    canvas(
        move |bounds, window, cx| on_width(bounds.size.width, window, cx),
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}
