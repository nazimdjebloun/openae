//! Starting, opening and adopting conversations.

use super::helpers::{
    finish_current_execution, hold_request, mark_execution_running, model_spec_from_ref, native_key,
};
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
        let saved = self.sessions_db.create_conversation(NewConversation {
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
        });
        if let Err(error) = saved {
            self.providers[kind].error =
                Some(format!("couldn't save conversation: {error}").into());
            cx.notify();
            cx.emit(ChatEvent::Changed);
            return;
        }
        let mut live = LiveSession::blank(id.clone(), kind);
        live.model = model.or_else(|| self.preferred_model(kind));
        self.chats.load(live);
        if effort.is_some() {
            self.store_effort(&id, effort.as_deref());
        }
        self.reload_lists();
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

    /// Opens an existing conversation: seeds its live state from the
    /// canonical history (if needed), asks the workspace for its tab and
    /// reattaches the provider session.
    pub fn open_conversation(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let Some(title) = self.load_conversation(conversation_id) else {
            return;
        };
        // Opening a finished conversation acknowledges its done check:
        // the mark clears here and on the tab until the next completion.
        self.acknowledge_completion(conversation_id, cx);
        cx.notify();
        cx.emit(ChatEvent::Opened {
            conversation_id: conversation_id.to_owned(),
            title,
        });
        self.wake(conversation_id, cx);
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
        self.open_conversation(conversation_id, cx);
        if self.chats.is_loaded(conversation_id) {
            cx.emit(ChatEvent::ShowActivity {
                conversation_id: conversation_id.to_owned(),
            });
        } else {
            self.asked_activity = None;
        }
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
        self.conversations
            .iter()
            .any(|row| row.record.id == conversation_id && row.record.deleted_at.is_none())
    }

    /// Loads a conversation for a tab coming back with the saved layout and
    /// returns its title. Its provider is left alone until the tab shows
    /// (see [`Self::wake_dormant`]), so a layout full of chats doesn't start
    /// them all.
    pub fn restore_conversation_tab(&mut self, conversation_id: &str) -> Option<String> {
        let title = self.load_conversation(conversation_id)?;
        self.chats.entry(conversation_id).dormant = true;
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

    /// Reads a conversation's live state from the canonical history, unless
    /// it is already here, and returns its title.
    fn load_conversation(&mut self, conversation_id: &str) -> Option<String> {
        let record = self
            .sessions_db
            .conversation(conversation_id)
            .log_err("chat", "read the conversation")
            .flatten()?;
        if record.deleted_at.is_some() {
            return None;
        }
        if !self.chats.is_loaded(conversation_id) {
            let live = self.make_live_from_db(&record);
            self.chats.load(live);
        }
        let kind = self.harness_of_conversation(conversation_id);
        if let Some(native) = self
            .chats
            .live(conversation_id)
            .and_then(|live| live.native_session_id.as_deref())
        {
            self.native_index
                .insert(native_key(Some(kind), native), conversation_id.to_owned());
        }
        Some(record.title)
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
        if let Ok(Some(existing)) = self
            .sessions_db
            .conversation_for_native_session(kind.id(), &discovered.native_session_id)
        {
            let now = when::unix_now();
            if let Ok(Some(record)) = self.sessions_db.conversation(&existing)
                && record.deleted_at.is_some()
            {
                self.sessions_db
                    .restore_conversation(&existing, now)
                    .log_err("chat", "restore the conversation");
                self.reload_lists();
            }
            self.open_conversation(&existing, cx);
            return;
        }
        let now = when::unix_now();
        let id = new_conversation_id();
        let title = if discovered.title.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            discovered.title.clone()
        };
        let created = self.sessions_db.create_conversation(NewConversation {
            id: id.clone(),
            project_root: self.project_root_string(),
            title: title.clone(),
            active_provider: kind.id().to_owned(),
            active_native_session_id: Some(discovered.native_session_id.clone()),
            agent: discovered.agent.clone(),
            model: discovered.model.clone(),
            external_origin: Some(kind.id().to_owned()),
            created_at: now,
        });
        match created {
            Ok(record) => {
                let mut live = self.make_live_from_db(&record);
                self.native_index.insert(
                    native_key(Some(kind), &discovered.native_session_id),
                    id.clone(),
                );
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
                live.title = title.clone();
                self.chats.load(live);
                self.reload_lists();
                cx.notify();
                cx.emit(ChatEvent::Changed);
                cx.emit(ChatEvent::Opened {
                    conversation_id: id.clone(),
                    title,
                });
                if !self.providers[kind].connected() {
                    self.ensure_provider_connected(kind, cx);
                } else {
                    self.attach_replay_if_possible(&id, cx);
                }
            }
            Err(error) => {
                self.providers[kind].error =
                    Some(format!("couldn't adopt provider session: {error}").into());
                cx.notify();
                cx.emit(ChatEvent::Changed);
            }
        }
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
                if let Some(transcript) = transcript {
                    this.apply_provider_transcript(&id, kind, &native, transcript, cx);
                }
                this.reload_lists();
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
        let db = self.sessions_db.clone();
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
                let native = live.native_session_id.clone();
                mark_execution_running(
                    &db,
                    conversation_id,
                    live.harness,
                    native.as_deref(),
                    &mut live.execution,
                    now,
                );
                live.status = status;
            }
            SessionLiveStatus::Idle => {
                live.status = status;
                let ended = live.execution.as_ref().is_some_and(|execution| {
                    execution.state.is_active() && Some(execution.id) == open_turn
                });
                if ended {
                    let native = live.native_session_id.clone();
                    finish_current_execution(
                        &db,
                        conversation_id,
                        live.harness,
                        native.as_deref(),
                        &mut live.execution,
                        ExecutionState::Interrupted,
                        Some("The agent was no longer working on this when openAE reconnected."),
                        now,
                    );
                }
            }
        }
    }
}
