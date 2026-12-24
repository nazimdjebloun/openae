//! The way back to what was asked: a tick for each of the user's messages
//! at the transcript's left edge, the one being read lit. Pointing at them
//! slides out the messages themselves.

use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, Context, Pixels, Role, ScrollHandle, SharedString,
    TestSupportExt as _, canvas, div, px,
};

use super::TranscriptView;
use crate::chat::ui::COLUMN_WIDTH;
use crate::chat::ui::sent::headline;
use crate::chat::ui::transcript::ChatRow;
use crate::ui::glyph::{on, once, snap};
use crate::ui::runtime::mix;
use crate::ui::tokens;
use crate::ui::{color, motion, radius, size, space, text, tight};

/// More messages than this share ticks.
const TICKS: usize = 24;
/// How long the list takes to leave.
const LEAVING: u64 = 160;
/// The margin the longer ticks need on each side of the column.
const MARGIN: Pixels = px(36.);

/// What the rail remembers between frames.
#[derive(Default)]
pub(super) struct Rail {
    pub(super) open: bool,
    /// On its way out, still drawn.
    leaving: bool,
    /// Counts openings and closings, so an old one can't hide a new list.
    turn: usize,
    /// The row last jumped to. It may sit too close to the end to reach the
    /// top, where the message being read otherwise is.
    jumped: Option<usize>,
    scroll: ScrollHandle,
    /// The transcript has a margin beside its column for longer ticks.
    roomy: bool,
}

/// What a message is called in the list: its first line with words.
fn first_line(message: &str) -> String {
    let line = headline(message);
    if line.is_empty() {
        return "Empty message".to_owned();
    }
    line.chars().take(120).collect()
}

/// `count` messages spread over at most [`TICKS`] ticks, first and last
/// included.
fn ticks(count: usize) -> Vec<usize> {
    if count <= TICKS {
        return (0..count).collect();
    }
    (0..TICKS)
        .map(|tick| tick * (count - 1) / (TICKS - 1))
        .collect()
}

impl TranscriptView {
    /// Which of the user's messages the reader is at.
    fn message_at(&mut self, messages: &[usize], cx: &Context<Self>) -> usize {
        let scroller = self.scroller.read(cx);
        let top = scroller.logical_scroll_top().item_ix;
        let following = scroller.is_following_tail();
        let at_end = following || !scroller.is_scrolled_up();
        if following || (!at_end && self.rail.jumped != Some(top)) {
            self.rail.jumped = None;
        }
        if let Some(row) = self.rail.jumped
            && let Some(at) = messages.iter().position(|message| *message == row)
        {
            return at;
        }
        if at_end {
            return messages.len() - 1;
        }
        messages
            .partition_point(|message| *message <= top)
            .saturating_sub(1)
    }

