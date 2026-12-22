//! Numbers that move when they change, and the checkbox that draws its mark.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnimationExt as _, AnyElement, Div, ElementId, FontWeight, div, px};

use crate::ui::glyph::{check, drawing, on, pop, swap};
use crate::ui::tokens::{color, radius, text};

/// A number that rises into place when it changes. `id` tells numbers in the
/// same place apart.
pub fn rolling(id: &str, value: impl ToString) -> AnyElement {
    let value = value.to_string();
    swap(format!("{id}-{value}"), value)
}

/// Lines added and removed, each rolling when it changes.
pub fn line_counts(id: &str, added: usize, removed: usize) -> Div {
    h_flex()
        .flex_shrink_0()
        .gap(px(6.))
        .text_size(text::xs())
        .font_weight(FontWeight::MEDIUM)
        .child(
            div()
                .text_color(color::git_added())
                .child(rolling(&format!("{id}-added"), format!("+{added}"))),
        )
        .child(
            div()
                .text_color(color::git_deleted())
                .child(rolling(&format!("{id}-removed"), format!("−{removed}"))),
        )
}

/// How much of something is picked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Picked {
    None,
    Some,
    All,
}

/// A checkbox that draws its mark: a dash for part, a check for all. It only
/// draws; the caller makes the row or the slot around it clickable.
pub fn check_box(id: impl Into<ElementId>, picked: Picked) -> AnyElement {
    let all = picked == Picked::All;
    div()
        .flex_shrink_0()
        .size(px(15.))
        .rounded(radius::SM)
        .border_1()
        .border_color(if picked == Picked::None {
            color::text_tertiary().opacity(0.6)
        } else {
            color::transparent()
        })
        .with_spring(id, pop(on(picked != Picked::None)), move |slot, v| {
            slot.bg(color::accent().opacity(v.clamp(0., 1.)))
                .child(drawing(color::on_accent(), move |pen| {
                    if all {
                        check(pen, v);
                    } else {
                        pen.trace(&[(5., 8.), (11., 8.)], v, 1.8, 1.);
                    }
                }))
        })
        .into_any_element()
}
