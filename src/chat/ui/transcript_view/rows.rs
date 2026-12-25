//! How one transcript row draws: messages, the tool calls of a step tied
//! together on a line, the sub-agents it started, notices and error cards.
//!
//! What runs moves: its glyph, and a light over its words. What is over
//! rests, and plays its ending only for a reader who was there.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, SharedString, WeakEntity, Window, div, ease_out_quint,
};

use super::links::{Links, follow, open_chat, open_picture, text_key};
use super::{ActivityPage, Clocks, Opened, TranscriptEvent, TranscriptView};
use crate::agent_tools::TabLink;
use crate::chat::ui::COLUMN_WIDTH;
use crate::chat::ui::from_chat::from_chat_card;
use crate::chat::ui::sent::ChatChips;
use crate::chat::ui::steps::{MARK, quiet_time, step, step_line};
use crate::chat::ui::switching;
use crate::chat::ui::transcript::{self, ChatRow, WorkingKind};
use crate::ui::glyph::{Glyph, glyph, once, shimmer, swap};
use crate::ui::pictures::Picture;
use crate::ui::{self, Button, CopyButton, color, motion, size, space, text, tight};
use crate::when;

mod agents;
mod tools;

pub(super) use tools::open_listed_file;

/// The hover group of one reply.
const REPLY: &str = "reply";

/// Everything a row needs from the view besides its own data.
pub(super) struct RowView {
    pub(super) view: WeakEntity<TranscriptView>,
    /// The project folder, to show file names relative to it.
    pub(super) root: Rc<Path>,
    pub(super) opened: Rc<Opened>,
    pub(super) links: Rc<Links>,
    /// The pictures each tool call looked at, by its key.
    pub(super) pictures: Rc<HashMap<String, Vec<Picture>>>,
    /// Replies with their files as links.
    pub(super) replies: Rc<HashMap<u64, Option<SharedString>>>,
    pub(super) clocks: Rc<Clocks>,
    /// What the activity panel shows, while it is open.
    pub(super) beside: Option<ActivityPage>,
    /// The conversation shown.
    pub(super) conversation: Rc<str>,
    /// The chats its agent may see.
    pub(super) linked: Rc<HashSet<String>>,
    /// What other chats are called now.
    pub(super) names: Rc<HashMap<String, String>>,
    /// When the running turn started, Unix seconds.
    pub(super) turn_since: Option<i64>,
    /// The error the last message can be sent again for.
    pub(super) retry_at: Option<usize>,
}

