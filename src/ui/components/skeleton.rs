//! Bars that stand in for what is still being read, lighting up in turn.

use std::time::Duration;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Animation, AnimationExt as _, AnyElement, Div, ElementId, div, px, relative};

use crate::ui::glyph::{bump, once, still};
use crate::ui::tokens::{color, space};

/// Lets a light pass over `row`; `turn` is its place among its siblings,
/// which light up one after the other.
pub fn skeleton(id: impl Into<ElementId>, turn: usize, row: Div) -> AnyElement {
    if still() {
        return row.into_any_element();
    }
    row.with_animation(
        id,
        Animation::new(Duration::from_millis(1300)).repeat_synced(),
        move |row, t| row.opacity(0.45 + 0.55 * bump(t - 0.3 - 0.08 * (turn % 7) as f32, 0.3)),
    )
    .into_any_element()
}

/// Bars where a few lines of code will be, filling their parent. They wait a
/// moment before showing, so a quick read never flashes them.
pub fn skeleton_code() -> AnyElement {
    const WIDTHS: [f32; 4] = [0.42, 0.66, 0.54, 0.3];
    v_flex()
        .size_full()
        .justify_center()
        .px(space::s4())
        .gap(px(12.))
        .children(WIDTHS.into_iter().enumerate().map(|(line, width)| {
            skeleton(
                ("skeleton-line", line),
                line,
                div()
                    .h(px(8.))
                    .w(relative(width))
                    .rounded_full()
                    .bg(color::hover()),
            )
        }))
        .with_animation("skeleton-code", once(320), |lines, t| {
            lines.opacity((t * 2. - 1.).max(0.))
        })
        .into_any_element()
}
