//! What the agent holds its turn on: one card above the composer, for the
//! request that arrived first, and for a moment after it the answer given.

use std::time::Duration;

use agent::events::HeldRequest;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, Context, Div, FontWeight, SharedString, div, ease_out_quint, px,
    relative,
};

use super::{COLUMN_WIDTH, ChatPanel, PanelSnapshot, permission_card, question_card};
use crate::ui::glyph::{Glyph, glyph, once, shake};
use crate::ui::tokens::{color, radius, space, text};

/// How long a given answer stays on screen.
const ANSWER_SHOWN: Duration = Duration::from_millis(1100);

/// The answer just given to a request, shown where its card was.
pub(super) struct Answered {
    /// What was asked.
    title: String,
    /// What was answered, in a word or two.
    answer: &'static str,
    allowed: bool,
}

impl ChatPanel {
    /// Shows the answer given to `title` for a moment.
    pub(super) fn note_answer(
        &mut self,
        title: String,
        answer: &'static str,
        allowed: bool,
        cx: &mut Context<Self>,
    ) {
        self.answered = Some(Answered {
            title,
            answer,
            allowed,
        });
        self.answer_turn += 1;
        let turn = self.answer_turn;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ANSWER_SHOWN).await;
            this.update(cx, |this, cx| {
                if this.answer_turn == turn {
                    this.answered = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

/// The held permission request or question, as an answerable card above the
/// composer. The next request never waits for the last answer to leave.
pub(super) fn held(
    panel: &mut ChatPanel,
    snapshot: &PanelSnapshot,
    cx: &mut Context<ChatPanel>,
) -> Option<AnyElement> {
    let Some(request) = snapshot.held.as_ref() else {
        let answered = panel.answered.as_ref()?;
        return Some(column(answered_line(answered, panel.answer_turn)));
    };
    let (key, card) = match request {
        HeldRequest::Permission(request) => (
            format!("held-{}", request.id),
            permission_card(request, snapshot.held_count, cx),
        ),
        HeldRequest::Question(question) => (
            format!("held-{}", question.id),
            question_card(panel, question, snapshot.held_count, cx),
        ),
    };
    let card = card
        .relative()
        .w_full()
        .max_w(COLUMN_WIDTH)
        .px(space::s3())
        .py(space::s3())
        .gap(space::s2())
        .rounded(radius::XL)
        .bg(color::raised())
        .border_1()
        .border_color(color::info().opacity(0.35))
        .with_animation(
            SharedString::from(key),
            once(240).with_easing(ease_out_quint()),
            |card, t| card.top(px(10. * (1. - t))).opacity(t),
        );
    Some(column(card))
}

/// The centered column the transcript and composer share.
fn column(content: impl IntoElement) -> AnyElement {
    v_flex()
        .w_full()
        .flex_shrink_0()
        .items_center()
        .px(space::s4())
        .pb(space::s2())
        .child(content)
        .into_any_element()
}

/// Allowing draws a check; denying shakes its head.
fn answered_line(answered: &Answered, turn: usize) -> AnyElement {
    let allowed = answered.allowed;
    let (mark, tint) = if allowed {
        (Glyph::Done, color::success())
    } else {
        (Glyph::Stopped, color::danger())
    };
    h_flex()
        .relative()
        .w_full()
        .max_w(COLUMN_WIDTH)
        .min_w_0()
        .h(px(38.))
        .px(space::s3())
        .gap(space::s2())
        .items_center()
        .rounded(radius::XL)
        .bg(tint.opacity(0.09))
        .text_size(text::sm())
        .child(glyph(("held-answer", turn), mark, 16., tint))
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .text_color(tint)
                .child(answered.answer),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color::text_secondary())
                .child(answered.title.clone()),
        )
        .with_animation(("held-answer-line", turn), once(360), move |line, t| {
            if allowed {
                line
            } else {
                line.left(px(6. * shake(t)))
            }
        })
        .into_any_element()
}

/// A card's first line: the request in words, and its place among the ones
/// waiting behind it.
pub(super) fn card_heading(id: &str, title: String, waiting: usize) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .items_start()
        .child(div().pt(px(2.)).child(glyph(
            SharedString::from(format!("held-mark-{id}")),
            Glyph::Ask,
            16.,
            color::info(),
        )))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(text::sm())
                .line_height(relative(1.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(title),
        )
        .children((waiting > 1).then(|| {
            div()
                .flex_shrink_0()
                .pt(px(2.))
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(format!("1 of {waiting}"))
        }))
}

/// A card's last line: what to know on the left, the answers on the right.
pub(super) fn card_answers(hint: Option<&'static str>, answers: Vec<AnyElement>) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .children(hint),
        )
        .children(answers)
}