impl RowView {
    pub(super) fn row(
        &self,
        index: usize,
        row: &ChatRow,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let column = div()
            .w_full()
            .max_w(COLUMN_WIDTH)
            .mx_auto()
            .min_w_0()
            .overflow_hidden()
            .px(space::s4());
        let column = match row {
            ChatRow::Handoff(switch) => {
                let key = format!("handoff:{}", switch.id);
                let open = self.opened.tools.contains(&key);
                let view = self.view.clone();
                let toggle = move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                    view.update(cx, |view, cx| view.toggle_tool(index, &key, cx))
                        .ok();
                };
                column
                    .pt(space::s3())
                    .child(switching::line(switch, open, toggle, window, cx))
            }
            ChatRow::User { text, message } => {
                let view = self.view.clone();
                column
                    .pt(space::s3())
                    .pb(space::s3())
                    .child(transcript::user_message(
                        format!("sent-{index}"),
                        text,
                        move |at, window, cx| open_picture(&view, index, 0, at, window, cx),
                        &self.chat_chips(),
                        self.link_button(index, *message),
                    ))
            }
            ChatRow::FromChat { from, text } => {
                let key = format!("from-chat:{}", self.clocks.key(index));
                let open = self.opened.tools.contains(&key);
                let (view, links) = (self.view.clone(), self.view.clone());
                let mut from = from.clone();
                let name = from
                    .conversation
                    .as_ref()
                    .and_then(|chat| self.names.get(chat));
                if let Some(name) = name {
                    from.title.clone_from(name);
                }
                column.pt(space::s3()).pb(space::s3()).child(from_chat_card(
                    SharedString::from(format!("from-chat-{index}")),
                    &from,
                    text,
                    open,
                    move |_, _, cx| {
                        view.update(cx, |view, cx| view.toggle_tool(index, &key, cx))
                            .ok();
                    },
                    &self.chat_chips().on_open,
                    move |link, cx| follow(&links, link, cx),
                ))
            }
            ChatRow::Assistant {
                text,
                streaming,
                message,
            } => {
                let body = if *streaming && text.len() > 1500 {
                    transcript::streaming_plain_text(text)
                } else {
                    let linked = self.replies.get(&text_key(text)).cloned().flatten();
                    let view = self.view.clone();
                    transcript::agent_reply(
                        SharedString::from(format!("agent-row-{index}")),
                        linked.as_deref().unwrap_or(text),
                        move |link, cx| follow(&view, link, cx),
                    )
                };
                if *streaming {
                    column.pb(space::s3()).child(body)
                } else {
                    column
                        .group(REPLY)
                        .pb(space::s1())
                        .child(body)
                        .child(reply_actions(
                            index,
                            text,
                            self.link_button(index, *message),
                        ))
                }
            }
            ChatRow::Activity(group) => column
                .pb(space::s3())
                .child(self.group(index, group, window, cx)),
            ChatRow::Agents(block) => column.pb(space::s3()).child(self.agents(block, window, cx)),
            ChatRow::Notice(notice) => column
                .pt(space::s1())
                .pb(space::s2())
                .child(transcript::notice_line(notice)),
            ChatRow::Compacted { id, state, why } => column
                .pt(space::s1())
                .pb(space::s3())
                .child(transcript::compacted_line(id, *state, why)),
            ChatRow::Earlier => column.pb(space::s3()).child(transcript::earlier_line()),
            ChatRow::Limit(kind, warning) => {
                let (view, kind, hidden) = (self.view.clone(), *kind, warning.clone());
                column
                    .pt(space::s1())
                    .pb(space::s3())
                    .child(transcript::limit_line(kind, warning, move |_, _, cx| {
                        view.update(cx, |view, cx| {
                            view.store
                                .update(cx, |store, cx| store.hide_limit(kind, &hidden, cx));
                        })
                        .ok();
                    }))
            }
            ChatRow::Error(error) => {
                let key = transcript::error_key(error);
                let expanded = self.opened.errors.contains(&key);
                let retry = (self.retry_at == Some(index)).then(|| self.try_again());
                column.pb(space::s3()).child(transcript::error_card(
                    error,
                    expanded,
                    retry,
                    self.toggle_error(index, key),
                    window,
                    cx,
                ))
            }
            ChatRow::Retry {
                attempt,
                message,
                reason,
                link,
                resets_at,
                category,
            } => {
                let key = "retry".to_owned();
                let expanded = self.opened.errors.contains(&key);
                column.pb(space::s3()).child(transcript::retry_banner(
                    &transcript::RetryState {
                        attempt: *attempt,
                        message,
                        reason: reason.as_deref(),
                        link: link.as_deref(),
                        resets_at: *resets_at,
                        category: *category,
                    },
                    expanded,
                    self.toggle_error(index, key),
                    window,
                    cx,
                ))
            }
            ChatRow::Working { kind } => column.pb(space::s2()).child(self.working(*kind)),
        };
        let fresh = self.clocks.is_fresh(index);
        // Every row carries the animation, moving or not: adding or dropping
        // it would start whatever the row remembers over.
        column
            .relative()
            .with_animation(
                SharedString::from(format!("row-in-{}", self.clocks.key(index))),
                once(260).with_easing(ease_out_quint()),
                move |column, t| {
                    if fresh {
                        column.top(motion::RISE * (1. - t)).opacity(t)
                    } else {
                        column
                    }
                },
            )
            .into_any_element()
    }

    /// Copies the link to one message, to paste in another chat.
    fn link_button(&self, index: usize, message: Option<i64>) -> Option<CopyButton> {
        let link = TabLink::Chat {
            conversation: self.conversation.to_string(),
            message: Some(message?),
        };
        Some(
            ui::copy_button(
                ("message-link", index),
                "Copy link to this message for agent",
                move |_| link.to_string(),
            )
            .icon(IconName::Link),
        )
    }

    /// What the chips of the chats sent along do.
    fn chat_chips(&self) -> ChatChips {
        let (open, unlink) = (self.view.clone(), self.view.clone());
        ChatChips {
            shared: self.linked.clone(),
            names: self.names.clone(),
            on_open: Rc::new(move |chat, _, cx| open_chat(&open, chat, cx)),
            on_unlink: Rc::new(move |chat, _, cx| {
                unlink
                    .update(cx, |view, cx| {
                        let conversation = view.conversation_id.clone();
                        view.store
                            .update(cx, |store, cx| store.unlink_chat(&conversation, chat, cx));
                    })
                    .ok();
            }),
        }
    }

    fn toggle_error(
        &self,
        index: usize,
        key: String,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let view = self.view.clone();
        move |_, _, cx| {
            view.update(cx, |view, cx| view.toggle_error(index, &key, cx))
                .ok();
        }
    }

    /// Sends the last message again.
    fn try_again(&self) -> AnyElement {
        let view = self.view.clone();
        Button::new("error-try-again")
            .label("Try again")
            .retry()
            .small()
            .secondary()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                view.update(cx, |view, cx| view.try_again(cx)).ok();
            })
            .into_any_element()
    }

    /// What the running turn does while no tool or text shows it.
    fn working(&self, kind: WorkingKind) -> AnyElement {
        let mark = match kind {
            WorkingKind::Writing => Glyph::Stream,
            WorkingKind::Waiting | WorkingKind::Analyzing => Glyph::Think,
        };
        let label = kind.label();
        h_flex()
            .w_full()
            .h(size::chat_tool_row())
            .px(space::s2())
            .gap(space::s2())
            .items_center()
            .text_size(text::sm())
            .child(glyph(
                SharedString::from(format!("working-mark-{}", mark.key())),
                mark,
                MARK,
                color::accent(),
            ))
            .child(swap(
                format!("working-{label}"),
                shimmer(
                    "working-words",
                    label,
                    color::text_secondary(),
                    color::text(),
                    0.,
                ),
            ))
            .children(
                self.turn_since
                    .map(|since| quiet_time(when::elapsed((when::unix_now() - since).max(0)))),
            )
            .into_any_element()
    }
}

/// What a finished reply offers under it, while the pointer is over it.
fn reply_actions(index: usize, text: &str, link: Option<CopyButton>) -> AnyElement {
    let text = text.to_owned();
    h_flex()
        .w_full()
        .h(size::control_sm())
        // The button's own padding hangs outside the text's edge.
        .ml(-tight::LG)
        .opacity(0.)
        .group_hover(REPLY, |actions| actions.opacity(1.))
        .child(ui::copy_button(
            ("reply-copy", index),
            "Copy reply",
            move |_| text.clone(),
        ))
        .children(link)
        .into_any_element()
}
