//! The line a step of work is on, in the transcript and in the activity
//! panel: a glyph, then words, tied to the next step.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Div, div, px};

use crate::ui::{color, size, space, text, tight};

/// The size of a step's glyph.
pub const MARK: f32 = 15.;

/// The line every step is on: a glyph, then words.
pub fn step_line() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .h(size::chat_tool_row())
        .flex_shrink_0()
        .px(space::s2())
        .gap(space::s2())
        .items_center()
        .text_size(text::sm())
}

/// One step, tied to the next when it is `joined` to one. The line runs on
/// past whatever the step has unfolded.
pub fn step(joined: bool) -> Div {
    let row = size::chat_tool_row();
    let reach = (row - px(MARK)) / 2. - tight::XS;
    v_flex()
        .relative()
        .w_full()
        .min_w_0()
        .children(joined.then(|| {
            div()
                .absolute()
                .left(space::s2() + px(MARK / 2.) - size::hairline() / 2.)
                .top(row - reach)
                .bottom(-reach)
                .w(size::hairline())
                .bg(color::border())
        }))
}

pub fn quiet_time(time: String) -> Div {
    div()
        .flex_shrink_0()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .child(time)
}
