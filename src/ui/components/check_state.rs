//! How a check state looks, in one place: the tint every surface uses
//! (a run row, a tab's icon, the title bar's dot, the rail badge) and
//! the state's mark drawn in it.

use forge::CheckState;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Pixels, Rgba};

use super::chip::{mark_chip, state_chip};
use crate::ui::glyph::{Glyph, glyph, resting};
use crate::ui::tokens::color;

/// The state in the status colors: success, danger, warning; nothing
/// reported stays tertiary.
pub fn check_tint(state: CheckState) -> Rgba {
    match state {
        CheckState::Success => color::success(),
        CheckState::Failure => color::danger(),
        CheckState::Pending => color::warning(),
        CheckState::None => color::text_tertiary(),
    }
}

fn check_glyph(state: CheckState) -> Glyph {
    match state {
        CheckState::Success => Glyph::Done,
        CheckState::Failure => Glyph::Error,
        CheckState::Pending => Glyph::Spin,
        CheckState::None => Glyph::Queued,
    }
}

/// The state's mark at `size`, tinted. Only a check still going moves: a
/// list of finished ones would never sit still.
pub fn check_state_icon(state: CheckState, size: Pixels) -> AnyElement {
    let (kind, tint, size) = (check_glyph(state), check_tint(state), size.into());
    if state == CheckState::Pending {
        glyph("check-state", kind, size, tint)
    } else {
        resting(kind, size, tint).into_any_element()
    }
}

/// A run's verdict as a chip: Successful, Failed, Pending, in the state's
/// color with its mark. `label`'s first letter is capitalized.
pub fn status_chip(label: &str, state: CheckState) -> AnyElement {
    let mut words = label.chars();
    let label = match words.next() {
        Some(first) => first.to_uppercase().collect::<String>() + words.as_str(),
        None => String::new(),
    };
    let (kind, tint) = (check_glyph(state), check_tint(state));
    if state == CheckState::Failure {
        // Lists show many of these; a failure says so without moving.
        mark_chip(label, resting(kind, 13., tint), tint)
    } else {
        state_chip("status-chip", label, kind, tint)
    }
}
