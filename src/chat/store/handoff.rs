//! Moving a conversation to another provider.

use sessions::SessionError;

use super::helpers::{
    model_ref_from_spec, model_spec_from_ref, native_key, push_notice, visible_handoff,
};
use super::*;

impl ChatStore {
    /// Switches a conversation to another provider in place. Compaction takes
    /// a snapshot of the canonical history now; the destination provider is
    /// prepared for the same openAE conversation, but no turn is started. The
    /// prepared summary is delivered with the user's next message.
    pub fn handoff(&mut self, conversation_id: &str, to: HarnessKind, cx: &mut Context<Self>) {
        let _ = self.start_handoff(conversation_id, to, None, cx);
    }

    /// Starts preparing a provider handoff, optionally carrying the message
    /// whose send triggered it. Returns `false` when the switch was refused.
    pub(super) fn start_handoff(
        &mut self,
        conversation_id: &str,
        to: HarnessKind,
        queued: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.provider_enabled(to) {
            return false;
        }
        let now = when::unix_now();
        let Some(record) = self.row(conversation_id).map(|row| row.record.clone()) else {
            return false;
        };
        let Some(live) = self.chats.live(conversation_id) else {
            return false;
        };
        let from = live.harness;
        // Nothing to hand off for a draft: it is retargeted by its first
        // send, never by compaction.
        if record.deleted_at.is_some()
            || from == to
            || self.is_draft_conversation(conversation_id)
            || self.handoff_preparing(conversation_id)
        {
            return false;
        }
        let busy = !live.held.is_empty()
            || !matches!(live.status, SessionLiveStatus::Idle)
            || self.turn_active(conversation_id);
        let budget = summary_budget_for_provider(to.id()) as i64;
        let switch = NewHandoff {
            id: Some(self.db.new_id()),
            conversation_id: conversation_id.to_owned(),
            from_provider: from.id().to_owned(),
            to_provider: to.id().to_owned(),
            state: HandoffState::Preparing,
            context_from_seq: 1,
            // Counted when it is stored.
            context_to_seq: 0,
            destination_limit: budget,
            from_native_session_id: record.active_native_session_id.clone(),
            error: None,
            created_at: now,
            completed_at: None,
        };
        if busy {
            self.refuse_switch(switch, cx);
            return false;
        }
        let handoff = HandoffRecord::from(&switch);
        let handoff_id = handoff.id;
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.handoff = Some(handoff);
        }
        // Everything the switch depends on is settled now: what the user
        // staged for this provider, or what the conversation last used on it.
        let staged = self
            .chats
            .unstage(conversation_id)
            .filter(|pending| pending.provider == Some(to));
        let mode = {
            // Read back through the staged choice it may contain.
            if let Some(staged) = &staged {
                self.chats.entry(conversation_id).staged = Some(staged.clone());
            }
            let mode = self.mode_after_switch(conversation_id, to);
            self.chats.unstage(conversation_id);
            mode
        };
        let requested = staged.as_ref().and_then(|staged| staged.model.clone());
        let earlier = self.participation_of(conversation_id, to).cloned();
        let effort = match &requested {
            Some(_) => staged.as_ref().and_then(|staged| staged.effort.clone()),
            None => earlier
                .as_ref()
                .and_then(|participation| participation.effort.clone()),
        };
        let model = requested.or_else(|| {
            earlier
                .as_ref()
                .and_then(|participation| participation.model.as_ref())
                .map(model_ref_from_spec)
        });
        let plan = SwitchPlan {
            to,
            handoff_id,
            access: self.picked_access(conversation_id),
            earlier_session: earlier.map(|participation| participation.native_session_id),
            setup: SessionSetup {
                mode,
                model,
                effort,
            },
            root: self.root.clone(),
        };
        let chat = self.chats.entry(conversation_id);
        chat.staged_before = Some(staged.unwrap_or_else(|| PendingSwitch {
            provider: Some(to),
            ..PendingSwitch::default()
        }));
        if queued.is_some() {
            chat.queued = queued;
        }

