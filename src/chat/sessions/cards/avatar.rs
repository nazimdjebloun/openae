//! Who works on a thread, at the front of its row. A thread that changed
//! provider shows the one before behind the one it is on.

use gpui_kit::Div;

use super::super::*;
use crate::chat::ui::brand::no_agent;
use crate::ui::glyph::resting;

/// The avatar's room, and its tiles: one alone, or the one at work in front
/// of the one before.
pub(super) const AVATAR: f32 = 32.;
const ALONE: f32 = 28.;
const FRONT: f32 = 21.;
const BEHIND: f32 = 20.;
/// The gap cut around the tile in front.
const CUT: f32 = 1.5;
/// The disc a draft's pencil lies on.
const BADGE: f32 = 15.;

/// Who works on the thread: the provider it is on, over the one before it.
/// Pointed at, it names all of them with their models.
pub(super) fn avatar(row: &RowData, opacity: f32) -> AnyElement {
    let known = avatar_providers(&row.participations, row.provider);
    let before = known.iter().rev().find(|(_, current)| !current);
    let front = Harness::from(row.provider);
    let story = story(row);
    let slot = div()
        .id(format!("row-avatar-{}", row.id))
        .relative()
        .flex_shrink_0()
        .size(px(AVATAR))
        .opacity(opacity)
        .tooltip(move |window, cx| Tooltip::new(story.clone()).build(window, cx));
    let pencil = (row.standing == Standing::Draft || row.unsent).then(pencil);
    let Some((before, _)) = before else {
        return slot
            .flex()
            .items_center()
            .justify_center()
            .child(if row.unpicked {
                tile(no_agent(px((ALONE * 0.58).round())), ALONE)
            } else {
                tile(mark(front, ALONE), ALONE)
            })
            .children(pencil.map(|pencil| pencil.bottom(px(-1.))))
            .into_any_element();
    };
    slot.child(
        div()
            .absolute()
            .top_0()
            .left_0()
            .opacity(0.6)
            .child(tile(mark(*before, BEHIND), BEHIND)),
    )
    .child(
        div()
            .absolute()
            .bottom(px(-CUT))
            .right(px(-CUT))
            .p(px(CUT))
            .rounded(radius::MD + px(CUT))
            .bg(color::card_opaque())
            .child(tile(mark(front, FRONT), FRONT)),
    )
    // The corner neither tile is in.
    .children(pencil.map(|pencil| pencil.top(px(-1.))))
    .into_any_element()
}

/// The pencil on the right edge of a thread with something unsent, for one of
/// its corners.
fn pencil() -> Div {
    div()
        .absolute()
        .right(px(-1.))
        .size(px(BADGE))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(color::card_opaque())
        .child(resting(Glyph::Draft, 9., color::draft()))
}

/// The avatar of a session found in `provider`, with no story to tell.
pub(super) fn found(provider: Option<HarnessKind>) -> AnyElement {
    let face: AnyElement = match provider {
        Some(kind) => mark(Harness::from(kind), ALONE).into_any_element(),
        None => no_agent(size::icon_md()).into_any_element(),
    };
    div()
        .relative()
        .flex_shrink_0()
        .size(px(AVATAR))
        .flex()
        .items_center()
        .justify_center()
        .child(tile(face, ALONE))
        .into_any_element()
}

/// A provider's logo, sized for a tile `side` wide.
fn mark(harness: Harness, side: f32) -> impl IntoElement {
    harness.logo(px((side * 0.58).round()))
}

/// The square a mark stands on.
fn tile(mark: impl IntoElement, side: f32) -> Div {
    div()
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::MD)
        .border_1()
        .border_color(color::separator())
        .bg(Rgba {
            a: 1.,
            ..color::raised()
        })
        .child(mark)
}

/// "Now Claude · Opus 5.5, before Codex · Codex Mini".
fn story(row: &RowData) -> String {
    if row.unpicked {
        return "No model picked yet".to_owned();
    }
    let named = |provider: &str, model: Option<String>| match model {
        Some(model) => format!("{provider} · {model}"),
        None => provider.to_owned(),
    };
    let mut before: Vec<_> = row
        .participations
        .iter()
        .filter(|part| part.provider_id != row.provider.id())
        .filter_map(|part| {
            let kind = HarnessKind::from_id(&part.provider_id)?;
            let words = named(kind.label(), part.model.as_ref().map(model_label));
            Some((part.last_used_at, words))
        })
        .collect();
    before.sort_by_key(|(used, _)| -used);
    let now = named(row.provider.label(), row.model.clone());
    if before.is_empty() {
        return now;
    }
    let before: Vec<_> = before.into_iter().map(|(_, words)| words).collect();
    format!("Now {now}, before {}", before.join(", "))
}
