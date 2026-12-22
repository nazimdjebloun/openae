use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, div};

use crate::ui::tokens::{color, size, space, text};

/// A panel header: a small-caps label on the left. Add actions as children;
/// they line up on the right.
pub fn section_header(label: &'static str) -> Div {
    h_flex()
        .h(size::tab_strip())
        .flex_shrink_0()
        .items_center()
        .gap(space::s1())
        .pl(space::s3())
        // Equal to the gap above and below a 20 px action in this height.
        .pr(size::header_action_inset())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::xs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text_secondary())
                .child(label),
        )
}
