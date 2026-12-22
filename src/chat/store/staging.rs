//! Provider and model choices that wait for the next message.

use super::activity::load_activities;
use super::helpers::{
    entry_from_canonical, model_ref_from_spec, model_spec_from_ref, visible_handoff,
};
use super::*;

impl ChatStore {
    /// One conversation's live state, once it has been opened or created in
    /// this process.
    pub fn live(&self, conversation_id: &str) -> Option<&LiveSession> {
        self.live.get(conversation_id)
    }

    /// The provider a conversation is currently active on.
    pub fn harness_of_conversation(&self, conversation_id: &str) -> HarnessKind {
        if let Some(live) = self.live.get(conversation_id) {
            return live.harness;
        }
        if let Some(kind) = self.kinds.get(conversation_id) {
            return *kind;
        }
        self.conversations
            .iter()
            .find(|row| row.record.id == conversation_id)
            .and_then(|row| HarnessKind::from_id(&row.record.active_provider))
            .unwrap_or(self.harness_kind)
    }

    /// The model a conversation is currently running with, from live state
    /// or the persisted conversation record.
    pub(super) fn active_model_of(&self, conversation_id: &str) -> Option<ModelRef> {
        if let Some(model) = self
            .live
            .get(conversation_id)
            .and_then(|live| live.model.clone())
        {
            return Some(model);
        }
        self.conversations
            .iter()
            .find(|row| row.record.id == conversation_id)
            .and_then(|row| row.record.model.as_ref())
            .map(model_ref_from_spec)
    }

    /// The provider and model staged for this conversation's next message,
    /// if any.
    pub fn pending_switch(&self, conversation_id: &str) -> Option<&PendingSwitch> {
        self.pending_switches
            .get(conversation_id)
            .filter(|pending| !pending.is_empty())
    }

    /// The provider staged for the next message, when it differs from the
    /// active provider.
    pub fn staged_provider(&self, conversation_id: &str) -> Option<HarnessKind> {
        self.pending_switch(conversation_id)
            .and_then(|pending| pending.provider)
    }

    /// The model staged for the next message, when it differs from the active
    /// model.
    #[cfg(test)]
    pub fn staged_model(&self, conversation_id: &str) -> Option<&ModelRef> {
        self.pending_switch(conversation_id)
            .and_then(|pending| pending.model.as_ref())
    }

    /// Whether a conversation record has not started yet: no canonical
    /// messages, no executions and no handoff. Sessions adopted from a
    /// provider are never drafts — their history may exist only on the
    /// provider until it syncs into canonical messages. A native session
    /// already linked to a draft is an empty eager creation from before
    /// lazy creation; it carries no history and is simply replaced or
    /// reused.
    pub(super) fn record_is_draft(&self, record: &ConversationRecord) -> bool {
        record.deleted_at.is_none()
            && record.external_origin.is_none()
            && self.sessions_db.max_seq(&record.id).unwrap_or(0) == 0
            && self
                .sessions_db
                .latest_execution(&record.id)
                .ok()
                .flatten()
                .is_none()
            && self
                .sessions_db
                .latest_handoff(&record.id)
                .ok()
                .flatten()
                .is_none()
    }

    /// Whether a conversation has not started yet (see `record_is_draft`).
    pub(super) fn is_draft_conversation(&self, conversation_id: &str) -> bool {
        self.sessions_db
            .conversation(conversation_id)
            .ok()
            .flatten()
            .is_some_and(|record| self.record_is_draft(&record))
    }