        let title = record.title;
        let project_root = record.project_root;
        let stored = self.db.ask(move |db| Snapshot::store(db, switch));
        let id = conversation_id.to_owned();
        let connected = self.connected(to, cx);

        self.reload_lists(cx);
        self.changed(cx);

        cx.spawn(async move |this, cx| {
            let prepared = async {
                let snapshot = stored
                    .recv()
                    .await
                    .map_err(|_| "openAE is closing".to_owned())?
                    .map_err(|error| error.to_string())?;
                let summary = smol::unblock(move || {
                    compact_conversation(&CompactionInput {
                        title,
                        project_root,
                        from_provider: from.id().to_owned(),
                        to_provider: to.id().to_owned(),
                        prior_providers: snapshot.prior_providers,
                        messages: snapshot.messages,
                        budget_chars: budget as usize,
                    })
                })
                .await;
                let harness = connected
                    .recv()
                    .await
                    .map_err(|_| "openAE is closing".to_owned())??;
                let session = {
                    let plan = plan.clone();
                    smol::unblock(move || plan.open(harness.as_ref()))
                        .await
                        .map_err(|error| error.to_string())?
                };
                Ok::<_, String>((summary, session))
            }
            .await;
            this.update(cx, |this, cx| match prepared {
                Ok((summary, (native, setup))) => {
                    this.finish_handoff(&id, &plan, summary, native, setup, cx);
                }
                Err(error) => this.fail_preparing_handoff(&id, plan.handoff_id, error, cx),
            })
            .ok();
        })
        .detach();
        true
    }

    /// Remembers a switch asked for during a turn as a failed one, without
    /// touching the active provider.
    fn refuse_switch(&mut self, mut switch: NewHandoff, cx: &mut Context<Self>) {
        switch.state = HandoffState::Failed;
        switch.error =
            Some("Wait for the current turn to finish before switching providers.".to_owned());
        switch.completed_at = Some(switch.created_at);
        if let Some(live) = self.chats.live_mut(&switch.conversation_id) {
            live.handoff = Some(HandoffRecord::from(&switch));
        }
        self.db.write("record the refused switch", move |db| {
            switch.context_to_seq = db.max_seq(&switch.conversation_id)?;
            db.create_handoff(switch)
        });
        self.reload_lists(cx);
        self.changed(cx);
    }

    /// Atomically marks the handoff completed, switches the conversation's
    /// active provider (same openAE conversation id) and records the destination
    /// participation, then sends the message that asked for the switch.
    fn finish_handoff(
        &mut self,
        conversation_id: &str,
        plan: &SwitchPlan,
        summary: String,
        native: String,
        setup: SessionSetup,
        cx: &mut Context<Self>,
    ) {
        let (to, handoff_id) = (plan.to, plan.handoff_id);
        let finalize = HandoffFinalize {
            handoff_id,
            conversation_id: conversation_id.to_owned(),
            to_provider: to.id().to_owned(),
            summary,
            native_session_id: native.clone(),
            model: setup.model.as_ref().map(model_spec_from_ref),
            agent: setup.mode.clone(),
            effort: setup.effort.clone(),
            now: when::unix_now(),
        };
        let id = conversation_id.to_owned();
        self.with_database(
            move |db| {
                Ok::<_, SessionError>(if db.finalize_handoff(finalize)? {
                    db.handoff(handoff_id)?
                } else {
                    None
                })
            },
            move |this, finalized, cx| match finalized {
                Ok(Some(handoff)) => this.switched(&id, to, handoff, native, setup, cx),
                // Cancelled or the conversation was removed. The destination
                // provider session, if one was created, is left untouched on
                // the provider.
                Ok(None) => {
                    this.reload_lists(cx);
                    this.changed(cx);
                }
                Err(error) => {
                    this.fail_preparing_handoff(&id, handoff_id, error.to_string(), cx);
                }
            },
            cx,
        );
    }

    /// The conversation runs on its new provider now.
    fn switched(
        &mut self,
        conversation_id: &str,
        to: HarnessKind,
        handoff: HandoffRecord,
        native: String,
        setup: SessionSetup,
        cx: &mut Context<Self>,
    ) {
        self.chats.entry(conversation_id).staged_before = None;
        self.native_index
            .insert(native_key(Some(to), &native), conversation_id.to_owned());
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.harness = to;
            live.native_session_id = Some(native);
            live.status = SessionLiveStatus::Idle;
            live.held.clear();
            live.model = setup.model;
            live.agent = setup.mode;
            live.effort = setup.effort;
            live.handoff = Some(handoff);
            push_notice(
                live,
                format!(
                    "Conversation prepared for {}. The summary will be sent with your next message.",
                    to.label()
                ),
                NoticeLevel::Info,
            );
        }
        self.reload_lists(cx);
        self.changed(cx);
        // The message that triggered this switch goes out as soon as the
        // destination provider is ready; the handoff summary travels with it
        // through the normal send path.
        if let Some(text) = self.chats.take_queued(conversation_id)
            && !self.send(conversation_id, text.clone(), cx)
        {
            self.return_text(conversation_id, text, cx);
        }
    }

    /// Puts things back the way they were before a switch that didn't
    /// happen: the choice is staged again and the message is back in the
    /// composer, so sending it retries. It is never sent to the provider the
    /// user meant to leave.
    fn undo_switch(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let chat = self.chats.entry(conversation_id);
        let staged = chat.staged_before.take();
        if let Some(text) = chat.queued.take() {
            chat.staged = chat.staged.take().or(staged);
            self.return_text(conversation_id, text, cx);
        }
    }

    /// Marks the preparing handoff failed and keeps the previous provider.
    pub(super) fn fail_preparing_handoff(
        &mut self,
        conversation_id: &str,
        handoff_id: i64,
        error: String,
        cx: &mut Context<Self>,
    ) {
        host::log::warn("chat", format_args!("provider switch failed: {error}"));
        let id = conversation_id.to_owned();
        self.with_database(
            move |db| {
                db.fail_handoff(handoff_id, &error, when::unix_now())?;
                db.handoff(handoff_id)
            },
            move |this, handoff: Result<_, SessionError>, cx| {
                this.show_handoff(
                    &id,
                    handoff_id,
                    handoff
                        .log_err("chat", "record the failed switch")
                        .flatten(),
                );
                this.reload_lists(cx);
                this.changed(cx);
                this.undo_switch(&id, cx);
            },
            cx,
        );
    }

    /// Shows how the switch `handoff_id` stands now, unless there is a newer
    /// one. One that is gone, or that there is nothing to say about, is not
    /// shown.
    fn show_handoff(
        &mut self,
        conversation_id: &str,
        handoff_id: i64,
        handoff: Option<HandoffRecord>,
    ) {
        if let Some(live) = self.chats.live_mut(conversation_id)
            && live.handoff.as_ref().map(|current| current.id) == Some(handoff_id)
        {
            live.handoff = handoff.filter(visible_handoff);
        }
    }

    /// Cancels a handoff that is still preparing. The previous provider stays
    /// active and the canonical history is untouched.
    pub fn cancel_handoff(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let Some(handoff) = self
            .chats
            .live(conversation_id)
            .and_then(|live| live.handoff.clone())
        else {
            return;
        };
        if handoff.state != HandoffState::Preparing {
            return;
        }
        let (id, handoff_id) = (conversation_id.to_owned(), handoff.id);
        self.with_database(
            move |db| {
                db.cancel_handoff(handoff_id, when::unix_now())
                    .log_err("chat", "cancel the switch")
                    .unwrap_or(false)
            },
            move |this, cancelled, cx| {
                // It was just done, or had just failed.
                if !cancelled {
                    return;
                }
                this.show_handoff(&id, handoff_id, None);
                this.reload_lists(cx);
                this.changed(cx);
                this.undo_switch(&id, cx);
            },
            cx,
        );
    }

    /// Retries a failed handoff to its destination as a new handoff version.
    pub fn retry_handoff(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let Some(handoff) = self
            .chats
            .live(conversation_id)
            .and_then(|live| live.handoff.clone())
        else {
            return;
        };
        if handoff.state != HandoffState::Failed {
            return;
        }
        let Some(to) = HarnessKind::from_id(&handoff.to_provider) else {
            return;
        };
        self.handoff(conversation_id, to, cx);
    }

    /// Dismisses a failed or cancelled handoff banner without discarding the
    /// handoff row from history.
    pub fn dismiss_handoff(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if let Some(live) = self.chats.live_mut(conversation_id) {
            let dismissible = live
                .handoff
                .as_ref()
                .is_some_and(|handoff| handoff.state != HandoffState::Preparing);
            if dismissible {
                live.handoff = None;
            }
        }
        self.changed(cx);
    }
}

