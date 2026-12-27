//! Moving a conversation to another provider.
//!
//! The destination gets what it has not seen of the conversation, word for
//! word when it fits. When it doesn't, the provider being left is asked for
//! a summary first, on the side of its own session. That one step can be
//! switched off in settings, skipped, and fail: then the newest messages go
//! alone.

use agent::GiveUp;
use sessions::SessionError;

use super::helpers::{
    model_ref_from_spec, model_spec_from_ref, native_key, push_notice, visible_handoff,
};
use super::*;

/// How long a provider has to write its summary.
const WRITING: Duration = Duration::from_secs(120);

impl ChatStore {
    /// Takes the settings' choice of whether the provider being left sums up
    /// a long conversation for the next one.
    pub fn set_summaries(&mut self, on: bool) {
        self.summaries = on;
    }

    /// The provider that writes a summary of the conversation right now, for
    /// the one it moves to.
    pub fn summary_writer(&self, conversation_id: &str) -> Option<HarnessKind> {
        let writer = self.chats.get(conversation_id)?.writer.as_ref()?;
        (!writer.give_up.stopped()).then_some(writer.kind)
    }

    /// Goes on with a switch without the summary being written for it.
    pub fn skip_summary(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if let Some(writer) = self
            .chats
            .get(conversation_id)
            .and_then(|chat| chat.writer.as_ref())
        {
            writer.give_up.stop();
        }
        self.changed(cx);
    }

    /// Switches a conversation to another provider in place. Compaction takes
    /// a snapshot of the canonical history now; the destination provider is
    /// prepared for the same openAE conversation, but no turn is started. The
    /// prepared summary is delivered with the user's next message.
    #[cfg(test)]
    pub fn handoff(&mut self, conversation_id: &str, to: HarnessKind, cx: &mut Context<Self>) {
        let _ = self.start_handoff(conversation_id, to, None, None, cx);
    }

