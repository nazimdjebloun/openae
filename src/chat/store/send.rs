//! Sending messages, and answering what the agent asks.
//!
//! Every message takes one path: [`ChatStore::send`] decides whether it can
//! go out now, waits for something first (a provider connecting, a staged
//! switch, a session being created) or is refused. A message that waited
//! and could not go out is handed back to the composer; none is dropped or
//! sent somewhere the user didn't choose.

use super::calls::SendTarget;
use sessions::SessionError;

use super::helpers::{
    Steered, first_title, hold_request, is_meaningful_title, model_spec_from_ref, move_lines,
    native_key, place_steered, push_notice, push_said, turn_resumes,
};
use super::modes::{new_chat_mode, new_chat_permission};
use super::*;
use crate::chat::drafts;

impl ChatStore {
    /// Sends one user prompt from a chat tab. Returns `false` when sending is
    /// blocked (a handoff is preparing, a turn is already active, the
    /// session is not ready); the text then stays in the composer.
    ///
    /// The user's text is stored as its own canonical user message. When a
    /// completed handoff is waiting, the provider receives the prepared
    /// summary, recent uncovered context and relevant tool outcomes together
    /// with the new message; the handoff is marked delivered only after the
    /// provider accepts the send.
    ///
    /// A chat that was done, archived or paused is among the others again from
    /// here on, and goes back where it was if the message can't go out.
    pub fn send(&mut self, conversation_id: &str, text: String, cx: &mut Context<Self>) -> bool {
        let accepted = self.send_now(conversation_id, text, cx);
        if accepted {
            self.take_out(conversation_id, cx);
        }
        accepted
    }