/// What a provider switch was asked to do, fixed when it starts.
#[derive(Clone)]
struct SwitchPlan {
    to: HarnessKind,
    handoff_id: i64,
    /// How much the mode in use allows, to pick the closest one when the
    /// destination's modes aren't known yet.
    access: Option<ModeAccess>,
    /// The session the conversation already has there.
    earlier_session: Option<String>,
    setup: SessionSetup,
    root: PathBuf,
}

impl SwitchPlan {
    /// Opens the destination session: the earlier one when there is one, a
    /// new one otherwise. Blocking. Returns the session and what it runs
    /// with.
    fn open(self, harness: &dyn Harness) -> Result<(String, SessionSetup), HarnessError> {
        let mut setup = self.setup;
        if setup.mode.is_none()
            && self.access.is_some()
            && let Ok(catalog) = harness.catalog()
        {
            setup.mode = catalog
                .mode_for_access(self.access)
                .map(|mode| mode.id.clone());
        }
        let Some(native) = self.earlier_session else {
            let session = harness.create_session(&self.root, &setup)?;
            return Ok((session.provider_session_id, setup));
        };
        let session = SessionRef {
            provider_session_id: native,
        };
        harness.attach(&session, &setup)?;
        // It may still be attached from before, running with what it had.
        if let Some(mode) = &setup.mode {
            harness.set_agent(
                &session,
                &AgentKindRef {
                    id: mode.clone(),
                    name: mode.clone(),
                    description: String::new(),
                    access: None,
                },
            )?;
        }
        if let Some(model) = &setup.model {
            harness.set_model(&session, model)?;
            if setup.effort.is_some() {
                harness.set_effort(&session, setup.effort.as_deref())?;
            }
        }
        Ok((session.provider_session_id, setup))
    }
}

/// The canonical history to summarize for the destination.
struct Snapshot {
    /// Every provider the conversation has run on, in first-use order.
    prior_providers: Vec<String>,
    messages: Vec<CanonicalMessage>,
}

impl Snapshot {
    /// Stores a switch and reads the history it covers: everything up to
    /// now. Only visible conversation data is read; reasoning is never part
    /// of the canonical history.
    fn store(db: &SessionStore, mut switch: NewHandoff) -> Result<Self, SessionError> {
        let id = switch.conversation_id.clone();
        switch.context_to_seq = db.max_seq(&id)?;
        let up_to = switch.context_to_seq;
        db.create_handoff(switch)?;
        Ok(Self {
            prior_providers: db
                .participations(&id)?
                .into_iter()
                .map(|participation| participation.provider_id)
                .collect(),
            messages: db.messages(&id, Some(up_to))?,
        })
    }
}
