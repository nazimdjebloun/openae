//! How a check, a job or a run stands: one glyph, one color, one word.

use forge::{CheckState, RunConclusion, RunStatus};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ElementId, Rgba, SharedString, div};

use crate::ui::glyph::{Glyph, glyph, resting, shimmer, swap};
use crate::ui::{check_tint, color, state_chip};

/// See the module's docs.
pub(crate) struct Verdict {
    pub(crate) glyph: Glyph,
    pub(crate) tint: Rgba,
    pub(crate) words: &'static str,
    /// It is going on right now, so it moves.
    pub(crate) moving: bool,
    /// Nothing anyone has to look at: skipped, or not started.
    pub(crate) quiet: bool,
}

/// How something with `status` and `conclusion` stands.
pub(crate) fn verdict(status: RunStatus, conclusion: Option<RunConclusion>) -> Verdict {
    let dim = color::text_tertiary();
    let (glyph, tint, words) = match (status, conclusion) {
        (RunStatus::InProgress, _) => (Glyph::Spin, check_tint(CheckState::Pending), "Running"),
        (RunStatus::Queued, _) => (Glyph::Queued, dim, "Queued"),
        (RunStatus::Waiting, _) => (Glyph::Waiting, color::info(), "Waiting"),
        (RunStatus::Unknown, _) => (Glyph::Queued, dim, "Unknown"),
        (RunStatus::Completed, Some(conclusion)) => match conclusion {
            RunConclusion::Success => (Glyph::Done, color::success(), "Passed"),
            RunConclusion::Failure => (Glyph::Error, color::danger(), "Failed"),
            RunConclusion::TimedOut => (Glyph::Limit(0.), color::danger(), "Timed out"),
            RunConclusion::ActionRequired => (Glyph::Ask, color::info(), "Needs approval"),
            RunConclusion::Cancelled => (Glyph::Stopped, color::text_secondary(), "Cancelled"),
            RunConclusion::Skipped => (Glyph::Queued, dim, "Skipped"),
            RunConclusion::Neutral => (Glyph::Done, dim, "Neutral"),
            RunConclusion::Other => (Glyph::Error, color::danger(), "Ended"),
        },
        (RunStatus::Completed, None) => (Glyph::Error, color::danger(), "Ended"),
    };
    Verdict {
        glyph,
        tint,
        words,
        moving: status == RunStatus::InProgress,
        quiet: matches!(
            (status, conclusion),
            (RunStatus::Queued | RunStatus::Unknown, _)
                | (RunStatus::Completed, Some(RunConclusion::Skipped))
        ),
    }
}

/// The same for a whole set of checks.
pub(crate) fn check_verdict(state: CheckState) -> Verdict {
    match state {
        CheckState::Success => verdict(RunStatus::Completed, Some(RunConclusion::Success)),
        CheckState::Failure => verdict(RunStatus::Completed, Some(RunConclusion::Failure)),
        CheckState::Pending => verdict(RunStatus::InProgress, None),
        CheckState::None => verdict(RunStatus::Unknown, None),
    }
}

impl Verdict {
    /// Its mark. Only what is still going moves: a list of finished runs
    /// would never sit still.
    pub(crate) fn mark(&self, id: impl Into<ElementId>, size: f32) -> AnyElement {
        if self.moving {
            glyph(id, self.glyph, size, self.tint)
        } else {
            resting(self.glyph, size, self.tint).into_any_element()
        }
    }

    /// Its word, with a light passing over it while it is going on. `key`
    /// tells words in the same place apart.
    pub(crate) fn line(&self, key: &str) -> AnyElement {
        if self.moving {
            return shimmer(
                SharedString::from(format!("{key}-words")),
                self.words,
                self.tint,
                color::text(),
                0.,
            );
        }
        swap(
            format!("{key}-words-{}", self.words),
            div()
                .flex_shrink_0()
                .text_color(self.tint)
                .child(self.words),
        )
    }

    /// Its mark and word as a chip.
    pub(crate) fn chip(&self, id: impl Into<ElementId>) -> AnyElement {
        state_chip(id, self.words, self.glyph, self.tint)
    }
}
