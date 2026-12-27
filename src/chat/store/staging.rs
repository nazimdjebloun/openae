//! Provider and model choices that wait for the next message.

use super::activity::load_activities;
use super::helpers::{
    Page, entry_from_canonical, model_ref_from_spec, model_spec_from_ref, move_lines, push_stored,
    read_newest_page, remember_when_said, visible_handoff,
};
use super::*;

impl ChatStore {
    /// One conversation's live state, once it has been opened or created in
    /// this process.
    pub fn live(&self, conversation_id: &str) -> Option<&LiveSession> {
        self.chats.live(conversation_id)
    }

    /// The provider a conversation is currently active on.
    pub fn harness_of_conversation(&self, conversation_id: &str) -> HarnessKind {
        if let Some(live) = self.chats.live(conversation_id) {
            return live.harness;
        }
        self.row(conversation_id)
            .and_then(|row| HarnessKind::from_id(&row.record.active_provider))
            .unwrap_or(self.harness_kind)
    }

    /// The model a conversation is currently running with, from live state
    /// or the persisted conversation record.
    pub(super) fn active_model_of(&self, conversation_id: &str) -> Option<ModelRef> {
        if let Some(model) = self
            .chats
            .live(conversation_id)
            .and_then(|live| live.model.clone())
        {
            return Some(model);
        }
        self.row(conversation_id)
            .and_then(|row| row.record.model.as_ref())
            .map(model_ref_from_spec)
    }

