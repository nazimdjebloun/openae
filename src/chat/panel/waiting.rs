//! A message that can't go out yet, because the agent is still at work. It
//! stays in the composer, and the drawer over it asks what to do: let the
//! turn end first, or stop it.

use super::*;
use crate::ui::tight;
use crate::ui::tokens;

/// What becomes of the message in the composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HeldMessage {
    /// The user is being asked.
    Asking,
    /// It goes out as soon as it can.
    Lined,
}

impl ChatPanel {
    /// Called instead of sending while sending is blocked. A second Enter
    /// takes the first answer.
    pub(super) fn hold_message(&mut self, cx: &mut Context<Self>) {
        self.held_message = Some(match self.held_message {
            None => HeldMessage::Asking,
            Some(_) => HeldMessage::Lined,
        });
        cx.notify();
    }

    /// The message was edited: one that was lined up is no longer the one the
    /// user agreed to send.
    pub(super) fn message_edited(&mut self, cx: &App) {
        let empty = self.input.read(cx).value().trim().is_empty() && self.attachments.is_empty();
        self.held_message = self
            .held_message
            .filter(|_| !empty)
            .map(|_| HeldMessage::Asking);
    }

    /// Sends a lined-up message once nothing is in its way. After a turn that
    /// failed it stays in the composer: the same would likely happen to it.
    pub(super) fn follow_held_message(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(held) = self.held_message else {
            return;
        };
        let store = self.store.read(cx);
        if store.send_blocked(&self.conversation_id).is_some() {
            return;
        }
        let failed = store
            .live(&self.conversation_id)
            .and_then(|live| live.execution.as_ref())
            .is_some_and(|execution| execution.state == ExecutionState::Failed);
        self.held_message = None;
        cx.notify();
        if held == HeldMessage::Lined && !failed {
            let conversation_id = self.conversation_id.clone();
            self.submit(&conversation_id, window, cx);
        }
    }

    fn stop_and_send(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        self.held_message = Some(HeldMessage::Lined);
        let conversation_id = self.conversation_id.clone();
        self.store
            .update(cx, |store, cx| store.interrupt(&conversation_id, cx));
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// The drawer's part about the message, while there is one.
    pub(super) fn held_message_part(
        &self,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let held = self.held_message?;
        let store = self.store.read(cx);
        let reason = store.send_blocked(&self.conversation_id)?;
        let running = store.turn_active(&self.conversation_id);
        let agent = snapshot.harness.label();
        let lined = held == HeldMessage::Lined;
        let (title, detail): (String, &str) = match (lined, running) {
            (true, true) => (
                format!("Sends when {agent} is done"),
                "Edit it to hold it back.",
            ),
            (true, false) => (
                "Sends as soon as it can".to_owned(),
                "Edit it to hold it back.",
            ),
            (false, true) => (
                format!("{agent} is still working"),
                "Your message is kept below.",
            ),
            (false, false) => (reason.to_owned(), "Your message is kept below."),
        };
        let mark = if lined {
            glyph("held-message-lined", Glyph::Queued, 16., color::accent())
        } else {
            glyph("held-message-asking", Glyph::Paused, 16., color::warning())
        };
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(text::sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color::text())
                    .child(title),
            )
            .child(
                div()
                    .text_size(text::xs())
                    .text_color(color::text_secondary())
                    .child(detail),
            );
        let stop = running.then(|| {
            Button::new("held-message-stop")
                .label("Stop and send now")
                .small()
                .secondary()
                .on_click(cx.listener(|this, _, window, cx| this.stop_and_send(window, cx)))
        });
        let other = if lined {
            Button::new("held-message-cancel")
                .label("Don't send")
                .small()
                .ghost()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.held_message = None;
                    this.focus_composer(window, cx);
                    cx.notify();
                }))
        } else {
            Button::new("held-message-line")
                .label("Send when it's done")
                .small()
                .primary()
                .tooltip("Enter")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.held_message = Some(HeldMessage::Lined);
                    this.focus_composer(window, cx);
                    cx.notify();
                }))
        };
        Some(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .gap_x(space::s2())
                .gap_y(space::s1())
                .items_center()
                .justify_end()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w(tokens::chat::HELD_WORDS)
                        .items_start()
                        .gap(space::s2())
                        .child(div().flex_shrink_0().pt(tight::XXS).child(mark))
                        .child(words),
                )
                .child(h_flex().flex_shrink_0().gap(space::s1()).map(|row| {
                    if lined {
                        row.child(other).children(stop)
                    } else {
                        row.children(stop).child(other)
                    }
                })),
        )
    }
}