    /// Starts preparing a provider handoff, optionally carrying the message
    /// whose send triggered it. With a `destination` the conversation goes on
    /// in another folder, which may be with the provider it has. Returns
    /// `false` when the switch was refused.
    pub(super) fn start_handoff(
        &mut self,
        conversation_id: &str,
        to: HarnessKind,
        queued: Option<String>,
        destination: Option<Destination>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.provider_available(to) {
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
        let folder = destination
            .as_ref()
            .map_or_else(|| live.folder.clone(), |to| to.folder.clone());
        let as_it_was = (from == to).then(|| live.setup());
        // Nothing to hand off for a draft: it is retargeted by its first
        // send, never by compaction.
        if record.deleted_at.is_some()
            || (from == to && destination.is_none())
            || self.is_draft_conversation(conversation_id)
            || self.handoff_preparing(conversation_id)
        {
            return false;
        }
        let busy = self.too_busy_to_switch(conversation_id);
        let mut switch = NewHandoff {
            id: Some(self.db.new_id()),
            conversation_id: conversation_id.to_owned(),
            from_provider: from.id().to_owned(),
            to_provider: to.id().to_owned(),
            state: HandoffState::Preparing,
            // Settled when it is stored.
            context_from_seq: 0,
            context_to_seq: 0,
            destination_limit: handoff_budget(None) as i64,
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
        let permission = {
            if let Some(staged) = &staged {
                self.chats.entry(conversation_id).staged = Some(staged.clone());
            }
            let permission = self.permission_after_switch(conversation_id, to);
            self.chats.unstage(conversation_id);
            permission
        };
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
        let earlier = self
            .participation_of(conversation_id, to)
            .filter(|_| destination.is_none())
            .cloned();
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
        let budget = handoff_budget(self.window_on(to, model.as_ref()));
        switch.destination_limit = budget as i64;
        let plan = SwitchPlan {
            to,
            handoff_id,
            access: self.picked_access(conversation_id),
            // A session belongs to the folder it was started in.
            earlier_session: earlier
                .filter(|participation| !participation.left_behind)
                .map(|participation| participation.native_session_id),
            setup: as_it_was.unwrap_or(SessionSetup {
                mode,
                permission,
                model,
                effort,
            }),
            folder,
            destination,
        };
        let chat = self.chats.entry(conversation_id);
        chat.staged_before = Some(staged.unwrap_or_else(|| PendingSwitch {
            provider: Some(to),
            ..PendingSwitch::default()
        }));
        if let Some(text) = queued {
            chat.queued = Some(text.clone());
            self.hold_message(conversation_id, &text, cx);
        }

        let title = record.title;
        let moved = plan
            .destination
            .as_ref()
            .map(|to| to.about.clone())
            .filter(|about| !about.is_empty());
        let project_root = plan.folder.to_string_lossy().into_owned();
        let returning = plan.earlier_session.is_some();
        let stored = self
            .db
            .ask(move |db| Snapshot::store(db, switch, returning));
        let id = conversation_id.to_owned();
        let connected = self.connected(to, cx);

        self.reload_row(conversation_id, cx);
        self.changed(cx);

        cx.spawn(async move |this, cx| {
            let prepared = async {
                let snapshot = stored
                    .recv()
                    .await
                    .map_err(|_| "openAE is closing".to_owned())?
                    .map_err(|error| error.to_string())?;
                let input = CompactionInput {
                    title,
                    project_root,
                    from_provider: from.id().to_owned(),
                    to_provider: to.id().to_owned(),
                    prior_providers: snapshot.prior_providers,
                    messages: snapshot.messages,
                    returning: snapshot.returning,
                    written: None,
                    moved,
                    budget_chars: budget,
                };
                let (mut input, fits) = smol::unblock(move || {
                    let fits = fits_whole(&input);
                    (input, fits)
                })
                .await;
                let mut unwritten = None;
                if !fits && snapshot.from_knows_all {
                    match Self::written_summary(&this, &id, &plan, cx).await {
                        Ok(written) => input.written = written,
                        Err(why) => unwritten = Some(why),
                    }
                }
                let summary = smol::unblock(move || compact_conversation(&input)).await;
                let harness = connected
                    .recv()
                    .await
                    .map_err(|_| "openAE is closing".to_owned())??;
                // Cancelled meanwhile: nothing is opened for it.
                let wanted = this.update(cx, |this, _| this.prepares(&id, plan.handoff_id));
                if !wanted.unwrap_or(false) {
                    return Ok(None);
                }
                let (native, setup) = {
                    let plan = plan.clone();
                    smol::unblock(move || plan.open(harness.as_ref()))
                        .await
                        .map_err(|error| error.to_string())?
                };
                Ok::<_, String>(Some(Prepared {
                    summary,
                    native,
                    setup,
                    unwritten: unwritten.map(|why| {
                        format!(
                            "{} couldn't write a summary ({why}), so {} got the newest messages \
                             instead.",
                            from.label(),
                            to.label()
                        )
                    }),
                }))
            }
            .await;
            this.update(cx, |this, cx| match prepared {
                Ok(Some(prepared)) => this.finish_handoff(&id, &plan, prepared, cx),
                Ok(None) => {}
                Err(error) => this.fail_preparing_handoff(&id, plan.handoff_id, error, cx),
            })
            .ok();
        })
        .detach();
        true
    }

    /// Whether the agent is on something that a switch would cut off.
    pub(super) fn too_busy_to_switch(&self, conversation_id: &str) -> bool {
        self.turn_active(conversation_id)
            || self.chats.live(conversation_id).is_some_and(|live| {
                !live.held.is_empty() || !matches!(live.status, SessionLiveStatus::Idle)
            })
    }

    /// Whether the switch `handoff_id` is still being prepared.
    fn prepares(&self, conversation_id: &str, handoff_id: i64) -> bool {
        self.chats
            .live(conversation_id)
            .and_then(|live| live.handoff.as_ref())
            .is_some_and(|handoff| {
                handoff.id == handoff_id && handoff.state == HandoffState::Preparing
            })
    }

    /// How many tokens a chat's model on `kind` holds, when that is known.
    fn window_on(&self, kind: HarnessKind, model: Option<&ModelRef>) -> Option<u64> {
        let catalog = self.providers[kind].catalog.as_ref()?;
        catalog.window_of(model.or(catalog.default_model.as_ref())?)
    }

    /// Has the provider being left write a summary for the next one. `None`
    /// when it isn't wanted or was skipped, and why when it didn't work out.
    async fn written_summary(
        this: &WeakEntity<Self>,
        conversation_id: &str,
        plan: &SwitchPlan,
        cx: &mut AsyncApp,
    ) -> Result<Option<String>, String> {
        let begun = this.update(cx, |this, cx| this.begin_summary(conversation_id, plan, cx));
        let Some(asked) = begun.ok().flatten() else {
            return Ok(None);
        };
        let give_up = asked.give_up.clone();
        let to = plan.to;
        let answer = async {
            let harness = asked
                .harness
                .recv()
                .await
                .map_err(|_| "openAE is closing".to_owned())??;
            smol::unblock(move || {
                harness
                    .ask_aside(
                        &asked.session,
                        &asked.folder,
                        &asked.setup,
                        &summary_request(to.label()),
                        &asked.give_up,
                    )
                    .map_err(|error| error.to_string())
            })
            .await
        }
        .await;
        // Before the writer is gone, which stops it.
        let skipped = give_up.stopped();
        this.update(cx, |this, cx| {
            if let Some(chat) = this.chats.get_mut(conversation_id) {
                let own = |writer: &mut Writer| writer.handoff_id == plan.handoff_id;
                chat.writer.take_if(own);
            }
            this.changed(cx);
        })
        .ok();
        match answer {
            Ok(written) => Ok(Some(written)),
            Err(_) if skipped => Ok(None),
            Err(why) => {
                host::log::warn("chat", format_args!("no summary for the switch: {why}"));
                Err(why)
            }
        }
    }

    /// What it takes to ask for the summary, unless settings say not to.
    fn begin_summary(
        &mut self,
        conversation_id: &str,
        plan: &SwitchPlan,
        cx: &mut Context<Self>,
    ) -> Option<AskedSummary> {
        // An agent can't be asked anything in a folder that is gone.
        if !self.summaries
            || plan.destination.is_some()
            || !self.prepares(conversation_id, plan.handoff_id)
        {
            return None;
        }
        let live = self.chats.live(conversation_id)?;
        let kind = live.harness;
        let session = SessionRef {
            provider_session_id: live.native_session_id.clone()?,
        };
        let (folder, setup) = (live.folder.clone(), live.setup());
        let give_up = GiveUp::after(WRITING);
        self.chats.entry(conversation_id).writer = Some(Writer {
            handoff_id: plan.handoff_id,
            kind,
            give_up: give_up.clone(),
        });
        let harness = self.connected(kind, cx);
        self.changed(cx);
        Some(AskedSummary {
            harness,
            session,
            folder,
            setup,
            give_up,
        })
    }

    /// Remembers a switch asked for during a turn as a failed one, without
    /// touching the active provider.
    fn refuse_switch(&mut self, mut switch: NewHandoff, cx: &mut Context<Self>) {
        switch.state = HandoffState::Failed;
        switch.error =
            Some("Wait for the current turn to finish before switching providers.".to_owned());
        switch.completed_at = Some(switch.created_at);
        let id = switch.conversation_id.clone();
        if let Some(live) = self.chats.live_mut(&id) {
            live.handoff = Some(HandoffRecord::from(&switch));
        }
        self.db.write("record the refused switch", move |db| {
            switch.context_to_seq = db.max_seq(&switch.conversation_id)?;
            db.create_handoff(switch)
        });
        self.reload_row(&id, cx);
        self.changed(cx);
    }

    /// Atomically marks the handoff completed, switches the conversation's
    /// active provider (same openAE conversation id) and records the destination
    /// participation, then sends the message that asked for the switch.
    fn finish_handoff(
        &mut self,
        conversation_id: &str,
        plan: &SwitchPlan,
        prepared: Prepared,
        cx: &mut Context<Self>,
    ) {
        let Prepared {
            summary,
            native,
            setup,
            unwritten,
        } = prepared;
        let (to, handoff_id) = (plan.to, plan.handoff_id);
        let finalize = HandoffFinalize {
            handoff_id,
            conversation_id: conversation_id.to_owned(),
            to_provider: to.id().to_owned(),
            summary,
            native_session_id: native.clone(),
            model: setup.model.as_ref().map(model_spec_from_ref),
            agent: setup.mode.clone(),
            permission: setup.permission.clone(),
            effort: setup.effort.clone(),
            checkout_id: plan.destination.as_ref().map(|to| to.checkout),
            now: when::unix_now(),
        };
        let id = conversation_id.to_owned();
        let destination = plan.destination.clone();
        self.with_database(
            move |db| {
                Ok::<_, SessionError>(if db.finalize_handoff(finalize)? {
                    db.handoff(handoff_id)?
                } else {
                    None
                })
            },
            move |this, finalized, cx| match finalized {
                Ok(Some(handoff)) => {
                    if let Some(to) = &destination {
                        this.chats.entry(&id).going_to = None;
                        this.now_works_in(&id, to.checkout, &to.folder);
                    }
                    this.switched(&id, to, handoff, native, setup, cx);
                    if destination.is_some() {
                        this.moved(&id, cx);
                    }
                    // After the message went out, which clears the notes
                    // about the turn before.
                    if let Some(unwritten) = unwritten {
                        this.warn(&id, unwritten, cx);
                    }
                }
                // Cancelled or the conversation was removed. The destination
                // provider session, if one was created, is left untouched on
                // the provider.
                Ok(None) => {
                    this.reload_row(&id, cx);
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
            // It only moved to another folder.
            let stays = live.harness == to;
            live.harness = to;
            live.native_session_id = Some(native);
            live.status = SessionLiveStatus::Idle;
            live.held.clear();
            live.model = setup.model;
            live.agent = setup.mode;
            live.permission = setup.permission;
            live.effort = setup.effort;
            live.keep_handover(&handoff);
            live.handoff = Some(handoff);
            let missed = if stays {
                "what was said so far"
            } else {
                "what it missed"
            };
            push_notice(
                live,
                format!(
                    "{} is ready. It gets {missed} with your next message.",
                    to.label()
                ),
                NoticeLevel::Info,
            );
        }
        self.reload_row(conversation_id, cx);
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
                this.reload_row(&id, cx);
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
        self.skip_summary(conversation_id, cx);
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
                this.reload_row(&id, cx);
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
        let destination = self
            .chats
            .get(conversation_id)
            .and_then(|chat| chat.going_to.clone());
        // It was moving to another folder when openAE closed, and where to is
        // not known anymore. Without this banner the user is asked again.
        if destination.is_none() && handoff.from_provider == handoff.to_provider {
            return self.dismiss_handoff(conversation_id, cx);
        }
        let _ = self.start_handoff(conversation_id, to, None, destination, cx);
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
        if let Some(chat) = self.chats.get_mut(conversation_id) {
            chat.going_to = None;
        }
        self.changed(cx);
    }
}

/// Closes the switch that is being prepared for a chat nobody goes on with:
/// its window closed. The provider stays the one it was.
pub(super) fn abandon(db: &Database, live: &mut LiveSession, now: i64) {
    let preparing = |handoff: &mut HandoffRecord| handoff.state == HandoffState::Preparing;
    if let Some(handoff) = live.handoff.take_if(preparing) {
        db.write("close the unfinished switch", move |db| {
            db.fail_handoff(handoff.id, sessions::CLOSED_DURING_SWITCH, now)
        });
    }
}

/// A summary that is being written, by whom, and how to stop it.
pub(super) struct Writer {
    handoff_id: i64,
    kind: HarnessKind,
    give_up: GiveUp,
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.give_up.stop();
    }
}

/// Everything a summary is asked for with.
struct AskedSummary {
    harness: smol::channel::Receiver<Result<Arc<dyn Harness>, String>>,
    session: SessionRef,
    folder: PathBuf,
    setup: SessionSetup,
    give_up: GiveUp,
}

/// A destination that is ready to take over.
struct Prepared {
    summary: String,
    native: String,
    setup: SessionSetup,
    /// What to tell the user when the summary couldn't be written.
    unwritten: Option<String>,
}

/// The folder a conversation goes on in, as the one it had is gone.
#[derive(Clone, Debug)]
pub(super) struct Destination {
    pub(super) checkout: i64,
    pub(super) folder: PathBuf,
    /// What the agent is told of the move.
    pub(super) about: String,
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
    /// The folder the conversation works in from then on.
    folder: PathBuf,
    /// Where that is, when it moves to another one.
    destination: Option<Destination>,
}

impl SwitchPlan {
    /// Opens the destination session: the earlier one when there is one, a
    /// new one otherwise. Blocking. Returns the session and what it runs
    /// with.
    fn open(self, harness: &dyn Harness) -> Result<(String, SessionSetup), HarnessError> {
        let mut setup = self.setup;
        let catalog = harness.catalog(Some(&self.folder)).ok();
        if setup.mode.is_none()
            && self.access.is_some()
            && let Some(catalog) = &catalog
        {
            setup.mode = catalog
                .mode_for_access(self.access)
                .map(|mode| mode.id.clone());
        }
        if setup.permission.is_none()
            && self.access.is_some()
            && let Some(catalog) = &catalog
            && !catalog.permissions.is_empty()
        {
            setup.permission = catalog
                .permission_for_access(self.access)
                .map(|permission| permission.id.clone());
        }
        let Some(native) = self.earlier_session else {
            let session = harness.create_session(&self.folder, &setup)?;
            return Ok((session.provider_session_id, setup));
        };
        let session = SessionRef {
            provider_session_id: native,
        };
        harness.attach(&session, &self.folder, &setup)?;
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
        if let Some(permission) = &setup.permission {
            harness.set_permission(
                &session,
                &AgentKindRef {
                    id: permission.clone(),
                    name: permission.clone(),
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

/// The canonical history to hand over to the destination.
struct Snapshot {
    /// Every provider the conversation has run on, in first-use order.
    prior_providers: Vec<String>,
    /// What the destination has not seen.
    messages: Vec<CanonicalMessage>,
    /// It has seen what came before those.
    returning: bool,
    /// The provider being left knows everything that was said to an agent,
    /// so it can sum it up.
    from_knows_all: bool,
}

impl Snapshot {
    /// Stores a switch and reads the history it covers: up to now, and for a
    /// destination that is `returning` to its session, from where it left.
    /// Only visible conversation data is read; reasoning is never part of
    /// the canonical history.
    fn store(
        db: &SessionStore,
        mut switch: NewHandoff,
        returning: bool,
    ) -> Result<Self, SessionError> {
        let id = switch.conversation_id.clone();
        switch.context_to_seq = db.max_seq(&id)?;
        let mut messages = db.messages(&id, Some(switch.context_to_seq))?;
        let left = unseen_by(&messages, &switch.from_provider);
        let from_knows_all = left > 0
            && messages[left..]
                .iter()
                .all(|message| message.kind == sessions::MessageKind::User);
        // One that never answered may never have got anything.
        let seen = if returning {
            unseen_by(&messages, &switch.to_provider)
        } else {
            0
        };
        messages.drain(..seen);
        // 0 stands for all of it, whatever comes first.
        if seen > 0 {
            switch.context_from_seq = messages
                .first()
                .map_or(switch.context_to_seq + 1, |message| message.seq);
        }
        db.create_handoff(switch)?;
        Ok(Self {
            prior_providers: db
                .participations(&id)?
                .into_iter()
                .map(|participation| participation.provider_id)
                .collect(),
            messages,
            returning: seen > 0,
            from_knows_all,
        })
    }
}
