//! A row in a list or tree. gpui-component's `ListItem`; selection and hover
//! colors come from the theme's list tokens.

use gpui_kit::component::list::ListItem;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, ElementId, SharedString, Stateful, div, px};

use super::InteractionExt as _;
use crate::ui::tokens::{color, radius, size, space, text};

/// A two-line row for a sidebar list: a leading icon, a title, a dim
/// detail under it, and an optional badge at the end. Source Control's
/// file cards are one line; these are the GitHub panel's rows, from the
/// same tokens. Clickable: callers add `.on_click`.
pub fn two_line_row(
    id: impl Into<ElementId>,
    icon: impl IntoElement,
    title: String,
    detail: String,
    badge: Option<AnyElement>,
    selected: bool,
) -> Stateful<Div> {
    // Both lines truncate; the full text lives in the row's tooltip.
    let tip: SharedString = if detail.is_empty() {
        title.clone().into()
    } else {
        format!("{title} · {detail}").into()
    };
    h_flex()
        .id(id)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .mx(space::s1())
        .px(space::s2())
        .py(space::s1())
        .gap(space::s2())
        .rounded(radius::LG)
        // The opened item keeps the fill after the pointer leaves, so the
        // highlight reads as state — every row's box is the same size.
        .when(selected, |row| row.bg(color::selected()))
        .clickable_row()
        .child(div().flex_shrink_0().pt(px(2.)).child(icon))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(text::base())
                        .text_color(color::text())
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .truncate()
                        .child(detail),
                ),
        )
        .children(badge.map(|badge| {
            div()
                .h_full()
                .flex()
                .items_center()
                .flex_shrink_0()
                .child(badge)
                .into_any_element()
        }))
}

/// A compact row. Put its content in one `h_flex` child: `ListItem` wraps
/// its children in a single full-width box.
pub fn list_item(id: impl Into<ElementId>, selected: bool) -> ListItem {
    ListItem::new(id)
        .selected(selected)
        .h(size::row())
        .my(size::row_gap() / 2.)
        .mx(space::s1())
        .py_0()
        .px(space::s2())
        .rounded(radius::LG)
        .text_size(text::base())
}
