//! Driving the store without a provider, for headless tests.

use super::helpers::*;
use super::staging::read_live;
use super::*;

impl ChatStore {
    pub(super) fn apply_event_to(
        &mut self,
        kind_hint: Option<HarnessKind>,
        conversation_id: &str,
        event: AgentEvent,
        cx: &mut Context<Self>,
    ) {
        let effect = self.apply_event_inner(kind_hint, conversation_id, event.clone());
        self.publish_effect(effect, conversation_id, cx);
        self.answer_permission_automatically(conversation_id, &event, cx);
        self.sync_delegation_for_child(conversation_id, cx);
    }

    pub(super) fn publish_effect(
        &mut self,
        effect: EventEffect,
        conversation_id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(kind) = effect.refresh_sessions {
            self.reload_lists(cx);
            self.refresh_sessions(kind, cx);
        }
        if effect.changed {
            self.changed(cx);
        }
        if effect.transcript {
            cx.emit(ChatEvent::TranscriptUpdated {
                conversation_id: conversation_id.to_owned(),
            });
        }
        if effect.sync_transcript {
            self.request_transcript_sync(conversation_id, cx);
        }
    }

    /// Feeds one event into the store without a live harness, for headless
    /// tests of the chat interface. The conversation is created in the
    /// in-memory database if it does not exist yet.
    pub(crate) fn apply_event_for_test(
        &mut self,
        conversation_id: &str,
        event: AgentEvent,
        cx: &mut Context<Self>,
    ) {
        self.ensure_live_for_test(conversation_id);
        self.apply_event_to(None, conversation_id, event, cx);
    }

    /// Pushes one transcript entry without a live harness, for headless tests
    /// that need user messages or replayed history. Non-reasoning entries are
    /// stored canonically so handoffs can compact them.
    pub(crate) fn push_entry_for_test(
        &mut self,
        conversation_id: &str,
        entry: TranscriptEntry,
        cx: &mut Context<Self>,
    ) {
        self.ensure_live_for_test(conversation_id);
        let Some(mut live) = self.chats.take_live(conversation_id) else {
            return;
        };
        let now = when::unix_now();
        let provider_id = live.harness.id().to_owned();
        let persisted = match &entry {
            TranscriptEntry::User { text } => self
                .db
                .direct()
                .append_message(
                    conversation_id,
                    NewMessage::user(text.clone(), Some(provider_id), now),
                )
                .ok()
                .map(|message| message.id),
            TranscriptEntry::AssistantText { text } => self
                .db
                .direct()
                .append_message(
                    conversation_id,
                    NewMessage::assistant(text.clone(), Some(provider_id), now),
                )
                .ok()
                .map(|message| message.id),
            TranscriptEntry::Tool {
                id,
                name,
                ok,
                summary,
            } => self
                .db
                .direct()
                .append_message(
                    conversation_id,
                    NewMessage::tool(
                        name.clone(),
                        *ok,
                        summary.clone(),
                        Some(id.clone()),
                        Some(provider_id),
                        now,
                    ),
                )
                .ok()
                .map(|message| message.id),
            TranscriptEntry::Reasoning { .. } => None,
        };
        live.entries.push(entry);
        live.persisted.push(persisted);
        self.chats.load(live);
        self.read_lists_now();
        cx.notify();
        cx.emit(ChatEvent::Changed);
        cx.emit(ChatEvent::TranscriptUpdated {
            conversation_id: conversation_id.to_owned(),
        });
    }

    /// The live session for `conversation_id`, created if absent, for
    /// headless tests.
    pub(crate) fn live_mut_for_test(&mut self, conversation_id: &str) -> &mut LiveSession {
        self.ensure_live_for_test(conversation_id);
        self.chats
            .live_mut(conversation_id)
            .expect("live session was just ensured")
    }

    pub(super) fn ensure_live_for_test(&mut self, conversation_id: &str) {
        if self.chats.is_loaded(conversation_id) {
            return;
        }
        let now = when::unix_now();
        let kind = HarnessKind::default();
        if self
            .db
            .direct()
            .conversation(conversation_id)
            .ok()
            .flatten()
            .is_none()
        {
            let _ = self.db.direct().create_conversation(NewConversation {
                id: conversation_id.to_owned(),
                project_id: self.project.as_str().to_owned(),
                checkout_id: None,
                title: "New chat".to_owned(),
                active_provider: kind.id().to_owned(),
                active_native_session_id: Some(format!("native-{conversation_id}")),
                agent: None,
                permission: None,
                model: None,
                adopted: false,
                created_at: now,
            });
        }
        if let Some(record) = self
            .db
            .direct()
            .conversation(conversation_id)
            .ok()
            .flatten()
        {
            let live = read_live(self.db.direct(), &record);
            self.chats.load(live);
            self.read_lists_now();
        }
    }

    /// The checkout of the project's main folder.
    pub(crate) fn main_checkout_for_test(&self) -> i64 {
        let folders = self.db.direct().folders(&self.project);
        folders.expect("the project's folders")[0].0
    }

    /// Re-reads the session list rows from SQLite, for tests that seed the
    /// database directly.
    pub(crate) fn reload_for_test(&mut self) {
        self.read_lists_now();
    }

    /// Creates a populated conversation directly in the session database,
    /// for tests that need canonical history and provider participation.
    pub(crate) fn seed_conversation_for_test(
        &mut self,
        provider: HarnessKind,
        title: &str,
        messages: Vec<NewMessage>,
    ) -> String {
        let now = when::unix_now();
        let id = new_conversation_id();
        let native = format!("native-{id}");
        let _ = self.db.direct().create_conversation(NewConversation {
            id: id.clone(),
            project_id: self.project.as_str().to_owned(),
            checkout_id: None,
            title: title.to_owned(),
            active_provider: provider.id().to_owned(),
            active_native_session_id: Some(native),
            agent: None,
            permission: None,
            model: None,
            adopted: false,
            created_at: now,
        });
        for message in messages {
            let _ = self.db.direct().append_message(&id, message);
        }
        if let Some(record) = self.db.direct().conversation(&id).ok().flatten() {
            let live = read_live(self.db.direct(), &record);
            self.chats.load(live);
        }
        self.read_lists_now();
        id
    }
}
