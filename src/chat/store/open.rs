//! Starting, opening and adopting conversations.

use sessions::SessionError;

use super::helpers::{hold_request, model_spec_from_ref, native_key, turn_ended, turn_runs};
use super::staging::read_live;
use super::*;

impl ChatStore {
    /// Starts a new conversation on the default provider and model from
    /// settings, or else on the active provider. The conversation
    /// and its tab open at once as a local draft: no provider session is
    /// created until the first message is sent (see `send_first_message`),
    /// so choosing a provider or model beforehand never materializes an
    /// empty session on a provider the user may not even keep.
    pub fn new_chat(&mut self, cx: &mut Context<Self>) {
        let default = self.default_chat();
        let kind = default
            .as_ref()
            .map_or(self.harness_kind, |(kind, _)| *kind);
        if !self.provider_enabled(kind) {
            return;
        }
        let (model, effort) = match default {
            Some((_, default)) => (
                Some(ModelRef {
                    provider_id: default.model.provider_id,
                    model_id: default.model.model_id,
                    name: String::new(),
                }),
                default.effort,
            ),
            None => (None, None),
        };
        let now = when::unix_now();
        let id = new_conversation_id();
        let project_root = self.project_root_string();
        let conversation = NewConversation {
            id: id.clone(),
            project_root,
            title: "New chat".to_owned(),
            active_provider: kind.id().to_owned(),
            active_native_session_id: None,
            agent: None,
            // Saved with the draft, so the default still holds after a
            // restart.
            model: model.as_ref().map(model_spec_from_ref),
            external_origin: None,
            created_at: now,
        };
        self.with_database(
            move |db| db.create_conversation(conversation),
            move |this, saved, cx| {
                if let Err(error) = saved {
                    this.providers[kind].error =
                        Some(format!("couldn't save conversation: {error}").into());
                    this.changed(cx);
                }
            },
            cx,
        );
        let mut live = LiveSession::blank(id.clone(), kind);
        live.model = model.or_else(|| self.preferred_model(kind));
        self.chats.load(live);
        if effort.is_some() {
            self.store_effort(&id, effort.as_deref());
        }
        self.reload_lists(cx);
        cx.notify();
        cx.emit(ChatEvent::Changed);
        cx.emit(ChatEvent::Opened {
            conversation_id: id.clone(),
            title: "New chat".to_owned(),
        });
        // Warm the connection and catalog only. Connecting a provider must
        // never create the draft's session; that happens on first send.
        if !self.providers[kind].connected() {
            self.ensure_provider_connected(kind, cx);
        }
    }

    /// Opens an existing conversation: reads its live state from the
    /// canonical history (if needed), asks the workspace for its tab and
    /// reattaches the provider session.
    pub fn open_conversation(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.open_then(conversation_id, |_, _, _| {}, cx);
    }

    /// [`Self::open_conversation`], then `then`, told whether it opened.
    fn open_then(
        &mut self,
        conversation_id: &str,
        then: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let id = conversation_id.to_owned();
        self.when_loaded(
            conversation_id,
            move |this, loaded, cx| {
                let title = this
                    .chats
                    .live(&id)
                    .filter(|_| loaded)
                    .map(|live| live.title.clone());
                if let Some(title) = title.clone() {
                    // Opening a finished conversation acknowledges its done
                    // check: the mark clears here and on the tab until the
                    // next completion.
                    this.acknowledge_completion(&id, cx);
                    cx.notify();
                    cx.emit(ChatEvent::Opened {
                        conversation_id: id.clone(),
                        title,
                    });
                    this.wake(&id, cx);
                }
                then(this, title.is_some(), cx);
            },
            cx,
        );
    }

    /// Opens a conversation with its activity panel at one activity.
    pub fn show_activity(
        &mut self,
        conversation_id: &str,
        activity_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        // A tab that opens for this takes it as it starts; one that is
        // already there hears the event.
        self.asked_activity = Some((conversation_id.to_owned(), activity_id.map(str::to_owned)));
        let id = conversation_id.to_owned();
        self.open_then(
            conversation_id,
            move |this, opened, cx| {
                if opened {
                    cx.emit(ChatEvent::ShowActivity {
                        conversation_id: id,
                    });
                } else {
                    this.asked_activity = None;
                }
            },
            cx,
        );
    }

    /// The activity this conversation's tab was asked to show, once. Inside
    /// it, none stands for all of them.
    pub fn take_asked_activity(&mut self, conversation_id: &str) -> Option<Option<String>> {
        self.asked_activity
            .take_if(|(id, _)| id == conversation_id)
            .map(|(_, activity)| activity)
    }

    /// Whether a saved tab for `conversation_id` can come back: this
    /// project still has the conversation, outside the trash.
    pub fn has_conversation(&self, conversation_id: &str) -> bool {
        self.row(conversation_id)
            .is_some_and(|row| row.record.deleted_at.is_none())
    }

