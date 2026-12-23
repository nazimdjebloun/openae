//! A chat moving to another agent: once for real over a sample thread, and
//! every state it can be in on its own.

use std::collections::HashSet;
use std::rc::Rc;

use agent::events::NoticeLevel;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Entity, SharedString, Window, div, px};
use sessions::{HandoffRecord, HandoffState};

use super::{exhibit, group_label};
use crate::chat::panel::ChatPanel;
use crate::chat::store::samples::{SUMMARY, SWITCHING};
use crate::chat::store::{ChatStore, HarnessKind, NoticeLine};
use crate::chat::ui::switching::{self, OnSwitch, SwitchAction};
use crate::chat::ui::transcript;
use crate::ui::{Button, color, radius, space};
use crate::when;

/// How much of the page the sample chat gets, and how wide the drawer is in
/// a chat.
const HEIGHT: f32 = 560.;
const DRAWER: f32 = 748.;

pub(super) struct Switching {
    /// A long thread about to move on.
    chat: Entity<ChatPanel>,
    /// The failed sample shows the provider's own words.
    details: bool,
    /// The sample lines that are unfolded.
    opened: HashSet<i64>,
}

impl Switching {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            chat: chat(window, cx),
            details: false,
            opened: HashSet::new(),
        }
    }

    /// Everything the drawer over the composer says about a switch.
    fn drawer(&self, cx: &mut Context<Self>) -> Div {
        let view = cx.weak_entity();
        // The samples only show; the failure's details do unfold.
        let on: OnSwitch = Rc::new(move |action, cx| {
            if action == SwitchAction::Details {
                view.update(cx, |this, cx| {
                    this.details = !this.details;
                    cx.notify();
                })
                .ok();
            }
        });
        let writing = HandoffRecord {
            created_at: when::unix_now() - 12,
            ..switch(1, HandoffState::Preparing, "")
        };
        let failed = HandoffRecord {
            error: Some("codex app-server: connection refused".to_owned()),
            ..switch(3, HandoffState::Failed, "")
        };
        let claude = Some(HarnessKind::Claude);
        let states = [
            (
                "Picked, not sent yet",
                switching::staged(
                    HarnessKind::Claude,
                    Some(HarnessKind::Codex),
                    Some("GPT-6 Luna"),
                    &on,
                ),
            ),
            (
                "Long chat: the agent you leave sums it up",
                switching::card(&writing, claude, false, &on),
            ),
            (
                "Short chat, or right after the summary",
                switching::card(&switch(2, HandoffState::Preparing, ""), None, false, &on),
            ),
            (
                "The switch failed",
                switching::card(&failed, None, self.details, &on),
            ),
            (
                "Ready, waiting for a message",
                switching::card(
                    &switch(4, HandoffState::Completed, SUMMARY),
                    None,
                    false,
                    &on,
                ),
            ),
        ];
        v_flex()
            .w_full()
            .gap(space::s6())
            .children(states.into_iter().map(|(name, card)| state(name, card)))
    }

    /// The line a switch leaves in the conversation, by what was passed on.
    fn lines(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let written = format!("## Summary written by claude\n{SUMMARY}");
        let newest = "The last 12 of 80 messages, word for word. Left out or cut: 1 to 68.";
        let mut caught_up = switch(
            13,
            HandoffState::Completed,
            "What happened since your last reply.",
        );
        caught_up.context_from_seq = 24;
        let lines = [
            (
                "With a summary",
                switch(11, HandoffState::Completed, &written),
            ),
            (
                "With the messages alone",
                switch(12, HandoffState::Completed, newest),
            ),
            ("Back to an agent that was here before", caught_up),
            (
                "Back, with nothing new",
                switch(14, HandoffState::Completed, ""),
            ),
        ];
        let mut all = v_flex().w_full().gap(space::s6());
        for (name, switch) in lines {
            let id = switch.id;
            let toggle = cx.listener(move |this, _, _, cx| {
                if !this.opened.remove(&id) {
                    this.opened.insert(id);
                }
                cx.notify();
            });
            let line = switching::line(&switch, self.opened.contains(&id), toggle, window, cx);
            all = all.child(
                v_flex()
                    .w_full()
                    .gap(space::s2())
                    .child(group_label(name))
                    .child(line),
            );
        }
        all
    }
}

fn chat(window: &mut Window, cx: &mut Context<Switching>) -> Entity<ChatPanel> {
    let store = cx.new(ChatStore::sample_switch);
    cx.new(|cx| {
        ChatPanel::new(
            store,
            SWITCHING.to_owned(),
            "Rework the settings page".into(),
            window,
            cx,
        )
    })
}

/// A switch from Claude to Codex.
fn switch(id: i64, state: HandoffState, summary: &str) -> HandoffRecord {
    HandoffRecord {
        id,
        conversation_id: "gallery".to_owned(),
        from_provider: HarnessKind::Claude.id().to_owned(),
        to_provider: HarnessKind::Codex.id().to_owned(),
        state,
        summary: summary.to_owned(),
        summary_version: 1,
        context_from_seq: 1,
        context_to_seq: 80,
        destination_limit: 64_000,
        from_native_session_id: None,
        to_native_session_id: None,
        error: None,
        delivered_at: None,
        created_at: when::unix_now(),
        completed_at: None,
    }
}

/// One state of the drawer under its name, as wide as in a chat.
fn state(name: &'static str, card: Option<AnyElement>) -> Div {
    v_flex()
        .w_full()
        .gap(space::s2())
        .child(group_label(name))
        .child(
            div()
                // Its parts have the same ids in every state.
                .id(SharedString::from(name))
                .w(px(DRAWER))
                .max_w_full()
                .px(space::s3())
                .py(space::s2())
                .rounded(radius::XL)
                .border_1()
                .border_color(color::border_subtle())
                .bg(color::raised())
                .children(card),
        )
}

impl Render for Switching {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = v_flex()
            .w_full()
            .gap(space::s3())
            .child(
                v_flex()
                    .w_full()
                    .h(px(HEIGHT))
                    .rounded(radius::LG)
                    .border_1()
                    .border_color(color::border_subtle())
                    .bg(color::panel())
                    .overflow_hidden()
                    .child(self.chat.clone()),
            )
            .child(
                Button::new("switching-again")
                    .label("Start over")
                    .secondary()
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.chat = chat(window, cx);
                        cx.notify();
                    })),
            );
        let failed = transcript::notice_line(
            &NoticeLine {
                text: "Claude couldn't write a summary (You've hit your limit), so Codex got \
                       the newest messages instead."
                    .to_owned(),
                level: NoticeLevel::Warning,
            },
            false,
        );
        v_flex()
            .w_full()
            .gap(space::s4())
            .child(exhibit(
                "In a chat: send a message, then Skip, Cancel or wait",
                live,
            ))
            .child(exhibit("Over the composer", self.drawer(cx)))
            .child(exhibit("In the conversation", self.lines(window, cx)))
            .child(exhibit("When no summary could be written", failed))
    }
}
