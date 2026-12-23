//! How far a set of checks or steps got, at a glance.

use std::time::Duration;

use forge::{CheckSummary, JobStep};
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Animation, AnimationExt as _, AnyElement, SharedString, div, relative};

use super::verdict;
use crate::ui::color;
use crate::ui::glyph::{bump, snap, still};
use crate::ui::tight;
use crate::ui::tokens;

/// A thin bar split between what failed, runs, passed and was skipped. The
/// parts slide as checks land.
pub(crate) fn check_meter(id: &str, summary: &CheckSummary) -> AnyElement {
    let total = summary.total().max(1) as f32;
    let parts = [
        (summary.failed, color::danger()),
        (summary.pending, color::warning()),
        (summary.passed, color::success()),
        (summary.skipped, color::text_tertiary().opacity(0.5)),
    ];
    h_flex()
        .w_full()
        .h(tokens::github::METER)
        .rounded_full()
        .overflow_hidden()
        .bg(color::hover())
        .children(parts.into_iter().enumerate().map(|(ix, (count, tint))| {
            div().h_full().bg(tint).with_spring(
                SharedString::from(format!("{id}-part-{ix}")),
                snap(count as f32 / total).with_epsilon(0.002),
                |part, share| part.w(relative(share.clamp(0., 1.))),
            )
        }))
        .into_any_element()
}

/// The most pips drawn; a longer job shows its first ones.
const PIPS: usize = 28;

/// A job's steps as a row of ticks, one each, in the color of how it went.
/// The one running breathes.
pub(crate) fn step_pips(id: &str, steps: &[JobStep]) -> AnyElement {
    h_flex()
        .flex_shrink_0()
        .gap(tight::XXS)
        .items_center()
        .children(steps.iter().take(PIPS).enumerate().map(|(ix, step)| {
            let face = verdict(step.status, step.conclusion);
            let tint = if face.quiet {
                color::text_tertiary().opacity(0.35)
            } else {
                face.tint
            };
            let pip = div()
                .w(tokens::github::PIP_WIDTH)
                .h(tokens::github::PIP_HEIGHT)
                .rounded_full()
                .bg(tint);
            if !face.moving || still() {
                return pip.into_any_element();
            }
            pip.with_animation(
                SharedString::from(format!("{id}-pip-{ix}")),
                Animation::new(Duration::from_millis(1400)).repeat_synced(),
                |pip, t| pip.opacity(0.35 + 0.65 * bump(t - 0.4, 0.4)),
            )
            .into_any_element()
        }))
        .into_any_element()
}