    /// Reads a conversation for a tab coming back with the saved layout and
    /// returns its title. Its provider is left alone until the tab shows
    /// (see [`Self::wake_dormant`]), so a layout full of chats doesn't start
    /// them all.
    pub fn restore_conversation_tab(
        &mut self,
        conversation_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let row = self.row(conversation_id)?;
        if row.record.deleted_at.is_some() {
            return None;
        }
        let title = row.record.title.clone();
        self.chats.entry(conversation_id).dormant = true;
        let id = conversation_id.to_owned();
        self.when_loaded(
            conversation_id,
            move |this, _, cx| {
                this.changed(cx);
                this.transcript_changed(&id, cx);
            },
            cx,
        );
        Some(title)
    }

    /// The conversation's tab shows for the first time since it came back.
    pub fn wake_dormant(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if self
            .chats
            .get(conversation_id)
            .is_some_and(|chat| chat.dormant)
        {
            self.wake(conversation_id, cx);
        }
    }

    /// Reads a conversation from the canonical history, unless it is loaded
    /// already, then goes on with `then`. That is told whether it is there:
    /// one that is gone or in the trash is not.
    pub(super) fn when_loaded(
        &mut self,
        conversation_id: &str,
        then: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.chats.is_loaded(conversation_id) {
            let trashed = self
                .row(conversation_id)
                .is_some_and(|row| row.record.deleted_at.is_some());
            return then(self, !trashed, cx);
        }
        let id = conversation_id.to_owned();
        self.with_database(
            move |db| {
                let record = db
                    .conversation(&id)
                    .log_err("chat", "read the conversation")
                    .flatten()?;
                (record.deleted_at.is_none()).then(|| read_live(db, &record))
            },
            |this, live, cx| {
                let there = live.is_some();
                // Someone else may have asked as well, and been first: what
                // happened in it since is not in what was read here.
                if let Some(live) = live
                    && !this.chats.is_loaded(&live.conversation_id)
                {
                    let id = live.conversation_id.clone();
                    this.load(live);
                    this.apply_missed(&id, cx);
                }
                then(this, there, cx);
            },
            cx,
        );
    }

    /// Keeps a conversation that was just read or made.
    fn load(&mut self, live: LiveSession) {
        if let Some(native) = &live.native_session_id {
            self.native_index.insert(
                native_key(Some(live.harness), native),
                live.conversation_id.clone(),
            );
        }
        self.chats.load(live);
    }

    /// Connects the conversation's provider and picks up its session.
    fn wake(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.chats.entry(conversation_id).dormant = false;
        let kind = self.harness_of_conversation(conversation_id);
        if !self.providers[kind].connected() {
            self.ensure_provider_connected(kind, cx);
        } else {
            self.attach_replay_if_possible(conversation_id, cx);
        }
    }

    /// Adopts an unlinked provider session into an openAE conversation. A
    /// session already linked to a conversation (even a trashed one) opens
    /// that conversation instead of creating a duplicate.
    pub fn adopt_external_session(
        &mut self,
        discovered: DiscoveredSessionRecord,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = HarnessKind::from_id(&discovered.provider_id) else {
            return;
        };
        let project_root = self.project_root_string();
        let session = discovered.clone();
        self.with_database(
            move |db| adopt(db, project_root, session),
            move |this, adopted, cx| match adopted {
                Ok(Adopted::Known(id)) => {
                    this.reload_lists(cx);
                    this.open_conversation(&id, cx);
                }
                Ok(Adopted::New(mut live)) => {
                    live.usage = Usage {
                        cost_usd: discovered.cost_usd,
                        tokens: TokenCounts {
                            input: discovered.tokens_input,
                            output: discovered.tokens_output,
                            cache_read: discovered.tokens_cache_read,
                            cache_write: discovered.tokens_cache_write,
                            reasoning: discovered.tokens_reasoning,
                        },
                    };
                    let id = live.conversation_id.clone();
                    this.load(*live);
                    this.reload_lists(cx);
                    this.changed(cx);
                    this.open_conversation(&id, cx);
                }
                Err(error) => {
                    this.providers[kind].error =
                        Some(format!("couldn't adopt provider session: {error}").into());
                    this.changed(cx);
                }
            },
            cx,
        );
    }

    /// Reattaches any live conversations of a newly connected provider.
    pub(super) fn attach_live_on(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .chats
            .lives()
            .filter(|live| live.harness == kind && live.native_session_id.is_some())
            .filter(|live| {
                !self
                    .chats
                    .get(&live.conversation_id)
                    .is_some_and(|chat| chat.dormant)
            })
            .map(|live| live.conversation_id.clone())
            .collect();
        for id in ids {
            self.attach_replay_if_possible(&id, cx);
        }
    }

