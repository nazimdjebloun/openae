//! What a thread's state looks like in its row: the words under the title,
//! and the wash behind a row that wants something.

use gpui_kit::ease_out_quint;

use super::super::data::Face;
use super::super::*;
use crate::ui::glyph::{bump, entrance, once, still, swap};

/// The second line's words: what the thread is doing, or what it needs.
pub(super) fn state_words(row: &RowData, face: &Face, key: &str) -> AnyElement {
    let words = if face.state.is_moving() {
        let (base, bright) = (face.tint, color::text());
        // Neighbours should not all light up together.
        let phase = row.id.bytes().map(u32::from).sum::<u32>() % 100;
        shimmer(
            SharedString::from(format!("thread-words-{}", row.id)),
            face.words.clone(),
            base,
            bright,
            phase as f32 / 100.,
        )
    } else if face.state == State::Draft
        && let Some((draft, model)) = face.words.split_once(' ')
    {
        // Only the state is colored, not the model after it.
        h_flex()
            .min_w_0()
            .gap(space::s1())
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(face.tint)
                    .child(draft.to_owned()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color::text_tertiary())
                    .child(model.to_owned()),
            )
            .into_any_element()
    } else {
        div()
            .min_w_0()
            .truncate()
            .text_color(if face.state.is_quiet() || face.state == State::Queued {
                color::text_tertiary()
            } else {
                face.tint
            })
            .child(face.words.clone())
            .into_any_element()
    };
    // A countdown keeps one key, or every second would slide in.
    let words_key = if matches!(face.state, State::Limit | State::Snoozed) {
        format!("thread-line-{key}")
    } else {
        format!("thread-line-{key}-{}", face.words)
    };
    let tooltip = face.tooltip.clone();
    div()
        .id(format!("thread-state-{}", row.id))
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .child(swap(words_key, words))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .into_any_element()
}

/// The color behind a row: it breathes while work goes on or while the thread
/// waits for an answer, a flash that settles when it fails, one that settles
/// into a still, lighter green while it waits to be looked at, and a still
/// one while it is a draft.
pub(super) fn wash(face: &Face, key: &str) -> Option<AnyElement> {
    let layer = div().absolute().inset_0().rounded(radius::LG);
    let id = SharedString::from(format!("thread-wash-{key}"));
    match face.state {
        State::Working | State::Waiting | State::Retrying | State::NeedsInput => {
            let tint = face.tint;
            if still() {
                return Some(layer.bg(tint.opacity(0.12)).into_any_element());
            }
            Some(
                layer
                    .with_animation(
                        id,
                        Animation::new(Duration::from_millis(2400)).repeat_synced(),
                        move |layer, t| layer.bg(tint.opacity(0.08 + 0.08 * bump(t - 0.3, 0.3))),
                    )
                    .into_any_element(),
            )
        }
        State::Draft => Some(layer.bg(face.tint.opacity(0.1)).into_any_element()),
        State::Failed => {
            let tint = color::danger();
            Some(
                entrance(
                    id,
                    layer,
                    once(700).with_easing(ease_out_quint()),
                    move |layer, t| layer.bg(tint.opacity(0.24 - 0.17 * t)),
                )
                .into_any_element(),
            )
        }
        State::Done => {
            // Fainter than one at work ever gets, and it stays: a thread at
            // rest has none.
            let tint = face.tint;
            Some(
                entrance(id, layer, once(900), move |layer, t| {
                    layer.bg(tint.opacity(0.16 - 0.1 * t))
                })
                .into_any_element(),
            )
        }
        _ => None,
    }
}