    fn send_now(&mut self, conversation_id: &str, text: String, cx: &mut Context<Self>) -> bool {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return false;
        }
        if self.steers(conversation_id) {
            return self.steer(conversation_id, text, cx);
        }
        if let Some(reason) = self.send_blocked(conversation_id) {
            self.note(conversation_id, reason, cx);
            return false;
        }
        // Its folder is gone: it goes on where that makes most sense, which
        // the drawer said.
        if let Some(way) = self
            .lost(conversation_id, cx)
            .and_then(|lost| lost.ways.first().copied())
        {
            return self.go_on_in(conversation_id, way, Some(text), cx);
        }
        // A conversation that has not started yet has no session to switch:
        // its picked provider/model only choose where the first message
        // goes, and no handoff is ever prepared for it.
        if self.is_draft_conversation(conversation_id) {
            let chat = self.chats.get(conversation_id);
            if chat.is_some_and(|chat| chat.new_worktree) {
                return self.send_in_new_worktree(conversation_id, text, cx);
            }
            return self.send_first_message(conversation_id, text, cx);
        }
        self.send_started(conversation_id, text, cx)
    }

    /// The newest message the user sent, for sending it again after a turn
    /// that failed.
    pub fn last_message(&self, conversation_id: &str) -> Option<String> {
        let live = self.chats.live(conversation_id)?;
        live.entries
            .iter()
            .rev()
            .find_map(|entry| match entry {
                TranscriptEntry::User { text } => Some(text.clone()),
                _ => None,
            })
            // Only the end of a long turn may be loaded.
            .or_else(|| Some(live.began.as_ref()?.text.clone()))
    }

    /// Sends the newest message once more. Nothing happens when there is
    /// none or a turn is running.
    pub fn send_again(&mut self, conversation_id: &str, cx: &mut Context<Self>) -> bool {
        match self.last_message(conversation_id) {
            Some(_) if self.turn_active(conversation_id) => false,
            Some(text) => self.send(conversation_id, text, cx),
            None => false,
        }
    }

    /// Why nothing can be sent right now, when that is so.
    pub fn send_blocked(&self, conversation_id: &str) -> Option<&'static str> {
        if self.handoff_preparing(conversation_id) {
            return Some("Preparing the conversation for the new provider. Sending is paused.");
        }
        if let Some(chat) = self.chats.get(conversation_id) {
            if chat.queued.is_some() {
                return Some("Your last message is still waiting to go out.");
            }
            if chat.applying {
                return Some("Applying the selected model. Sending is paused for a moment.");
            }
            if chat.making.is_some() {
                return Some("Getting the worktree ready. Sending is paused for a moment.");
            }
            if chat.creating {
                return Some("Starting the agent session. Sending is paused for a moment.");
            }
        }
        if self.turn_active(conversation_id) {
            return Some("A turn is already running. Wait for it to finish or stop it first.");
        }
        None
    }

    /// Takes the settings' choice of whether a message reaches an agent that
    /// is at work.
    pub fn set_steering(&mut self, on: bool) {
        self.steering = on;
    }

    /// Takes the settings' choice of whether the steps of a turn start
    /// unfolded.
    pub fn set_unfold_steps(&mut self, on: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.unfold_steps, on) != on {
            cx.notify();
        }
    }

    pub fn unfold_steps(&self) -> bool {
        self.unfold_steps
    }

    /// Whether a message sent now joins the running turn instead of waiting
    /// for its end. One meant for another provider or model has to wait: the
    /// turn goes on with the one it has.
    pub fn steers(&self, conversation_id: &str) -> bool {
        self.steering
            && self.chats.live(conversation_id).is_some_and(|live| {
                live.execution
                    .as_ref()
                    .is_some_and(|execution| execution.state.is_active())
            })
            && self.pending_switch(conversation_id).is_none()
            && !self.chats.get(conversation_id).is_some_and(Chat::sending)
            && !self.handoff_preparing(conversation_id)
            && self.send_target(conversation_id).is_some()
    }

    /// Hands a message to the agent in the middle of its turn. It shows
    /// below what is being written and takes its place in the conversation
    /// once that is complete, which is also when the agent reads it.
    fn steer(&mut self, conversation_id: &str, text: String, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.send_target(conversation_id) else {
            return false;
        };
        let Some(live) = self.chats.live_mut(conversation_id) else {
            return false;
        };
        self.steered += 1;
        let number = self.steered;
        live.steered.push(Steered {
            number,
            text: text.clone(),
            taken: false,
        });
        self.changed(cx);
        self.transcript_changed(conversation_id, cx);
        let id = conversation_id.to_owned();
        let session = target.session;
        let prompt = text.clone();
        self.provider_call(
            target.harness,
            move |harness| harness.steer(&session, &prompt),
            move |this, taken, cx| {
                let db = this.db.clone();
                let Some(live) = this.chats.live_mut(&id) else {
                    return;
                };
                let waiting = live.steered.iter().position(|one| one.number == number);
                match taken {
                    Ok(()) => {
                        if let Some(chat) = this.chats.get_mut(&id) {
                            chat.filed = None;
                        }
                        let Some(live) = this.chats.live_mut(&id) else {
                            return;
                        };
                        if let Some(waiting) = waiting {
                            live.steered[waiting].taken = true;
                            place_steered(&db, live, when::unix_now());
                        }
                        this.transcript_changed(&id, cx);
                    }
                    Err(error) => {
                        if let Some(waiting) = waiting {
                            live.steered.remove(waiting);
                            this.return_text(&id, text, cx);
                        }
                        this.report(&id, "Couldn't send the message", error, cx);
                    }
                }
            },
            cx,
        );
        true
    }

    /// Whether a turn is in flight, as far as openAE knows.
    pub fn turn_active(&self, conversation_id: &str) -> bool {
        match self.chats.live(conversation_id) {
            Some(live) => live
                .execution
                .as_ref()
                .is_some_and(|execution| execution.state.is_active()),
            None => self
                .row(conversation_id)
                .is_some_and(ConversationRow::working),
        }
    }

    /// Sends a message on a conversation that has already started: applies
    /// any staged provider/model choice, then dispatches the message.
    pub(super) fn send_started(
        &mut self,
        conversation_id: &str,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        // A picker choice is staged until the next message is sent. Sending
        // is what actually starts the handoff or model switch, so a misclick
        // can be reverted before anything runs.
        if let Some(staged) = self.chats.staged(conversation_id).cloned() {
            if let Some(to) = staged.provider
                && to != self.harness_of_conversation(conversation_id)
            {
                // A refused switch keeps the staged choice, so the user can
                // retry or undo it.
                return self.start_handoff(conversation_id, to, Some(text), None, cx);
            }
            let model = staged.model.filter(|model| {
                !self
                    .active_model_of(conversation_id)
                    .is_some_and(|active| same_model(&active, model))
            });
            if let Some(model) = model {
                // Not connected: the choice stays staged while the message
                // waits, and is applied when it goes out.
                let Some(target) = self.send_target(conversation_id) else {
                    let kind = self.harness_of_conversation(conversation_id);
                    return self.queue_until_connected(conversation_id, kind, text, cx);
                };
                self.chats.unstage(conversation_id);
                self.apply_model_then_send(conversation_id, target, model, staged.effort, text, cx);
                return true;
            }
            self.chats.unstage(conversation_id);
        }
        let Some(live) = self.chats.live(conversation_id) else {
            return false;
        };
        let kind = live.harness;
        if live.native_session_id.is_none() {
            return false;
        }
        let Some(target) = self.send_target(conversation_id) else {
            return self.queue_until_connected(conversation_id, kind, text, cx);
        };
        self.dispatch(conversation_id, target, text, cx)
    }

    /// Keeps a message until its provider is connected.
    pub(super) fn queue_until_connected(
        &mut self,
        conversation_id: &str,
        kind: HarnessKind,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(why) = self.provider_unavailable(kind) {
            self.report(conversation_id, "Couldn't send the message", why, cx);
            return false;
        }
        self.hold_message(conversation_id, &text, cx);
        self.chats.entry(conversation_id).queued = Some(text);
        self.note(
            conversation_id,
            format!(
                "Connecting to {}. Your message goes out as soon as it's ready.",
                kind.label()
            ),
            cx,
        );
        self.ensure_provider_connected(kind, cx);
        true
    }

    /// Sends the messages that waited for `kind` to connect.
    pub(super) fn flush_queued_sends(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        for (id, text) in self.take_queued(kind) {
            if !self.send(&id, text.clone(), cx) {
                self.return_text(&id, text, cx);
            }
        }
    }

    /// The messages waiting on `kind`. One whose provider switch is being
    /// prepared waits for that instead and is left alone.
    pub(super) fn take_queued(&mut self, kind: HarnessKind) -> Vec<(String, String)> {
        let ids: Vec<String> = self
            .chats
            .iter()
            .filter(|(id, chat)| {
                chat.queued.is_some()
                    && self.harness_of_conversation(id) == kind
                    && !self.handoff_preparing(id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        ids.into_iter()
            .filter_map(|id| self.chats.take_queued(&id).map(|text| (id, text)))
            .collect()
    }

    /// Shows the turn and its user message, stores them, then hands the
    /// prompt to the provider. A message that can't be stored is not sent.
    fn dispatch(
        &mut self,
        conversation_id: &str,
        target: SendTarget,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let to_tell = self
            .chats
            .get_mut(conversation_id)
            .map(|chat| std::mem::take(&mut chat.to_tell));
        let Some(live) = self.chats.live_mut(conversation_id) else {
            return false;
        };
        let now = when::unix_now();
        let kind = target.kind;
        let turn = ExecutionRecord::queued(
            self.db.new_id(),
            conversation_id,
            kind.id(),
            Some(&target.session.provider_session_id),
            now,
        );
        let turn_id = turn.id;
        let message_id = self.db.new_id();
        // They were about the turn before.
        live.notices.clear();
        live.limits.clear();
        live.errors.clear();
        push_said(live, message_id, text.clone(), now);
        for words in to_tell.into_iter().flatten() {
            push_notice(live, words, NoticeLevel::Warning);
        }
        live.streaming_text.clear();
        live.streaming_thinking.clear();
        live.execution = Some(turn.clone());
        let provisional = self.title_from_first_message(conversation_id, &text, now);

        let mut message = NewMessage::user(text.clone(), Some(kind.id().to_owned()), now);
        message.id = Some(message_id);
        message.execution_id = Some(turn_id);
        let id = conversation_id.to_owned();
        let conversation = id.clone();
        self.with_database(
            move |db| store_turn(db, &conversation, kind, &turn, message),
            move |this, stored, cx| {
                let (prompt, handoff_id) = match stored {
                    Ok(stored) => {
                        // It is part of the conversation now.
                        drafts::let_go(&id, &this.db, cx);
                        if let Some(chat) = this.chats.get_mut(&id) {
                            chat.filed = None;
                        }
                        stored
                    }
                    Err(error) => {
                        this.take_back(&id, message_id);
                        this.fail_turn(&id, turn_id, &error.to_string());
                        this.report(&id, "Couldn't save this message", error, cx);
                        this.return_text(&id, text, cx);
                        this.reload_row(&id, cx);
                        return;
                    }
                };
                if let Some(handoff) = handoff_id
                    && let Some(live) = this.chats.live_mut(&id)
                {
                    live.brought.insert(message_id, handoff);
                    this.transcript_changed(&id, cx);
                }
                let SendTarget {
                    harness,
                    session,
                    folder,
                    setup,
                    ..
                } = target;
                this.provider_call(
                    harness,
                    move |harness| {
                        // A session whose process ended is started again here.
                        harness.attach(&session, &folder, &setup)?;
                        harness.send(&session, &prompt)
                    },
                    move |this, sent, cx| match sent {
                        Ok(()) => {
                            this.handoff_delivered(&id, handoff_id, cx);
                            if let Some(provisional) = provisional {
                                this.have_titled(&id, provisional, text, cx);
                            }
                        }
                        Err(error) => {
                            this.fail_turn(&id, turn_id, &error.to_string());
                            this.report(&id, "Couldn't send the message", error, cx);
                            this.reload_row(&id, cx);
                        }
                    },
                    cx,
                );
            },
            cx,
        );
        // OpenCode reads a project's rules anew when they change, and says so
        // to nobody.
        if kind == HarnessKind::OpenCode {
            self.load_catalog(kind, cx);
        }
        self.reload_row(conversation_id, cx);
        self.changed(cx);
        self.transcript_changed(conversation_id, cx);
        true
    }

    /// Takes a message that could not be stored out of the transcript.
    fn take_back(&mut self, conversation_id: &str, message_id: i64) {
        if let Some(live) = self.chats.live_mut(conversation_id)
            && let Some(index) = live.persisted.iter().position(|id| *id == Some(message_id))
        {
            live.entries.remove(index);
            live.persisted.remove(index);
            live.seams.retain(|seam| *seam != index);
            for seam in &mut live.seams {
                if *seam > index {
                    *seam -= 1;
                }
            }
            move_lines(live, |at| at - usize::from(at > index));
            live.said_at.remove(&message_id);
        }
    }

    /// Gives an untitled conversation a readable title straight away, which
    /// is returned. It has to do until there is a better one.
    fn title_from_first_message(
        &mut self,
        conversation_id: &str,
        text: &str,
        now: i64,
    ) -> Option<String> {
        let locked = self
            .row(conversation_id)
            .is_some_and(|row| row.record.title_locked);
        let live = self.chats.live_mut(conversation_id)?;
        let title = first_title(text);
        if is_meaningful_title(&live.title) || locked || title.is_empty() {
            return None;
        }
        live.title.clone_from(&title);
        let (id, stored) = (conversation_id.to_owned(), title.clone());
        self.db.write("store the conversation's title", move |db| {
            db.auto_title_conversation(&id, &stored, now)
        });
        Some(title)
    }

    fn handoff_delivered(
        &mut self,
        conversation_id: &str,
        handoff_id: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        if let Some(handoff_id) = handoff_id {
            let now = when::unix_now();
            self.db
                .write("record that the summary was sent", move |db| {
                    db.mark_handoff_delivered(handoff_id, now)
                });
            if let Some(live) = self.chats.live_mut(conversation_id) {
                live.handoff.take_if(|handoff| handoff.id == handoff_id);
            }
        }
        self.reload_row(conversation_id, cx);
        self.changed(cx);
    }

    /// Closes the turn `turn_id` as failed, unless it already ended.
    fn fail_turn(&mut self, conversation_id: &str, turn_id: i64, error: &str) {
        let now = when::unix_now();
        if let Some(live) = self.chats.live_mut(conversation_id)
            && let Some(turn) = &mut live.execution
            && turn.id == turn_id
            && turn.finish(ExecutionState::Failed, Some(error), now)
        {
            live.held.clear();
            live.status = SessionLiveStatus::Idle;
        }
        // From what is stored: the conversation may not be loaded any more.
        let error = error.to_owned();
        self.db.write("close the failed turn", move |db| {
            let Some(mut turn) = db.execution(turn_id)? else {
                return Ok(());
            };
            turn.finish(ExecutionState::Failed, Some(&error), now);
            db.save_execution(&turn)
        });
    }

    /// Sends the first message of a conversation that has not started yet.
    /// The draft's chosen provider, model, mode and effort are where the
    /// conversation begins: create its native session there — or reuse an
    /// eagerly created empty one from before lazy creation — then dispatch
    /// the plain message. No handoff is ever prepared. If creation fails the
    /// draft is kept and `SendFailed` hands the text back to the composer.
    fn send_first_message(
        &mut self,
        conversation_id: &str,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(live) = self.chats.live(conversation_id) else {
            return false;
        };
        let kind = live.harness;
        let mut setup = live.setup();
        if setup.model.is_none() {
            setup.model = self.preferred_model(kind);
        }
        let folder = live.folder.clone();
        let existing = live.native_session_id.clone();
        let Some(harness) = self.harness_for(kind) else {
            return self.queue_until_connected(conversation_id, kind, text, cx);
        };
        let to_start_in = self.mode_to_start_in(conversation_id);
        let permission_to_start = self.permission_to_start_in(conversation_id);
        // Sent before the provider's modes were read: they are asked for on
        // the way.
        let ask_modes = to_start_in.is_none() && setup.mode.is_none() && existing.is_none();
        let default_mode = self.provider_prefs.get(kind.id()).mode;
        if let Some(mode) = to_start_in {
            setup.mode = mode;
        }
        if let Some(permission) = permission_to_start {
            setup.permission = permission;
        }
        let default_permission = self.provider_prefs.get(kind.id()).permission;
        self.chats.entry(conversation_id).creating = true;
        self.hold_message(conversation_id, &text, cx);
        let id = conversation_id.to_owned();
        let model = setup.model.clone();
        self.provider_call(
            harness,
            move |harness| {
                if ask_modes
                    && let Some(catalog) = harness
                        .catalog(Some(&folder))
                        .log_err("chat", "read the provider's permission modes")
                {
                    setup.mode = new_chat_mode(&catalog, default_mode.as_deref());
                    if !catalog.permissions.is_empty() && setup.permission.is_none() {
                        setup.permission =
                            new_chat_permission(&catalog, default_permission.as_deref());
                    }
                }
                let session = match existing {
                    Some(native) => {
                        let session = SessionRef {
                            provider_session_id: native,
                        };
                        harness.attach(&session, &folder, &setup)?;
                        if let Some(model) = &setup.model {
                            harness.set_model(&session, model)?;
                        }
                        session
                    }
                    None => harness.create_session(&folder, &setup)?,
                };
                Ok((session, setup.mode, setup.permission))
            },
            move |this, created, cx| {
                match created {
                    Ok((session, mode, permission)) => {
                        // Kept with the conversation: a later change of the
                        // default is for the chats after it.
                        if let Some(live) = this.chats.live_mut(&id) {
                            if live.agent.is_none() {
                                live.agent = mode;
                            }
                            if live.permission.is_none() {
                                live.permission = permission;
                            }
                        }
                        this.start_in(&id, kind, model, session, text, cx);
                    }
                    Err(error) => this.start_failed(&id, error, text, cx),
                }
            },
            cx,
        );
        true
    }

    /// Records the native session a draft now runs on, then sends its first
    /// message there.
    fn start_in(
        &mut self,
        conversation_id: &str,
        kind: HarnessKind,
        model: Option<ModelRef>,
        session: SessionRef,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let native = session.provider_session_id;
        let id = conversation_id.to_owned();
        let conversation = id.clone();
        let (spec, session) = (model.as_ref().map(model_spec_from_ref), native.clone());
        self.with_database(
            move |db| {
                let now = when::unix_now();
                db.retarget_conversation(
                    &conversation,
                    kind.id(),
                    spec.as_ref(),
                    Some(&session),
                    now,
                )
            },
            move |this, stored, cx| {
                match stored {
                    Ok(true) => {}
                    Ok(false) => {
                        return this.start_failed(&id, "the conversation was deleted", text, cx);
                    }
                    Err(error) => return this.start_failed(&id, error, text, cx),
                }
                this.runs_on(&id, kind, model, native);
                this.reload_row(&id, cx);
                this.changed(cx);
                if !this.send_started(&id, text.clone(), cx) {
                    this.return_text(&id, text, cx);
                }
            },
            cx,
        );
    }

    /// The draft has its session now.
    fn runs_on(
        &mut self,
        conversation_id: &str,
        kind: HarnessKind,
        model: Option<ModelRef>,
        native: String,
    ) {
        self.native_index
            .insert(native_key(Some(kind), &native), conversation_id.to_owned());
        self.chats.entry(conversation_id).creating = false;
        let picked = self.chats.live_mut(conversation_id).map(|live| {
            live.harness = kind;
            live.native_session_id = Some(native);
            live.model = model;
            (
                live.agent.clone(),
                live.permission.clone(),
                live.effort.clone(),
            )
        });
        // The participation exists only now, so the choices made on the
        // draft are stored with it too.
        if let Some((mode, permission, effort)) = picked {
            if mode.is_some() {
                self.store_mode(conversation_id, mode.as_deref());
            }
            if permission.is_some() {
                self.store_permission(conversation_id, permission.as_deref());
            }
            if effort.is_some() {
                self.store_effort(conversation_id, effort.as_deref());
            }
        }
    }

    /// The draft got no session: its first message goes back to the composer.
    fn start_failed(
        &mut self,
        conversation_id: &str,
        error: impl std::fmt::Display,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = self.chats.get_mut(conversation_id) {
            chat.creating = false;
        }
        let detail = error.to_string();
        // A delegated child that could not start must not stay "running":
        // its parent waits on an answer that will never come.
        if let Some(record) = self.delegation_of_child(conversation_id) {
            self.set_delegation_record_state(
                &record.id,
                sessions::DelegationState::Failed,
                Some(detail.clone()),
                when::unix_now(),
            );
            self.pump_delegations(&record.parent_chat_id, cx);
        }
        self.report(
            conversation_id,
            "Couldn't start the agent session",
            detail,
            cx,
        );
        self.return_text(conversation_id, text, cx);
    }

    /// Applies a staged model (and its effort) on the active provider, then
    /// sends the message. If the provider rejects the model, the message
    /// goes back to the composer: it was meant for the other model.
    fn apply_model_then_send(
        &mut self,
        conversation_id: &str,
        target: SendTarget,
        model: ModelRef,
        effort: Option<String>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.chats.entry(conversation_id).applying = true;
        self.hold_message(conversation_id, &text, cx);
        self.changed(cx);
        let id = conversation_id.to_owned();
        let applied = model.clone();
        let level = effort.clone();
        let SendTarget {
            harness,
            session,
            folder,
            setup,
            ..
        } = target;
        self.provider_call(
            harness,
            move |harness| {
                harness.attach(&session, &folder, &setup)?;
                apply_model(harness, &session, &setup, &applied, level.as_deref())
            },
            move |this, switched, cx| {
                if let Some(chat) = this.chats.get_mut(&id) {
                    chat.applying = false;
                }
                if let Err(error) = switched {
                    this.report(&id, "Couldn't switch the model", error, cx);
                    this.return_text(&id, text, cx);
                    return;
                }
                this.store_model(&id, &model);
                this.store_effort(&id, effort.as_deref());
                this.reload_row(&id, cx);
                this.changed(cx);
                if !this.send(&id, text.clone(), cx) {
                    this.return_text(&id, text, cx);
                }
            },
            cx,
        );
    }

    /// Records the active provider's model, on screen and on disk.
    pub(super) fn store_model(&mut self, conversation_id: &str, model: &ModelRef) {
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.model = Some(model.clone());
        }
        let (id, model) = (conversation_id.to_owned(), model_spec_from_ref(model));
        let now = when::unix_now();
        self.db.write("store the model", move |db| {
            db.set_conversation_model(&id, Some(&model), now)
        });
    }

    /// Stops the running turn.
    pub fn interrupt(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        // Stopping the parent stops what it delegated, and a wait in flight
        // no longer describes it.
        self.end_delegation_wait(conversation_id);
        self.cancel_delegations_of(conversation_id, cx);
        // Still waiting for its provider: taking the message back is all
        // there is to stop.
        if !self.handoff_preparing(conversation_id)
            && let Some(text) = self.chats.take_queued(conversation_id)
        {
            self.return_text(conversation_id, text, cx);
            return;
        }
        let Some(target) = self.send_target(conversation_id) else {
            return;
        };
        let id = conversation_id.to_owned();
        let session = target.session;
        self.provider_call(
            target.harness,
            move |harness| harness.interrupt(&session),
            move |this, stopped, cx| {
                if let Err(error) = stopped {
                    this.report(&id, "Couldn't stop the agent", error, cx);
                }
            },
            cx,
        );
    }

    /// Answers a pending permission request.
    pub fn decide(
        &mut self,
        conversation_id: &str,
        request_id: String,
        decision: PermissionDecision,
        cx: &mut Context<Self>,
    ) {
        let id = request_id.clone();
        self.reply(
            conversation_id,
            &request_id,
            move |harness, session| harness.decide(session, &id, decision),
            cx,
        );
    }

    /// Answers a pending question.
    pub fn answer(
        &mut self,
        conversation_id: &str,
        question_id: String,
        answers: BTreeMap<String, FormValue>,
        cx: &mut Context<Self>,
    ) {
        let id = question_id.clone();
        self.reply(
            conversation_id,
            &question_id,
            move |harness, session| harness.answer(session, &id, answers),
            cx,
        );
    }

    /// Replies to one held request. It leaves the queue at once, so the next
    /// one shows without waiting for the provider; if the reply doesn't get
    /// through it comes back.
    fn reply(
        &mut self,
        conversation_id: &str,
        request_id: &str,
        reply: impl FnOnce(&dyn Harness, &SessionRef) -> Result<(), HarnessError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = self.settle_held(conversation_id, request_id) else {
            return;
        };
        self.changed(cx);
        let Some(target) = self.send_target(conversation_id) else {
            self.report(
                conversation_id,
                "Couldn't send your answer",
                "The agent is no longer connected.",
                cx,
            );
            return;
        };
        let id = conversation_id.to_owned();
        let session = target.session;
        self.provider_call(
            target.harness,
            move |harness| reply(harness, &session),
            move |this, replied, cx| match replied {
                Ok(()) => {}
                // Answered elsewhere, or its turn ended: nothing to redo.
                Err(HarnessError::RequestGone) => {}
                Err(error) => {
                    if this.turn_active(&id) {
                        this.hold(&id, request);
                    }
                    this.report(&id, "Couldn't send your answer", error, cx);
                }
            },
            cx,
        );
    }

    /// Takes one request off the conversation's queue and carries its turn
    /// on when it was the last.
    fn settle_held(&mut self, conversation_id: &str, request_id: &str) -> Option<HeldRequest> {
        let db = self.db.clone();
        let live = self.chats.live_mut(conversation_id)?;
        let request = live.settle(request_id)?;
        if live.held.is_empty() {
            turn_resumes(&db, live, when::unix_now());
        }
        Some(request)
    }

    /// Puts a request in the conversation's queue.
    fn hold(&mut self, conversation_id: &str, request: HeldRequest) {
        let db = self.db.clone();
        if let Some(live) = self.chats.live_mut(conversation_id) {
            hold_request(&db, live, request, when::unix_now());
        }
    }
}

/// Switches a session's model and the effort that goes with it.
pub(super) fn apply_model(
    harness: &dyn Harness,
    session: &SessionRef,
    before: &SessionSetup,
    model: &ModelRef,
    effort: Option<&str>,
) -> Result<(), HarnessError> {
    harness.set_model(session, model)?;
    if effort.is_some() || before.effort.is_some() {
        harness.set_effort(session, effort)?;
    }
    Ok(())
}

/// The half-written answer that came last in a conversation, when `kind`
/// doesn't have it in its session.
fn forgotten_answer(
    db: &SessionStore,
    conversation_id: &str,
    kind: HarnessKind,
) -> Result<Option<CanonicalMessage>, SessionError> {
    // Behind it is at most what the user said since without an answer.
    const NEWEST: usize = 20;
    let last = db
        .messages_tail(conversation_id, NEWEST)?
        .into_iter()
        .rfind(|message| message.kind != sessions::MessageKind::User)
        .filter(|message| {
            message.kind == sessions::MessageKind::Assistant
                && message.provider_id.as_deref() == Some(kind.id())
        });
    let Some((turn, answer)) = last.and_then(|last| Some((last.execution_id?, last))) else {
        return Ok(None);
    };
    Ok(db
        .execution(turn)?
        .filter(|turn| turn.state == ExecutionState::Interrupted)
        .filter(|turn| match kind {
            HarnessKind::Codex => true,
            // It keeps what it wrote when the user stops it, but not when
            // openAE closed on it.
            HarnessKind::Claude => turn.error.is_some(),
            HarnessKind::Grok | HarnessKind::Antigravity => turn.error.is_some(),
            HarnessKind::OpenCode => false,
        })
        .map(|_| answer))
}

/// Stores a turn and the message that starts it. Returns the prompt for the
/// provider and the handoff whose summary it brings, if there is one to
/// bring.
fn store_turn(
    db: &SessionStore,
    conversation_id: &str,
    kind: HarnessKind,
    turn: &ExecutionRecord,
    mut message: NewMessage,
) -> Result<(String, Option<i64>), SessionError> {
    // Before the message itself is stored: the package has only what was
    // said before it.
    let undelivered = db.undelivered_handoff(conversation_id)?;
    let prompt = match &undelivered {
        Some(handoff) => {
            let recent = db.messages_after(conversation_id, handoff.context_to_seq)?;
            build_handoff_package(&handoff.summary, &recent, &message.text, kind.label())
        }
        None => match forgotten_answer(db, conversation_id, kind)? {
            Some(answer) => build_cut_off_package(&answer, &message.text),
            None => message.text.clone(),
        },
    };
    let handoff_id = undelivered.map(|handoff| handoff.id);
    message.handoff_id = handoff_id;
    db.save_execution(turn)?;
    db.append_message(conversation_id, message)?;
    Ok((prompt, handoff_id))
}