    /// Attaches the active provider session and reads its live status. The
    /// provider's transcript is read too when it can add to our history: it
    /// can be over a hundred megabytes.
    pub(super) fn attach_replay_if_possible(
        &mut self,
        conversation_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.chats.live(conversation_id) else {
            return;
        };
        let kind = live.harness;
        let Some(native) = live.native_session_id.clone() else {
            return;
        };
        let Some(harness) = self.harness_for(kind) else {
            return;
        };
        if self
            .chats
            .get(conversation_id)
            .is_some_and(|chat| chat.attaching)
        {
            return;
        }
        // Only a turn known before asking can be found to have ended: one
        // started meanwhile is newer than the answer.
        let open_turn = live
            .execution
            .as_ref()
            .filter(|execution| execution.state.is_active())
            .map(|execution| execution.id);
        let wants_transcript = live.takes_transcript();
        let id = conversation_id.to_owned();
        let setup = live.setup();
        self.chats.entry(conversation_id).attaching = true;
        let session = SessionRef {
            provider_session_id: native.clone(),
        };
        self.provider_call(
            harness,
            move |harness| {
                let attached = harness.attach(&session, &setup);
                let status = harness.live_status(&session);
                let held = harness.held_requests(&session);
                let transcript = wants_transcript.then(|| harness.transcript_items(&session));
                Ok((attached, status, held, transcript))
            },
            move |this, read, cx| {
                if let Some(chat) = this.chats.get_mut(&id) {
                    chat.attaching = false;
                }
                let Ok((attached, status, held, transcript)) = read else {
                    return;
                };
                let current = this.chats.live(&id).is_some_and(|live| {
                    live.harness == kind && live.native_session_id.as_deref() == Some(&native)
                });
                if !current {
                    return;
                }
                if let Err(error) = attached {
                    this.report(&id, "Couldn't reconnect to the provider session", error, cx);
                } else if let Ok(status) = status {
                    this.apply_session_state(&id, status, held.unwrap_or_default(), open_turn);
                }
                match transcript {
                    Some(transcript) => {
                        this.apply_provider_transcript(&id, kind, &native, transcript, cx);
                    }
                    None => this.read_time_away(&id, cx),
                }
                this.reload_lists(cx);
                this.changed(cx);
                this.transcript_changed(&id, cx);
            },
            cx,
        );
    }

    /// Takes over what a provider says its session is doing right now.
    fn apply_session_state(
        &mut self,
        conversation_id: &str,
        status: SessionLiveStatus,
        held: Vec<HeldRequest>,
        open_turn: Option<i64>,
    ) {
        let db = self.db.clone();
        let now = when::unix_now();
        let Some(live) = self.chats.live_mut(conversation_id) else {
            return;
        };
        // The provider's list replaces ours: anything it no longer holds was
        // answered elsewhere.
        live.held.clear();
        for request in held {
            hold_request(&db, live, request, now);
        }
        match status {
            SessionLiveStatus::WaitingPermission(request) => {
                hold_request(&db, live, HeldRequest::Permission(request), now);
            }
            SessionLiveStatus::WaitingAnswer(question) => {
                hold_request(&db, live, HeldRequest::Question(question), now);
            }
            _ if !live.held.is_empty() => {}
            SessionLiveStatus::Running | SessionLiveStatus::Retrying { .. } => {
                turn_runs(&db, live, now);
                live.status = status;
            }
            SessionLiveStatus::Idle => {
                live.status = status;
                let ended = live.execution.as_ref().is_some_and(|execution| {
                    execution.state.is_active() && Some(execution.id) == open_turn
                });
                if ended {
                    turn_ended(
                        &db,
                        live,
                        ExecutionState::Interrupted,
                        Some("The agent was no longer working on this when openAE reconnected."),
                        now,
                    );
                }
            }
        }
    }
}

/// What came of adopting a provider session.
enum Adopted {
    /// This conversation has it already.
    Known(String),
    /// It has a conversation now.
    New(Box<LiveSession>),
}

/// Gives a provider session a conversation, unless it has one. A trashed one
/// comes back.
fn adopt(
    db: &SessionStore,
    project_root: String,
    session: DiscoveredSessionRecord,
) -> Result<Adopted, SessionError> {
    let now = when::unix_now();
    if let Some(id) =
        db.conversation_for_native_session(&session.provider_id, &session.native_session_id)?
    {
        db.restore_conversation(&id, now)?;
        return Ok(Adopted::Known(id));
    }
    let record = db.create_conversation(NewConversation {
        id: new_conversation_id(),
        project_root,
        title: match session.title.trim() {
            "" => "Untitled".to_owned(),
            _ => session.title,
        },
        active_provider: session.provider_id.clone(),
        active_native_session_id: Some(session.native_session_id),
        agent: session.agent,
        model: session.model,
        external_origin: Some(session.provider_id),
        created_at: now,
    })?;
    Ok(Adopted::New(Box::new(read_live(db, &record))))
}
