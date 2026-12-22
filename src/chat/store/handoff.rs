//! Moving a conversation to another provider.

use super::helpers::{
    model_ref_from_spec, model_spec_from_ref, native_key, push_error, push_notice, visible_handoff,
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
        let Some(record) = self
            .sessions_db
            .conversation(conversation_id)
            .ok()
            .flatten()
        else {
            return false;
        };
        if record.deleted_at.is_some() {
            return false;
        }
        let from = HarnessKind::from_id(&record.active_provider).unwrap_or_else(|| {
            self.live
                .get(conversation_id)
                .map_or(self.harness_kind, |live| live.harness)
        });
        if from == to {
            return false;
        }
        if self.record_is_draft(&record) {
            // Nothing to hand off: an unstarted conversation is retargeted
            // by its first send, never by compaction.
            return false;
        }
        if self
            .sessions_db
            .preparing_handoff(conversation_id)
            .ok()
            .flatten()
            .is_some()
        {
            return false;
        }
        let live_busy = self.live.get(conversation_id).is_some_and(|live| {
            !live.held.is_empty()
                || !matches!(live.status, SessionLiveStatus::Idle)
                || live
                    .execution
                    .as_ref()
                    .is_some_and(|execution| execution.state.is_active())
        });
        let db_busy = self
            .sessions_db
            .active_execution(conversation_id)
            .ok()
            .flatten()
            .is_some();
        let max_seq = self.sessions_db.max_seq(conversation_id).unwrap_or(0);
        let budget = summary_budget_for_provider(to.id()) as i64;

        if live_busy || db_busy {
            // Remember the refused switch as a failed handoff without
            // touching the active provider.
            let failed = self.sessions_db.create_handoff(NewHandoff {
                conversation_id: conversation_id.to_owned(),
                from_provider: from.id().to_owned(),
                to_provider: to.id().to_owned(),
                state: HandoffState::Failed,
                context_from_seq: 1,
                context_to_seq: max_seq,
                destination_limit: budget,
                from_native_session_id: record.active_native_session_id.clone(),
                error: Some(
                    "Wait for the current turn to finish before switching providers.".to_owned(),
                ),
                created_at: now,
                completed_at: Some(now),
            });
            if let Ok(failed) = failed {
                if let Some(live) = self.live.get_mut(conversation_id) {
                    live.handoff = Some(failed);
                }
                self.reload_lists();
                cx.notify();
                cx.emit(ChatEvent::Changed);
            }
            return false;
        }

        if !self.live.contains_key(conversation_id) {
            let live = self.make_live_from_db(&record);
            self.live.insert(conversation_id.to_owned(), live);
        }
        let created = self.sessions_db.create_handoff(NewHandoff {
            conversation_id: conversation_id.to_owned(),
            from_provider: from.id().to_owned(),
            to_provider: to.id().to_owned(),
            state: HandoffState::Preparing,
            context_from_seq: 1,
            context_to_seq: max_seq,
            destination_limit: budget,
            from_native_session_id: record.active_native_session_id.clone(),
            error: None,
            created_at: now,
            completed_at: None,
        });
        let handoff = match created {
            Ok(handoff) => handoff,
            Err(error) => {
                if let Some(live) = self.live.get_mut(conversation_id) {
                    let detail = error.to_string();
                    push_error(
                        live,
                        ErrorLine::new(
                            classify_error(&detail, None),
                            Some("Couldn't start the provider switch"),
                            detail,
                        ),
                    );
                }
                cx.notify();
                cx.emit(ChatEvent::Changed);
                return false;
            }
        };
        if let Some(live) = self.live.get_mut(conversation_id) {
            live.handoff = Some(handoff.clone());
        }
        // Everything the switch depends on is settled now: what the user
        // staged for this provider, or what the conversation last used on it.
        let staged = self
            .pending_switches
            .remove(conversation_id)
            .filter(|pending| pending.provider == Some(to));
        let mode = {
            // Read back through the staged choice it may contain.
            if let Some(staged) = &staged {
                self.pending_switches
                    .insert(conversation_id.to_owned(), staged.clone());
            }
            let mode = self.mode_after_switch(conversation_id, to);
            self.pending_switches.remove(conversation_id);
            mode
        };
        let requested = staged.as_ref().and_then(|staged| staged.model.clone());
        let earlier = self
            .sessions_db
            .participation(conversation_id, to.id())
            .ok()
            .flatten();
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
            handoff_id: handoff.id,
            access: self.picked_access(conversation_id),
            earlier_session: earlier.map(|participation| participation.native_session_id),
            setup: SessionSetup {
                mode,
                model,
                effort,
            },
            root: self.root.clone(),
        };
        self.staged_before.insert(
            conversation_id.to_owned(),
            staged.unwrap_or_else(|| PendingSwitch {
                provider: Some(to),
                ..PendingSwitch::default()
            }),
        );
        if let Some(text) = queued {
            self.queued_sends.insert(conversation_id.to_owned(), text);
        }

        let prior_providers: Vec<String> = self
            .sessions_db
            .participations(conversation_id)
            .map(|participations| {
                participations
                    .into_iter()
                    .map(|participation| participation.provider_id)
                    .collect()
            })
            .unwrap_or_default();
        let compaction = Compaction {
            title: record.title,
            project_root: record.project_root,
            from_provider: from.id().to_owned(),
            to_provider: to.id().to_owned(),
            prior_providers,
            up_to_seq: max_seq,
            budget_chars: budget as usize,
        };
        let db = self.sessions_db.clone();
        let id = conversation_id.to_owned();
        let connected = self.connected(to, cx);

        self.reload_lists();
        self.changed(cx);

        cx.spawn(async move |this, cx| {
            let prepared = async {
                let summary = {
                    let db = db.clone();
                    let id = id.clone();
                    smol::unblock(move || compaction.run(&db, &id)).await?
                };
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
        let to = plan.to;
        let finalized = self.sessions_db.finalize_handoff(HandoffFinalize {
            handoff_id: plan.handoff_id,
            conversation_id: conversation_id.to_owned(),
            to_provider: to.id().to_owned(),
            summary,
            native_session_id: native.clone(),
            model: setup.model.as_ref().map(model_spec_from_ref),
            agent: setup.mode.clone(),
            effort: setup.effort.clone(),
            now: when::unix_now(),
        });
        match finalized {
            Err(error) => {
                self.fail_preparing_handoff(
                    conversation_id,
                    plan.handoff_id,
                    error.to_string(),
                    cx,
                );
                return;
            }
            // Cancelled or the conversation was removed. The destination
            // provider session, if one was created, is left untouched on the
            // provider.
            Ok(false) => {
                self.reload_lists();
                self.changed(cx);
                return;
            }
            Ok(true) => {}
        }
        self.staged_before.remove(conversation_id);
        self.kinds.insert(conversation_id.to_owned(), to);
        self.native_index
            .insert(native_key(Some(to), &native), conversation_id.to_owned());
        let handoff = self
            .sessions_db
            .latest_handoff(conversation_id)
            .ok()
            .flatten()
            .filter(visible_handoff);
        if let Some(live) = self.live.get_mut(conversation_id) {
            live.harness = to;
            live.native_session_id = Some(native);
            live.status = SessionLiveStatus::Idle;
            live.held.clear();
            live.model = setup.model;
            live.agent = setup.mode;
            live.effort = setup.effort;
            live.handoff = handoff;
            push_notice(
                live,
                format!(
                    "Conversation prepared for {}. The summary will be sent with your next message.",
                    to.label()
                ),
                NoticeLevel::Info,
            );
        }
        self.reload_lists();
        self.changed(cx);
        // The message that triggered this switch goes out as soon as the
        // destination provider is ready; the handoff summary travels with it
        // through the normal send path.
        if let Some(text) = self.queued_sends.remove(conversation_id)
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
        let staged = self.staged_before.remove(conversation_id);
        if let Some(text) = self.queued_sends.remove(conversation_id) {
            if let Some(staged) = staged {
                self.pending_switches
                    .entry(conversation_id.to_owned())
                    .or_insert(staged);
            }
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
        let now = when::unix_now();
        host::log::warn("chat", format_args!("provider switch failed: {error}"));
        self.sessions_db
            .fail_handoff(handoff_id, &error, now)
            .log_err("chat", "record the failed switch");
        if let Ok(Some(handoff)) = self.sessions_db.handoff(handoff_id)
            && let Some(live) = self.live.get_mut(conversation_id)
            && live.handoff.as_ref().map(|current| current.id) == Some(handoff_id)
        {
            live.handoff = Some(handoff).filter(visible_handoff);
        }
        self.reload_lists();
        self.changed(cx);
        self.undo_switch(conversation_id, cx);
    }

    /// Cancels a handoff that is still preparing. The previous provider stays
    /// active and the canonical history is untouched.
    pub fn cancel_handoff(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let Some(handoff) = self
            .live
            .get(conversation_id)
            .and_then(|live| live.handoff.clone())
        else {
            return;
        };
        if handoff.state != HandoffState::Preparing {
            return;
        }
        let now = when::unix_now();
        self.sessions_db
            .cancel_handoff(handoff.id, now)
            .log_err("chat", "cancel the switch");
        if let Some(live) = self.live.get_mut(conversation_id) {
            live.handoff = self
                .sessions_db
                .handoff(handoff.id)
                .ok()
                .flatten()
                .filter(visible_handoff);
        }
        self.reload_lists();
        self.changed(cx);
        self.undo_switch(conversation_id, cx);
    }

    /// Retries a failed handoff to its destination as a new handoff version.
    pub fn retry_handoff(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let Some(handoff) = self
            .live
            .get(conversation_id)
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
        if let Some(live) = self.live.get_mut(conversation_id) {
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
struct Compaction {
    title: String,
    project_root: String,
    from_provider: String,
    to_provider: String,
    prior_providers: Vec<String>,
    up_to_seq: i64,
    budget_chars: usize,
}

impl Compaction {
    /// Reads and compacts the history snapshot. Blocking. Only visible
    /// conversation data is read; reasoning is never part of the canonical
    /// history.
    fn run(self, db: &SessionStore, conversation_id: &str) -> Result<String, String> {
        let messages = db
            .messages(conversation_id, Some(self.up_to_seq))
            .map_err(|error| error.to_string())?;
        Ok(compact_conversation(&CompactionInput {
            title: self.title,
            project_root: self.project_root,
            from_provider: self.from_provider,
            to_provider: self.to_provider,
            prior_providers: self.prior_providers,
            messages,
            budget_chars: self.budget_chars,
        }))
    }
}