    /// Records a provider/model choice for a conversation that has not
    /// started yet. This is a local draft choice only: it persists the
    /// destination on the conversation row, creates no provider session and
    /// stages no switch, so picking back and forth before the first message
    /// changes nothing on any provider.
    pub(super) fn set_draft_target(
        &mut self,
        conversation_id: &str,
        kind: HarnessKind,
        model: Option<ModelRef>,
        cx: &mut Context<Self>,
    ) {
        let now = when::unix_now();
        let spec = model.as_ref().map(model_spec_from_ref);
        let moving = self.harness_of_conversation(conversation_id) != kind;
        // Worked out while the old provider's mode is still known.
        let mode = moving
            .then(|| self.mode_after_switch(conversation_id, kind))
            .flatten();
        self.sessions_db
            .retarget_conversation(conversation_id, kind.id(), spec.as_ref(), None, now)
            .log_err("chat", "store the draft's provider");
        if let Some(live) = self.live.get_mut(conversation_id) {
            if moving {
                live.native_session_id = None;
                live.agent = None;
                live.effort = None;
            }
            live.harness = kind;
            live.model = model;
        }
        if mode.is_some() {
            self.store_mode(conversation_id, mode.as_deref());
        }
        self.kinds.insert(conversation_id.to_owned(), kind);
        self.pending_switches.remove(conversation_id);
        self.reload_lists();
        self.ensure_provider_connected(kind, cx);
        cx.notify();
        cx.emit(ChatEvent::Changed);
    }

    /// Stages a provider switch for the next sent message. Selecting the
    /// active provider again cancels the staged switch and any staged model,
    /// so a misclick can be reverted before sending. On a conversation that
    /// has not started yet there is nothing to switch: the choice simply
    /// becomes its draft destination.
    pub fn stage_provider(
        &mut self,
        conversation_id: &str,
        to: HarnessKind,
        cx: &mut Context<Self>,
    ) {
        if !self.provider_enabled(to) {
            return;
        }
        if self.is_draft_conversation(conversation_id) {
            let model = if self.harness_of_conversation(conversation_id) == to {
                self.active_model_of(conversation_id)
            } else {
                self.preferred_model(to)
            };
            self.set_draft_target(conversation_id, to, model, cx);
            return;
        }
        let active = self.harness_of_conversation(conversation_id);
        if to == active {
            self.pending_switches.remove(conversation_id);
        } else {
            let pending = self
                .pending_switches
                .entry(conversation_id.to_owned())
                .or_default();
            if pending.provider != Some(to) {
                *pending = PendingSwitch::default();
            }
            pending.provider = Some(to);
            self.ensure_provider_connected(to, cx);
        }
        cx.notify();
        cx.emit(ChatEvent::Changed);
    }

    /// Stages a model for the next sent message. Picking the active model
    /// while no provider switch is staged clears the pending switch. On a
    /// conversation that has not started yet the pick simply becomes its
    /// draft model; the provider session is created with it on first send.
    pub fn stage_model(&mut self, conversation_id: &str, model: ModelRef, cx: &mut Context<Self>) {
        if self.is_draft_conversation(conversation_id) {
            let kind = self.harness_of_conversation(conversation_id);
            self.set_draft_target(conversation_id, kind, Some(model), cx);
            return;
        }
        let active_model = self.active_model_of(conversation_id);
        let has_staged_provider = self
            .pending_switches
            .get(conversation_id)
            .is_some_and(|pending| pending.provider.is_some());
        if !has_staged_provider
            && active_model
                .as_ref()
                .is_some_and(|active| same_model(active, &model))
        {
            self.pending_switches.remove(conversation_id);
        } else {
            // The effort in use carries over as long as the new model has
            // it (see `effort_choice`).
            let effort = self
                .effort_choice(conversation_id)
                .and_then(|choice| choice.current);
            let pending = self
                .pending_switches
                .entry(conversation_id.to_owned())
                .or_default();
            pending.model = Some(model);
            pending.effort = effort;
            let kept = self
                .effort_choice(conversation_id)
                .and_then(|choice| choice.current);
            if let Some(pending) = self.pending_switches.get_mut(conversation_id) {
                pending.effort = kept;
            }
        }
        cx.notify();
        cx.emit(ChatEvent::Changed);
    }

    /// Drops any staged provider/model switch without changing the active
    /// session.
    pub fn clear_pending_switch(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if self.pending_switches.remove(conversation_id).is_some() {
            cx.notify();
            cx.emit(ChatEvent::Changed);
        }
    }