    /// The provider and model staged for this conversation's next message,
    /// if any.
    pub fn pending_switch(&self, conversation_id: &str) -> Option<&PendingSwitch> {
        self.chats
            .staged(conversation_id)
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

    /// Whether a loaded conversation has not started yet: no stored
    /// messages, no executions and no handoff. Sessions adopted from a
    /// provider are never drafts — their history may exist only on the
    /// provider until it syncs into canonical messages. A native session
    /// already linked to a draft is an empty eager creation from before
    /// lazy creation; it carries no history and is simply replaced or
    /// reused.
    pub(super) fn is_draft_conversation(&self, conversation_id: &str) -> bool {
        let unused = self
            .chats
            .live(conversation_id)
            .is_some_and(LiveSession::unused);
        // One made just now has no row yet.
        unused
            && self.row(conversation_id).is_none_or(|row| {
                row.record.deleted_at.is_none() && !row.record.adopted && row.handoff.is_none()
            })
    }

    /// Whether the user has to pick a model before a conversation can start:
    /// nothing was sent in it, and it has no model or one that isn't offered.
    /// That one is kept, and counts again once it is.
    pub fn needs_model(&self, conversation_id: &str) -> bool {
        // Another chat's agent may start one with the provider's own default.
        if self.chats.get(conversation_id).is_some_and(Chat::sending) {
            return false;
        }
        let unsent = if self.chats.is_loaded(conversation_id) {
            self.is_draft_conversation(conversation_id)
        } else {
            self.row(conversation_id)
                .is_some_and(|row| row.never_sent && row.record.deleted_at.is_none())
        };
        let kind = self.harness_of_conversation(conversation_id);
        unsent
            && self
                .active_model_of(conversation_id)
                .is_none_or(|model| !self.offers(kind, &model))
    }

    /// The settings' default for new chats, when it is on `kind` and offered.
    fn default_on(&self, kind: HarnessKind) -> Option<(ModelRef, Option<String>)> {
        let (_, default) = self.default_chat().filter(|(on, _)| *on == kind)?;
        let model = ModelRef {
            provider_id: default.model.provider_id,
            model_id: default.model.model_id,
            name: String::new(),
        };
        self.offers(kind, &model).then_some((model, default.effort))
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
        let (mode, permission) = if moving {
            (
                self.mode_after_switch(conversation_id, kind),
                self.permission_after_switch(conversation_id, kind),
            )
        } else {
            (None, None)
        };
        let id = conversation_id.to_owned();
        self.db.write("store the draft's provider", move |db| {
            db.retarget_conversation(&id, kind.id(), spec.as_ref(), None, now)
        });
        if let Some(live) = self.chats.live_mut(conversation_id) {
            if moving {
                live.native_session_id = None;
                live.agent = None;
                live.permission = None;
                live.effort = None;
            }
            live.harness = kind;
            live.model = model;
        }
        if mode.is_some() {
            self.store_mode(conversation_id, mode.as_deref());
        }
        if permission.is_some() {
            self.store_permission(conversation_id, permission.as_deref());
        }
        self.chats.unstage(conversation_id);
        self.reload_row(conversation_id, cx);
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
        if !self.provider_available(to) {
            return;
        }
        if self.is_draft_conversation(conversation_id) {
            let here = self.harness_of_conversation(conversation_id) == to;
            let current = self.active_model_of(conversation_id).filter(|_| here);
            if here && !self.needs_model(conversation_id) {
                self.set_draft_target(conversation_id, to, current, cx);
            } else if let Some(model) = self.preferred_model(to) {
                self.set_draft_target(conversation_id, to, Some(model), cx);
            } else if let Some((model, effort)) = self.default_on(to) {
                self.set_draft_target(conversation_id, to, Some(model), cx);
                self.store_effort(conversation_id, effort.as_deref());
            } else {
                // The user looks through its models, and picks one.
                self.set_draft_target(conversation_id, to, current, cx);
            }
            return;
        }
        let active = self.harness_of_conversation(conversation_id);
        if to == active {
            self.chats.unstage(conversation_id);
        } else {
            let pending = self
                .chats
                .entry(conversation_id)
                .staged
                .get_or_insert_default();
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
            .chats
            .staged(conversation_id)
            .is_some_and(|pending| pending.provider.is_some());
        if !has_staged_provider
            && active_model
                .as_ref()
                .is_some_and(|active| same_model(active, &model))
        {
            self.chats.unstage(conversation_id);
        } else {
            // The effort in use carries over as long as the new model has
            // it (see `effort_choice`).
            let effort = self
                .effort_choice(conversation_id)
                .and_then(|choice| choice.current);
            let pending = self
                .chats
                .entry(conversation_id)
                .staged
                .get_or_insert_default();
            pending.model = Some(model);
            pending.effort = effort;
            let kept = self
                .effort_choice(conversation_id)
                .and_then(|choice| choice.current);
            if let Some(pending) = self.chats.staged_mut(conversation_id) {
                pending.effort = kept;
            }
        }
        cx.notify();
        cx.emit(ChatEvent::Changed);
    }

    /// Drops any staged provider/model switch without changing the active
    /// session.
    pub fn clear_pending_switch(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if self.chats.unstage(conversation_id).is_some() {
            cx.notify();
            cx.emit(ChatEvent::Changed);
        }
    }

    /// Whether a handoff is preparing for this conversation (sends are
    /// blocked meanwhile).
    pub fn handoff_preparing(&self, conversation_id: &str) -> bool {
        let handoff = match self.chats.live(conversation_id) {
            Some(live) => live.handoff.as_ref(),
            None => self
                .row(conversation_id)
                .and_then(|row| row.handoff.as_ref()),
        };
        handoff.is_some_and(|handoff| handoff.state == HandoffState::Preparing)
    }

    /// Reads the next older page of canonical history into a conversation's
    /// live transcript. Returns `false` when there is nothing older, or it is
    /// being read already.
    pub fn load_older_messages(&mut self, conversation_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(live) = self.chats.live_mut(conversation_id) else {
            return false;
        };
        if !live.has_older {
            return false;
        }
        let Some(oldest_seq) = live.oldest_seq else {
            live.has_older = false;
            return false;
        };
        let chat = self.chats.entry(conversation_id);
        if std::mem::replace(&mut chat.loading_older, true) {
            return false;
        }
        let id = conversation_id.to_owned();
        let conversation = id.clone();
        self.with_database(
            move |db| {
                read_newest_page(db, &conversation, oldest_seq, HISTORY_PAGE)
                    .log_err("chat", "read older messages")
                    .unwrap_or_default()
            },
            move |this, older, cx| {
                if let Some(chat) = this.chats.get_mut(&id) {
                    chat.loading_older = false;
                }
                // Read again meanwhile, it may start somewhere else.
                let Some(live) = this
                    .chats
                    .live_mut(&id)
                    .filter(|live| live.oldest_seq == Some(oldest_seq))
                else {
                    return;
                };
                add_older(live, older);
                this.changed(cx);
                this.transcript_changed(&id, cx);
            },
            cx,
        );
        true
    }

    /// Whether a conversation still has older canonical messages to load.
    pub fn has_older_messages(&self, conversation_id: &str) -> bool {
        self.chats
            .live(conversation_id)
            .is_some_and(|live| live.has_older)
    }
}

/// Reads a conversation: the newest canonical history page becomes the base
/// transcript, with execution and handoff state restored. Older pages load as
/// the transcript is scrolled up.
pub(super) fn read_live(db: &SessionStore, record: &ConversationRecord) -> LiveSession {
    let harness = HarnessKind::from_id(&record.active_provider).unwrap_or_default();
    let page = read_newest_page(db, &record.id, i64::MAX, HISTORY_PAGE)
        .log_err("chat", "read the messages")
        .unwrap_or_default();
    let folder = PathBuf::from(&record.folder);
    let mut live = LiveSession::blank(record.id.clone(), harness, folder);
    live.native_session_id = record.active_native_session_id.clone();
    live.title = record.title.clone();
    live.agent = record.agent.clone();
    live.permission = record.permission.clone();
    live.model = record.model.as_ref().map(model_ref_from_spec);
    live.effort = record.effort.clone();
    live.seen_execution_id = record.seen_execution_id;
    live.execution = db
        .latest_execution(&record.id)
        .log_err("chat", "read the last turn")
        .flatten();
    live.handoff = db
        .latest_handoff(&record.id)
        .log_err("chat", "read the last provider switch")
        .flatten()
        .filter(visible_handoff);
    let handoffs = db
        .handoffs(&record.id)
        .log_err("chat", "read what was handed over")
        .unwrap_or_default();
    for handoff in &handoffs {
        live.keep_handover(handoff);
    }
    live.activities = Arc::new(load_activities(db, &record.id));
    live.linked = db
        .linked_chats(&record.id)
        .log_err("chat", "read which chats are linked")
        .unwrap_or_default()
        .into_iter()
        .collect();
    live.oldest_seq = page.messages.first().map(|message| message.seq);
    live.has_older = page.has_older;
    live.began = page.began;
    for message in &page.messages {
        push_stored(&mut live, message);
    }
    live
}

/// Puts an older page of history in front of what is loaded.
fn add_older(live: &mut LiveSession, page: Page) {
    let older = page.messages;
    let Some(first) = older.first() else {
        live.has_older = false;
        return;
    };
    live.oldest_seq = Some(first.seq);
    live.has_older = page.has_older;
    live.began = page.began;
    let mut entries = Vec::with_capacity(older.len() + live.entries.len());
    let mut persisted = Vec::with_capacity(older.len() + live.persisted.len());
    for message in &older {
        if let Some(entry) = entry_from_canonical(message) {
            remember_when_said(live, message);
            entries.push(entry);
            persisted.push(Some(message.id));
        }
    }
    let added = entries.len();
    if added > 0 {
        for seam in &mut live.seams {
            *seam += added;
        }
        live.seams.push(added);
    }
    move_lines(live, |at| at + added);
    entries.append(&mut live.entries);
    persisted.append(&mut live.persisted);
    live.entries = entries;
    live.persisted = persisted;
}
