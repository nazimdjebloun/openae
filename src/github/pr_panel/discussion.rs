use forge::{Comment, Review, ReviewComment, ReviewState};

use gpui_kit::component::text::TextView;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ImageSource, Rgba, SharedUri, div};

use crate::ui::glyph::Glyph;
use crate::ui::tokens;
use crate::ui::{color, space, text};

// Shared pieces -------------------------------------------------------------

pub(crate) fn markdown_with<F>(
    id: impl Into<gpui_kit::ElementId>,
    body: String,
    source: F,
) -> AnyElement
where
    F: Fn(&SharedUri) -> ImageSource + Send + Sync + 'static,
{
    div()
        .p(space::s3())
        .rounded(crate::ui::tokens::radius::MD)
        .bg(color::sunken())
        .text_size(text::base())
        .text_color(color::text())
        .child(TextView::markdown(id, body).image_source(source))
        .into_any_element()
}

pub(crate) fn section_title(title: String) -> AnyElement {
    div()
        .pb(space::s1())
        .text_size(text::sm())
        .text_color(color::text_secondary())
        .child(title)
        .into_any_element()
}

/// Each reviewer's last say that counts: approved, changes requested or
/// dismissed. Comment-only reviews and pending ones don't change it.
pub(super) fn verdicts(reviews: &[Review]) -> Vec<(String, ReviewState)> {
    let mut verdicts: Vec<(String, ReviewState)> = Vec::new();
    for review in reviews {
        if matches!(review.state, ReviewState::Commented | ReviewState::Pending) {
            continue;
        }
        match verdicts
            .iter_mut()
            .find(|(author, _)| *author == review.author)
        {
            Some(verdict) => verdict.1 = review.state,
            None => verdicts.push((review.author.clone(), review.state)),
        }
    }
    verdicts
}

/// A review's verdict: its mark, its color, and what the reviewer did.
pub(crate) fn review_face(state: ReviewState) -> (Glyph, Rgba, &'static str) {
    match state {
        ReviewState::Approved => (Glyph::Done, color::success(), "Approved this"),
        ReviewState::ChangesRequested => (Glyph::Error, color::danger(), "Requested changes"),
        ReviewState::Commented => (Glyph::Ask, color::text_secondary(), "Reviewed this"),
        ReviewState::Dismissed => (
            Glyph::Stopped,
            color::text_tertiary(),
            "Had their review dismissed",
        ),
        ReviewState::Pending => (Glyph::Waiting, color::warning(), "Is reviewing"),
    }
}

/// One thing said on a pull request, for the timeline.
pub(super) enum Said<'a> {
    Comment(&'a Comment),
    Review(&'a Review),
    /// A thread on a diff line: the first comment, then its replies.
    Thread(&'a ReviewComment, Vec<&'a ReviewComment>),
}

impl Said<'_> {
    pub(super) fn at(&self) -> Option<std::time::SystemTime> {
        match self {
            Self::Comment(comment) => comment.created_at,
            Self::Review(review) => review.submitted_at,
            Self::Thread(first, _) => first.created_at,
        }
    }
}

/// The last lines of a diff hunk, the ones a comment sits under, tinted
/// like the diff they come from.
pub(super) fn hunk_tail(hunk: &str) -> Option<AnyElement> {
    let lines: Vec<&str> = hunk
        .lines()
        .filter(|line| !line.starts_with("@@"))
        .collect();
    if lines.is_empty() {
        return None;
    }
    let tail = &lines[lines.len().saturating_sub(4)..];
    Some(
        v_flex()
            .w_full()
            .min_w_0()
            .py(space::s1())
            .overflow_hidden()
            .bg(color::sunken())
            .border_b_1()
            .border_color(color::border_subtle())
            .font_family(crate::ui::fonts::code())
            .text_size(text::xs())
            .children(tail.iter().map(|line| {
                let mut letters = line.chars();
                let (sign, wash, ink) = match letters.next() {
                    Some('+') => ("+", Some(color::git_added()), color::text()),
                    Some('-') => ("−", Some(color::git_deleted()), color::text()),
                    _ => ("", None, color::text_secondary()),
                };
                h_flex()
                    .w_full()
                    .min_w_0()
                    .h(text::xs() * 1.7)
                    .px(space::s3())
                    .gap(space::s2())
                    .items_center()
                    .whitespace_nowrap()
                    .when_some(wash, |row, wash| row.bg(wash.opacity(0.1)))
                    .child(
                        div()
                            .w(tokens::github::HUNK_SIGN)
                            .flex_shrink_0()
                            .text_color(wash.unwrap_or_else(color::text_tertiary))
                            .child(sign),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_color(ink)
                            .child(letters.as_str().replace('\t', "    ")),
                    )
            }))
            .into_any_element(),
    )
}