    /// Whether a handoff is preparing for this conversation (sends are
    /// blocked meanwhile).
    pub fn handoff_preparing(&self, conversation_id: &str) -> bool {
        self.live
            .get(conversation_id)
            .and_then(|live| live.handoff.as_ref())
            .is_some_and(|handoff| handoff.state == HandoffState::Preparing)
            || self
                .sessions_db
                .preparing_handoff(conversation_id)
                .ok()
                .flatten()
                .is_some()
    }

    /// Seeds a live session from SQLite: the newest canonical history page
    /// becomes the base transcript, with execution and handoff state
    /// restored. Older pages load as the transcript is scrolled up.
    pub(super) fn make_live_from_db(&self, record: &ConversationRecord) -> LiveSession {
        let harness = HarnessKind::from_id(&record.active_provider).unwrap_or_default();
        let messages = self
            .sessions_db
            .messages_tail(&record.id, HISTORY_PAGE)
            .unwrap_or_default();
        let mut live = LiveSession::blank(record.id.clone(), harness);
        live.native_session_id = record.active_native_session_id.clone();
        live.title = record.title.clone();
        live.agent = record.agent.clone();
        live.model = record.model.as_ref().map(model_ref_from_spec);
        live.effort = record.effort.clone();
        live.seen_execution_id = record.seen_execution_id;
        live.execution = self.sessions_db.latest_execution(&record.id).ok().flatten();
        live.handoff = self
            .sessions_db
            .latest_handoff(&record.id)
            .ok()
            .flatten()
            .filter(visible_handoff);
        live.activities = Arc::new(load_activities(&self.sessions_db, &record.id));
        live.oldest_seq = messages.first().map(|message| message.seq);
        live.has_older = messages.len() == HISTORY_PAGE
            && messages.first().is_some_and(|message| message.seq > 1);
        for message in &messages {
            if let Some(entry) = entry_from_canonical(message) {
                live.entries.push(entry);
                live.persisted.push(Some(message.id));
            }
        }
        live
    }

    /// Loads the next older page of canonical history into a conversation's
    /// live transcript. Returns `false` when there is nothing older to load.
    pub fn load_older_messages(&mut self, conversation_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(live) = self.live.get(conversation_id) else {
            return false;
        };
        if !live.has_older || !self.loading_older.insert(conversation_id.to_owned()) {
            return false;
        }
        let Some(oldest_seq) = live.oldest_seq else {
            if let Some(live) = self.live.get_mut(conversation_id) {
                live.has_older = false;
            }
            self.loading_older.remove(conversation_id);
            return false;
        };
        let older = self
            .sessions_db
            .messages_before(conversation_id, oldest_seq, HISTORY_PAGE)
            .unwrap_or_default();
        self.loading_older.remove(conversation_id);
        let Some(live) = self.live.get_mut(conversation_id) else {
            return false;
        };
        if older.is_empty() {
            live.has_older = false;
            return false;
        }
        let mut entries: Vec<TranscriptEntry> =
            Vec::with_capacity(older.len() + live.entries.len());
        let mut persisted: Vec<Option<i64>> =
            Vec::with_capacity(older.len() + live.persisted.len());
        for message in &older {
            if let Some(entry) = entry_from_canonical(message) {
                entries.push(entry);
                persisted.push(Some(message.id));
            }
        }
        let added = entries.len();
        live.oldest_seq = older.first().map(|message| message.seq);
        live.has_older = older.len() == HISTORY_PAGE && live.oldest_seq.is_some_and(|seq| seq > 1);
        entries.append(&mut live.entries);
        persisted.append(&mut live.persisted);
        live.entries = entries;
        live.persisted = persisted;
        if added == 0 {
            return false;
        }
        cx.notify();
        cx.emit(ChatEvent::TranscriptUpdated {
            conversation_id: conversation_id.to_owned(),
        });
        true
    }

    /// Whether a conversation still has older canonical messages to load.
    pub fn has_older_messages(&self, conversation_id: &str) -> bool {
        self.live
            .get(conversation_id)
            .is_some_and(|live| live.has_older)
    }
}
