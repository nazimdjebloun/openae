//! Sending messages, and answering what the agent asks.
//!
//! Every message takes one path: [`ChatStore::send`] decides whether it can
//! go out now, waits for something first (a provider connecting, a staged
//! switch, a session being created) or is refused. A message that waited
//! and could not go out is handed back to the composer; none is dropped or
//! sent somewhere the user didn't choose.

use super::calls::SendTarget;
use super::helpers::{
    Steered, hold_request, model_spec_from_ref, native_key, place_steered, remember_when_said,
    resume_execution,
};
use super::modes::new_chat_mode;
use super::*;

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
    pub fn send(&mut self, conversation_id: &str, text: String, cx: &mut Context<Self>) -> bool {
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
        // A conversation that has not started yet has no session to switch:
        // its picked provider/model only choose where the first message
        // goes, and no handoff is ever prepared for it.
        if self.is_draft_conversation(conversation_id) {
            return self.send_first_message(conversation_id, text, cx);
        }
        self.send_started(conversation_id, text, cx)
    }

    /// The newest message the user sent, for sending it again after a turn
    /// that failed.
    pub fn last_message(&self, conversation_id: &str) -> Option<String> {
        let live = self.chats.live(conversation_id)?;
        live.entries.iter().rev().find_map(|entry| match entry {
            TranscriptEntry::User { text } => Some(text.clone()),
            _ => None,
        })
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
                let db = this.sessions_db.clone();
                let Some(live) = this.chats.live_mut(&id) else {
                    return;
                };
                let waiting = live.steered.iter().position(|one| one.number == number);
                match taken {
                    Ok(()) => {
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
        self.chats
            .live(conversation_id)
            .and_then(|live| live.execution.as_ref())
            .is_some_and(|execution| execution.state.is_active())
            || self
                .sessions_db
                .active_execution(conversation_id)
                .ok()
                .flatten()
                .is_some()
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
                return self.start_handoff(conversation_id, to, Some(text), cx);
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
    fn queue_until_connected(
        &mut self,
        conversation_id: &str,
        kind: HarnessKind,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.provider_enabled(kind) {
            self.report(
                conversation_id,
                "Couldn't send the message",
                format!("{} is switched off in settings.", kind.label()),
                cx,
            );
            return false;
        }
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

    /// Records the turn and its user message, then hands the prompt to the
    /// provider.
    fn dispatch(
        &mut self,
        conversation_id: &str,
        target: SendTarget,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = when::unix_now();
        let kind = target.kind;
        let provider_id = kind.id().to_owned();
        // Build the handoff package before storing the new user message, so
        // "recent uncovered messages" are only earlier canonical messages.
        let undelivered = self
            .sessions_db
            .undelivered_handoff(conversation_id)
            .ok()
            .flatten();
        let handoff_id = undelivered.as_ref().map(|handoff| handoff.id);
        let prompt = match &undelivered {
            Some(handoff) => {
                let recent = self
                    .sessions_db
                    .messages_after(conversation_id, handoff.context_to_seq)
                    .unwrap_or_default();
                build_handoff_package(&handoff.summary, &recent, &text, kind.label())
            }
            None => text.clone(),
        };
        let execution = match self.sessions_db.create_execution(
            conversation_id,
            &provider_id,
            Some(&target.session.provider_session_id),
            now,
        ) {
            Ok(execution) => execution,
            Err(error) => {
                self.report(conversation_id, "Couldn't record this turn", error, cx);
                return false;
            }
        };
        let mut user_message = NewMessage::user(text.clone(), Some(provider_id), now);
        user_message.execution_id = Some(execution.id);
        user_message.handoff_id = handoff_id;
        let stored = match self
            .sessions_db
            .append_message(conversation_id, user_message)
        {
            Ok(message) => message,
            Err(error) => {
                self.sessions_db
                    .finish_execution(
                        execution.id,
                        ExecutionState::Failed,
                        now,
                        Some(&error.to_string()),
                    )
                    .log_err("chat", "close the failed turn");
                self.report(conversation_id, "Couldn't save this message", error, cx);
                return false;
            }
        };
        let title = self.title_from_first_message(conversation_id, &text, now);
        let Some(live) = self.chats.live_mut(conversation_id) else {
            return false;
        };
        // They were about the turn before.
        live.notices.clear();
        live.errors.clear();
        live.persisted.resize(live.entries.len(), None);
        remember_when_said(live, &stored);
        live.entries.push(TranscriptEntry::User { text });
        live.persisted.push(Some(stored.id));
        live.streaming_text.clear();
        live.streaming_thinking.clear();
        live.execution = Some(execution.clone());
        if let Some(title) = title {
            live.title = title;
        }
        self.reload_lists();
        self.changed(cx);
        self.transcript_changed(conversation_id, cx);

        let id = conversation_id.to_owned();
        let SendTarget {
            harness,
            session,
            setup,
            ..
        } = target;
        self.provider_call(
            harness,
            move |harness| {
                // A session whose process ended is started again here.
                harness.attach(&session, &setup)?;
                harness.send(&session, &prompt)
            },
            move |this, sent, cx| match sent {
                Ok(()) => this.handoff_delivered(&id, handoff_id, cx),
                Err(error) => {
                    this.fail_turn(&id, execution.id, &error.to_string());
                    this.report(&id, "Couldn't send the message", error, cx);
                    this.reload_lists();
                }
            },
            cx,
        );
        true
    }

    /// Gives an untitled conversation a readable title straight away.
    fn title_from_first_message(
        &self,
        conversation_id: &str,
        text: &str,
        now: i64,
    ) -> Option<String> {
        let record = self
            .sessions_db
            .conversation(conversation_id)
            .ok()
            .flatten()?;
        if record.title != "New chat" || record.title_locked {
            return None;
        }
        let first_line = text.lines().next().unwrap_or("").trim();
        if first_line.is_empty() {
            return None;
        }
        let title: String = first_line.chars().take(48).collect();
        self.sessions_db
            .auto_title_conversation(conversation_id, &title, now)
            .unwrap_or(false)
            .then_some(title)
    }

    fn handoff_delivered(
        &mut self,
        conversation_id: &str,
        handoff_id: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        if let Some(handoff_id) = handoff_id
            && self
                .sessions_db
                .mark_handoff_delivered(handoff_id, when::unix_now())
                .unwrap_or(false)
            && let Some(live) = self.chats.live_mut(conversation_id)
            && live.handoff.as_ref().map(|handoff| handoff.id) == Some(handoff_id)
        {
            live.handoff = None;
        }
        self.reload_lists();
        self.changed(cx);
    }

    /// Closes the turn `execution_id` as failed, unless it already ended.
    fn fail_turn(&mut self, conversation_id: &str, execution_id: i64, error: &str) {
        let still_open = self
            .sessions_db
            .active_execution(conversation_id)
            .ok()
            .flatten()
            .is_some_and(|active| active.id == execution_id);
        if still_open {
            self.sessions_db
                .finish_execution(
                    execution_id,
                    ExecutionState::Failed,
                    when::unix_now(),
                    Some(error),
                )
                .log_err("chat", "close the failed turn");
        }
        let latest = self
            .sessions_db
            .latest_execution(conversation_id)
            .ok()
            .flatten();
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.execution = latest;
            if still_open {
                live.held.clear();
                live.status = SessionLiveStatus::Idle;
            }
        }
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
        let existing = live.native_session_id.clone();
        let Some(harness) = self.harness_for(kind) else {
            return self.queue_until_connected(conversation_id, kind, text, cx);
        };
        let to_start_in = self.mode_to_start_in(conversation_id);
        // Sent before the provider's modes were read: they are asked for on
        // the way.
        let ask_modes = to_start_in.is_none() && setup.mode.is_none() && existing.is_none();
        let default_mode = self.provider_prefs.get(kind.id()).mode;
        if let Some(mode) = to_start_in {
            setup.mode = mode;
        }
        self.chats.entry(conversation_id).creating = true;
        let id = conversation_id.to_owned();
        let root = self.root.clone();
        let model = setup.model.clone();
        self.provider_call(
            harness,
            move |harness| {
                if ask_modes
                    && let Some(catalog) = harness
                        .catalog()
                        .log_err("chat", "read the provider's permission modes")
                {
                    setup.mode = new_chat_mode(&catalog, default_mode.as_deref());
                }
                let session = match existing {
                    Some(native) => {
                        let session = SessionRef {
                            provider_session_id: native,
                        };
                        harness.attach(&session, &setup)?;
                        if let Some(model) = &setup.model {
                            harness.set_model(&session, model)?;
                        }
                        session
                    }
                    None => harness.create_session(&root, &setup)?,
                };
                Ok((session, setup.mode))
            },
            move |this, created, cx| {
                if let Some(chat) = this.chats.get_mut(&id) {
                    chat.creating = false;
                }
                let session = match created {
                    Ok((session, mode)) => {
                        // Kept with the conversation: a later change of the
                        // default is for the chats after it.
                        if let Some(live) = this.chats.live_mut(&id)
                            && live.agent.is_none()
                        {
                            live.agent = mode;
                        }
                        session
                    }
                    Err(error) => {
                        this.report(&id, "Couldn't start the agent session", error, cx);
                        this.return_text(&id, text, cx);
                        return;
                    }
                };
                if let Err(error) = this.bind_session(&id, kind, model, &session) {
                    this.report(&id, "Couldn't start the agent session", error, cx);
                    this.return_text(&id, text, cx);
                    return;
                }
                this.reload_lists();
                this.changed(cx);
                if !this.send_started(&id, text.clone(), cx) {
                    this.return_text(&id, text, cx);
                }
            },
            cx,
        );
        true
    }

    /// Records the native session a draft now runs on.
    fn bind_session(
        &mut self,
        conversation_id: &str,
        kind: HarnessKind,
        model: Option<ModelRef>,
        session: &SessionRef,
    ) -> Result<(), String> {
        let native = &session.provider_session_id;
        let spec = model.as_ref().map(model_spec_from_ref);
        let stored = self
            .sessions_db
            .retarget_conversation(
                conversation_id,
                kind.id(),
                spec.as_ref(),
                Some(native),
                when::unix_now(),
            )
            .map_err(|error| error.to_string())?;
        if !stored {
            return Err("the conversation was deleted".to_owned());
        }
        self.native_index
            .insert(native_key(Some(kind), native), conversation_id.to_owned());
        let picked = self.chats.live_mut(conversation_id).map(|live| {
            live.harness = kind;
            live.native_session_id = Some(native.clone());
            live.model = model;
            (live.agent.clone(), live.effort.clone())
        });
        // The participation exists only now, so the choices made on the
        // draft are stored with it too.
        if let Some((mode, effort)) = picked {
            if mode.is_some() {
                self.store_mode(conversation_id, mode.as_deref());
            }
            if effort.is_some() {
                self.store_effort(conversation_id, effort.as_deref());
            }
        }
        Ok(())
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
        self.changed(cx);
        let id = conversation_id.to_owned();
        let applied = model.clone();
        let level = effort.clone();
        let SendTarget {
            harness,
            session,
            setup,
            ..
        } = target;
        self.provider_call(
            harness,
            move |harness| {
                harness.attach(&session, &setup)?;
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
                this.reload_lists();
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
        self.sessions_db
            .set_conversation_model(
                conversation_id,
                Some(&model_spec_from_ref(model)),
                when::unix_now(),
            )
            .log_err("chat", "store the model");
    }

    /// Stops the running turn.
    pub fn interrupt(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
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
        let db = self.sessions_db.clone();
        let live = self.chats.live_mut(conversation_id)?;
        let request = live.settle(request_id)?;
        if live.held.is_empty() {
            resume_execution(&db, &mut live.execution, when::unix_now());
        }
        Some(request)
    }

    /// Puts a request in the conversation's queue.
    fn hold(&mut self, conversation_id: &str, request: HeldRequest) {
        let db = self.sessions_db.clone();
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
