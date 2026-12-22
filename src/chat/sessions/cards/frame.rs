//! The two-line frame both kinds of row share, and its small parts.

use gpui_kit::base::ObservedElement;
use gpui_kit::{Div, Stateful};

use super::super::*;
use crate::ui::glyph::{on, snap};

/// The two-line frame both kinds of row share: a mark, then two lines. A
/// `centered` mark (a provider's logo) sits in the middle of the row; a state
/// glyph sits beside the title.
pub(super) fn frame(
    id: String,
    label: String,
    selected: bool,
    wash: Option<AnyElement>,
    mark: AnyElement,
    centered: bool,
    first: Div,
    second: Div,
) -> ObservedElement<Stateful<Div>> {
    let selection = SharedString::from(format!("{id}-selected"));
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .test_support()
        .relative()
        .w_full()
        .min_w_0()
        .h(size::chat_thread_row())
        .items_start()
        .px(space::s2() + space::s1())
        .py(px(6.) * (space::s1() / px(4.)))
        .gap(space::s2())
        .rounded(radius::LG)
        .cursor_pointer()
        .hover(|row| row.bg(color::hover()))
        .active(|row| row.bg(color::pressed()))
        .children(wash)
        // Over the wash, with an edge of its own: under it, a failed thread
        // looked the same open as closed.
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(radius::LG)
                .bg(color::selected())
                .border_1()
                .border_color(color::separator())
                .with_spring(selection, snap(on(selected)), |fill, v| {
                    fill.opacity(v.clamp(0., 1.))
                }),
        )
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .map(|mark| {
                    if centered {
                        mark.self_center()
                    } else {
                        mark.mt(px(1.5))
                    }
                })
                .size(px(15.))
                .flex()
                .items_center()
                .justify_center()
                .child(mark),
        )
        .child(
            v_flex()
                .relative()
                .flex_1()
                .min_w_0()
                .child(
                    first
                        .w_full()
                        .min_w_0()
                        .h(text::sm() * 1.45)
                        .gap(space::s2())
                        .items_center(),
                )
                .child(
                    second
                        .w_full()
                        .min_w_0()
                        .h(text::xs() * 1.5)
                        .gap(space::s2())
                        .items_center()
                        .text_size(text::xs()),
                ),
        )
}

/// A row's title. It says itself in full when pointed at.
pub(super) fn title_line(
    id: String,
    title: String,
    tooltip: String,
    dimmed: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(text::sm())
        .font_weight(FontWeight::MEDIUM)
        .text_color(if dimmed {
            color::text_secondary()
        } else {
            color::text()
        })
        .child(title)
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
}

pub(super) fn time_mark(id: String, time: String, tooltip: String) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .child(time)
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
}

/// A small button inside a row; its click never opens the row.
pub(super) fn row_button(
    id: String,
    name: &'static str,
    icon: Lucide,
) -> ObservedElement<Stateful<Div>> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .test_support()
        .flex_shrink_0()
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::SM)
        .text_color(color::text_secondary())
        .hover(|button| button.bg(color::selected()).text_color(color::text()))
        .active(|button| button.bg(color::pressed()))
        .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
        .child(Icon::new(icon).size(px(12.)))
}
