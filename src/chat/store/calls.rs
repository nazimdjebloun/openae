//! What the store's actions share: calling a provider without blocking the
//! window, and telling the views what changed.

use std::fmt::Display;

use gpui_kit::App;

use super::helpers::{first_title, is_meaningful_title, push_error, push_notice};
use super::*;
use crate::chat::drafts;
use crate::chat::ui::from_chat::from_chat;

/// What a provider handle needs to reach one conversation's session.
pub(super) struct SendTarget {
    pub(super) kind: HarnessKind,
    pub(super) harness: Arc<dyn Harness>,
    pub(super) session: SessionRef,
    /// The folder it works in.
    pub(super) folder: PathBuf,
    pub(super) setup: SessionSetup,
}

impl ChatStore {
    /// Runs `call` on a provider off the main thread, then `done` back here
    /// with what it returned.
    pub(super) fn provider_call<T: Send + 'static>(
        &self,
        harness: Arc<dyn Harness>,
        call: impl FnOnce(&dyn Harness) -> Result<T, HarnessError> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, HarnessError>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || call(harness.as_ref())).await;
            this.update(cx, |this, cx| done(this, result, cx)).ok();
        })
        .detach();
    }

    /// The connected provider and native session a conversation runs on.
    pub(super) fn send_target(&self, conversation_id: &str) -> Option<SendTarget> {
        let live = self.chats.live(conversation_id)?;
        Some(SendTarget {
            kind: live.harness,
            harness: self.harness_for(live.harness)?,
            session: SessionRef {
                provider_session_id: live.native_session_id.clone()?,
            },
            folder: live.folder.clone(),
            setup: live.setup(),
        })
    }

    /// Something the lists and headers show changed.
    pub(super) fn changed(&self, cx: &mut Context<Self>) {
        cx.notify();
        cx.emit(ChatEvent::Changed);
    }

    /// One conversation's transcript changed.
    pub(super) fn transcript_changed(&self, conversation_id: &str, cx: &mut Context<Self>) {
        cx.emit(ChatEvent::TranscriptUpdated {
            conversation_id: conversation_id.to_owned(),
        });
    }

    /// Shows a failure as a card in the conversation, headed by what openAE was
    /// doing.
    pub(super) fn report(
        &mut self,
        conversation_id: &str,
        doing: &str,
        error: impl Display,
        cx: &mut Context<Self>,
    ) {
        let detail = error.to_string();
        host::log::warn("chat", format_args!("{doing}: {detail}"));
        if let Some(live) = self.chats.live_mut(conversation_id) {
            push_error(
                live,
                ErrorLine::new(classify_error(&detail, None), Some(doing), detail),
            );
        }
        self.changed(cx);
        self.transcript_changed(conversation_id, cx);
    }

    /// Shows a status line in the conversation.
    pub(super) fn note(
        &mut self,
        conversation_id: &str,
        text: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.say(conversation_id, text.into(), NoticeLevel::Info, cx);
    }

    /// Shows a status line about something that didn't work out.
    pub(super) fn warn(
        &mut self,
        conversation_id: &str,
        text: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.say(conversation_id, text.into(), NoticeLevel::Warning, cx);
    }

    fn say(
        &mut self,
        conversation_id: &str,
        text: String,
        level: NoticeLevel,
        cx: &mut Context<Self>,
    ) {
        if let Some(live) = self.chats.live_mut(conversation_id) {
            push_notice(live, text, level);
        }
        self.changed(cx);
        self.transcript_changed(conversation_id, cx);
    }

    /// Keeps a message that waits for something before it goes out. Closing
    /// openAE meanwhile must not lose it.
    pub(super) fn hold_message(&self, conversation_id: &str, text: &str, cx: &mut Context<Self>) {
        // Another chat's agent wrote it, and hears when it didn't go out.
        if from_chat(text).is_none() {
            drafts::hold(conversation_id, text, &self.db, cx);
            cx.notify();
        }
    }

    /// The message that was sent and waits to go out: for a worktree, or for
    /// its agent. The transcript has it from the moment its turn starts.
    pub fn going_out(&self, conversation_id: &str, cx: &App) -> Option<String> {
        drafts::waiting(conversation_id, cx).filter(|_| !self.turn_active(conversation_id))
    }

    /// What a loaded chat is called. One whose first message is on its way out
    /// has that one's title already, which it gets once its turn starts.
    pub fn shown_title(&self, conversation_id: &str, cx: &App) -> Option<String> {
        let title = &self.live(conversation_id)?.title;
        if is_meaningful_title(title) {
            return Some(title.clone());
        }
        let said = self.going_out(conversation_id, cx);
        let first = said.map(|text| first_title(&text));
        Some(
            first
                .filter(|first| !first.is_empty())
                .unwrap_or_else(|| title.clone()),
        )
    }

    /// Gives a message that could not be sent back to its composer.
    pub(super) fn return_text(
        &mut self,
        conversation_id: &str,
        text: String,
        cx: &mut Context<Self>,
    ) {
        drafts::let_go(conversation_id, &self.db, cx);
        self.file_again(conversation_id, cx);
        // The user didn't write it. What went wrong is in the chat, and the
        // agent that wrote it is told.
        if from_chat(&text).is_some() {
            self.changed(cx);
            return;
        }
        drafts::give_back(conversation_id, &text, &self.db, cx);
        cx.emit(ChatEvent::SendFailed {
            conversation_id: conversation_id.to_owned(),
            text,
        });
        self.changed(cx);
    }
}
