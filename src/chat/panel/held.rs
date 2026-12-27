//! What the agent holds its turn on, in the composer's drawer: the request
//! that arrived first, and for a moment after it the answer given.

use std::time::Duration;

use agent::events::HeldRequest;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, Context, Div, FontWeight, Pixels, Rgba, SharedString, Window,
    div, ease_out_quint, px, relative,
};

use super::{ChatPanel, PanelSnapshot, permission_card, question_card};
use crate::ui::glyph::{Glyph, glyph, once, shake};
use crate::ui::motion;
use crate::ui::tight;
use crate::ui::tokens;
use crate::ui::tokens::{color, space, text};

/// How tall a request's words grow before they scroll: five lines.
const TITLE_HEIGHT: Pixels = px(105.);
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
    /// Puts the cursor back in the message box. A clicked card takes the focus
    /// with it when it leaves, and what is typed next would go nowhere.
    pub(super) fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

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

/// The held permission request or question, to answer in the drawer of a
/// window `room` high. The next request never waits for the last answer to
/// leave.
pub(super) fn held(
    panel: &mut ChatPanel,
    snapshot: &PanelSnapshot,
    room: Pixels,
    cx: &mut Context<ChatPanel>,
) -> Option<AnyElement> {
    if snapshot.held.is_none()
        && let Some((child, title, request)) = snapshot.delegated_held.clone()
    {
        return Some(panel.delegated_held_card(&child, &title, &request, cx));
    }
    let Some(request) = snapshot.held.as_ref() else {
        let answered = panel.answered.as_ref()?;
        return Some(answered_line(answered, panel.answer_turn));
    };
    let (key, card) = match request {
        HeldRequest::Permission(request) => (
            format!("held-{}", request.id),
            permission_card(request, snapshot.held_count, cx),
        ),
        HeldRequest::Question(question) => (
            format!("held-{}", question.id),
            question_card(panel, question, snapshot.held_count, room, cx),
        ),
    };
    // The drawer brings the first one up; one that follows another in the
    // open drawer fades in.
    Some(
        card.w_full()
            .min_w_0()
            .gap(space::s2())
            .with_animation(
                SharedString::from(key),
                once(240).with_easing(ease_out_quint()),
                |card, t| card.opacity(t),
            )
            .into_any_element(),
    )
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
        .min_w_0()
        .h(tokens::chat::ANSWERED_LINE)
        .gap(space::s2())
        .items_center()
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
                line.left(motion::SLIDE * shake(t))
            }
        })
        .into_any_element()
}

/// The color of a request: what it needs is told by it at a glance.
pub(super) fn tint(request: &HeldRequest) -> Rgba {
    match request {
        HeldRequest::Permission(_) => color::permission(),
        HeldRequest::Question(_) => color::info(),
    }
}

/// A card's first line: the request in words, and its place among the ones
/// waiting behind it.
pub(super) fn card_heading(
    id: &str,
    title: String,
    waiting: usize,
    mark: Glyph,
    tint: Rgba,
) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .items_start()
        .child(div().pt(tight::XXS).child(glyph(
            SharedString::from(format!("held-mark-{id}")),
            mark,
            16.,
            tint,
        )))
        .child(
            div()
                .id(SharedString::from(format!("held-title-{id}")))
                .flex_1()
                .min_w_0()
                .max_h(TITLE_HEIGHT)
                .overflow_y_scroll()
                .text_size(text::sm())
                .line_height(relative(1.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(title),
        )
        .children((waiting > 1).then(|| {
            div()
                .flex_shrink_0()
                .pt(tight::XXS)
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(format!("1 of {waiting}"))
        }))
}

/// A card's last line: what to know on the left, the answers on the right.
pub(super) fn card_answers(hint: Option<SharedString>, answers: Vec<AnyElement>) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s1())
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