    fn show_messages(&mut self, open: bool, current: usize, cx: &mut Context<Self>) {
        if self.rail.open == open {
            return;
        }
        self.rail.open = open;
        self.rail.leaving = !open;
        self.rail.turn += 1;
        if open {
            self.rail.scroll.scroll_to_item(current);
        } else {
            let turn = self.rail.turn;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(LEAVING))
                    .await;
                this.update(cx, |this, cx| {
                    if this.rail.turn == turn {
                        this.rail.leaving = false;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    fn jump_to_message(&mut self, row: usize, cx: &mut Context<Self>) {
        self.jump_to_row(row, cx);
        self.rail.jumped = Some(row);
    }

    /// The ticks and the list beside them. Nothing for a single message:
    /// there is nowhere to go.
    pub(super) fn message_rail(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let messages: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(row, kind)| matches!(kind, ChatRow::User { .. }).then_some(row))
            .collect();
        if messages.len() < 2 {
            return None;
        }
        let current = self.message_at(&messages, cx);
        let open = self.rail.open;
        let rest = if open {
            color::text_secondary()
        } else {
            color::text_tertiary()
        };
        let ticks = ticks(messages.len());
        // The tick that stands for the current message: its own, or the last
        // one before it.
        let lit = ticks.partition_point(|at| *at <= current).saturating_sub(1);
        // In a narrow pane they fit the column's own padding.
        let (inset, short, long) = if self.rail.roomy {
            (10., 10., 18.)
        } else {
            (3., 5., 8.)
        };
        let mut marks: Vec<AnyElement> = Vec::with_capacity(ticks.len());
        for (tick, at) in ticks.into_iter().enumerate() {
            let row = messages[at];
            let mark = div().h(tokens::chat::RAIL_MARK).rounded_full().with_spring(
                ("message-tick-mark", tick),
                snap(on(tick == lit)),
                move |mark, v| {
                    let v = v.clamp(0., 1.);
                    mark.w(px(short + (long - short) * v))
                        .bg(mix(rest, color::accent(), v))
                },
            );
            marks.push(
                div()
                    .id(("message-tick", tick))
                    .role(Role::Button)
                    .aria_label(format!("Go to message {}", at + 1))
                    .w_full()
                    .h(tokens::chat::RAIL_STEP)
                    .pl(px(inset))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.jump_to_message(row, cx)))
                    .child(mark)
                    .into_any_element(),
            );
        }
        let marks = v_flex()
            .w(px(inset + long + 4.))
            .flex_shrink_0()
            .py(space::s4())
            .children(marks);
        let list = (open || self.rail.leaving).then(|| self.message_list(&messages, current, cx));
        Some(
            h_flex()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .items_center()
                .child(
                    h_flex()
                        .id("message-rail")
                        .test_support()
                        .items_center()
                        // Nothing under it answers the pointer as well. The
                        // wheel still turns the transcript, but for the list.
                        .map(|rail| {
                            if open {
                                rail.occlude()
                            } else {
                                rail.block_mouse_except_scroll()
                            }
                        })
                        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                            this.show_messages(*over, current, cx);
                        }))
                        .child(marks)
                        .children(list),
                )
                .into_any_element(),
        )
    }

    /// Tells the rail how wide the transcript is.
    pub(super) fn rail_room(cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        canvas(
            move |bounds, _, cx| {
                let roomy = bounds.size.width >= COLUMN_WIDTH + MARGIN * 2.;
                let changed = view.update(cx, |this, _| {
                    std::mem::replace(&mut this.rail.roomy, roomy) != roomy
                });
                // Not while drawing, which would lose it.
                if changed.is_ok_and(|changed| changed) {
                    let view = view.clone();
                    cx.defer(move |cx| {
                        view.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// The messages by their first lines.
    fn message_list(
        &self,
        messages: &[usize],
        current: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut lines: Vec<AnyElement> = Vec::with_capacity(messages.len());
        for (at, row) in messages.iter().copied().enumerate() {
            let Some(ChatRow::User { text, .. }) = self.rows.get(row) else {
                continue;
            };
            let words = SharedString::from(first_line(text));
            let here = at == current;
            lines.push(
                div()
                    .id(("message-line", at))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(words.clone())
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .h(size::control())
                    .px(space::s2())
                    .flex()
                    .items_center()
                    .rounded(radius::MD)
                    .text_size(text::sm())
                    .text_color(if here {
                        color::text()
                    } else {
                        color::text_secondary()
                    })
                    .when(here, |line| line.bg(color::selected()))
                    .cursor_pointer()
                    .hover(|line| line.bg(color::hover()).text_color(color::text()))
                    .active(|line| line.bg(color::pressed()))
                    .on_click(cx.listener(move |this, _, _, cx| this.jump_to_message(row, cx)))
                    .child(div().w_full().min_w_0().truncate().child(words))
                    .into_any_element(),
            );
        }
        let open = self.rail.open;
        let ms = if open { 200 } else { LEAVING };
        v_flex()
            .id("message-list")
            .relative()
            .w(tokens::chat::RAIL_LIST_WIDTH)
            .max_h(tokens::chat::RAIL_LIST_HEIGHT)
            .overflow_y_scroll()
            .track_scroll(&self.rail.scroll)
            .p(space::s1())
            // So that the current line and a hovered one stay two.
            .gap(tight::XXS)
            .rounded(radius::LG)
            .border_1()
            .border_color(color::border())
            .bg(color::overlay())
            .shadow_lg()
            .children(lines)
            .with_animation(
                ("message-list-turn", self.rail.turn),
                once(ms).with_easing(gpui_kit::ease_out_quint()),
                move |list, t| {
                    let shown = if open { t } else { 1. - t };
                    list.left(-motion::SWEEP * (1. - shown)).opacity(shown)
                },
            )
            .into_any_element()
    }
}
