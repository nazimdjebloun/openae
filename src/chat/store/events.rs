//! Turning provider events into conversation state.

use super::helpers::{
    EventEffect, coalesce_updates, flush_live_entries, hold_request, is_meaningful_title,
    native_key, open_compaction, place_all_steered, place_steered, push_agent_error,
    push_live_entry, push_notice, store_usage, turn_ended, turn_resumes, turn_runs,
};
use super::*;
use host::steps::COMPACTION;

/// How long what a provider says is gathered before it shows.
const APPLY_EVERY: Duration = Duration::from_millis(33);

impl ChatStore {
    /// Starts the background pump that turns a harness's event stream into
    /// conversation state.
    ///
    /// A dedicated thread owns the blocking harness receiver and hands
    /// updates to the async world; the pump coalesces a burst into one apply
    /// pass and one notification per affected concern.
    pub(super) fn start_pump(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let Some(harness) = self.harness_for(kind) else {
            return;
        };
        let rx = harness.events();
        let (tx, async_rx) = smol::channel::unbounded::<SessionUpdate>();
        let spawned = std::thread::Builder::new()
            .name(format!("openae-agent-pump-{}", kind.id()))
            .spawn(move || {
                while let Ok(update) = rx.recv() {
                    if tx.send_blocking(update).is_err() {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(first) = async_rx.recv().await else {
                    break;
                };
                let mut batch = Vec::with_capacity(16);
                batch.push(first);
                while let Ok(next) = async_rx.try_recv() {
                    batch.push(next);
                    if batch.len() >= 512 {
                        break;
                    }
                }
                // Token deltas come faster than anyone reads, and each pass
                // draws the chat again: what comes within a moment lands
                // together.
                if batch.len() < 512 {
                    cx.background_executor().timer(APPLY_EVERY).await;
                    while let Ok(next) = async_rx.try_recv() {
                        batch.push(next);
                        if batch.len() >= 1024 {
                            break;
                        }
                    }
                }
                if this
                    .update(cx, |this, cx| this.apply_batch(batch, kind, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Resolves the openAE conversation a provider-native update belongs to.
    ///
    /// Asks memory only: a provider that others use too speaks of many
    /// sessions that belong to no conversation here.
    pub(super) fn conversation_for_update(
        &self,
        kind: HarnessKind,
        native: &str,
    ) -> Option<String> {
        let key = native_key(Some(kind), native);
        if let Some(id) = self.native_index.get(&key) {
            return Some(id.clone());
        }
        self.chats
            .lives()
            .find(|live| live.harness == kind && live.native_session_id.as_deref() == Some(native))
            .map(|live| live.conversation_id.clone())
    }

    /// Ties a provider's session to a chat, as starting one does.
    #[cfg(test)]
    pub(crate) fn link_for_test(&mut self, kind: HarnessKind, native: &str, conversation: &str) {
        self.native_index
            .insert(native_key(Some(kind), native), conversation.to_owned());
    }

    /// The chat that session `native` of `kind` works for, to answer a tool
    /// call it made.
    pub(crate) fn caller(
        &self,
        kind: HarnessKind,
        native: &str,
    ) -> Option<crate::agent_tools::Caller> {
        let conversation = self.conversation_for_update(kind, native)?;
        let title = self
            .chats
            .live(&conversation)
            .map(|live| live.title.clone())
            .or_else(|| self.row(&conversation).map(|row| row.record.title.clone()))
            .unwrap_or_default();
        Some(crate::agent_tools::Caller {
            root: self.folder_of(&conversation).to_path_buf(),
            project: self.root.clone(),
            allow_all: self.allows_all(&conversation),
            conversation,
            chat: title.into(),
        })
    }

    /// Applies a coalesced batch of wire updates and notifies once per
    /// concern.
    pub(super) fn apply_batch(
        &mut self,
        updates: Vec<SessionUpdate>,
        kind: HarnessKind,
        cx: &mut Context<Self>,
    ) {
        if self.ended {
            return;
        }
        let mut changed = false;
        let mut transcript_ids: Vec<String> = Vec::new();
        let mut sync_ids: Vec<String> = Vec::new();
        let mut refresh: Option<HarnessKind> = None;
        let mut catalog_changed = false;
        let mut ended: Vec<String> = Vec::new();
        let mut lost: Option<String> = None;
        let mut resumed = false;
        for update in coalesce_updates(updates) {
            let SessionUpdate { session, event } = update;
            let native = session.provider_session_id;
            if native.is_empty() {
                match &event {
                    AgentEvent::SessionLost(error) => lost = Some(error.detail.clone()),
                    AgentEvent::StreamResumed => resumed = true,
                    _ => {}
                }
            }
            let targets: Vec<String> = if native.is_empty() {
                // Session-less harness updates (stream lost, app-server
                // stopped, connected notices) apply to every open
                // conversation of that provider instead of being dropped.
                self.chats
                    .lives()
                    .filter(|live| live.harness == kind)
                    .map(|live| live.conversation_id.clone())
                    .collect()
            } else {
                let Some(conversation_id) = self.conversation_for_update(kind, &native) else {
                    continue;
                };
                if !self.chats.is_loaded(&conversation_id) {
                    // It is applied once the conversation has been read.
                    let update = SessionUpdate {
                        session: SessionRef {
                            provider_session_id: native,
                        },
                        event,
                    };
                    let missed = &mut self.chats.entry(&conversation_id).missed;
                    missed.push((kind, update));
                    if missed.len() == 1 {
                        self.catch_up(&conversation_id, cx);
                    }
                    continue;
                }
                vec![conversation_id]
            };
            for conversation_id in targets {
                if !self.belongs_to_active_session(&conversation_id, kind, &native, &event) {
                    continue;
                }
                if matches!(event, AgentEvent::CatalogChanged) {
                    catalog_changed = true;
                }
                let effect = self.apply_event_inner(Some(kind), &conversation_id, event.clone());
                if effect.changed {
                    changed = true;
                }
                self.answer_permission_automatically(&conversation_id, &event, cx);
                self.sync_delegation_for_child(&conversation_id, cx);
                if effect.transcript && !transcript_ids.contains(&conversation_id) {
                    transcript_ids.push(conversation_id.clone());
                }
                if effect.refresh_sessions.is_some() {
                    refresh = effect.refresh_sessions;
                    if self.providers[kind]
                        .capabilities
                        .is_none_or(|capabilities| capabilities.title_rename)
                    {
                        self.untold.insert(conversation_id.clone());
                    }
                    ended.push(conversation_id.clone());
                }
                if effect.sync_transcript && !sync_ids.contains(&conversation_id) {
                    sync_ids.push(conversation_id);
                }
            }
        }
        if let Some(kind) = refresh {
            self.reload_lists(cx);
            self.refresh_sessions(kind, cx);
        }
        if catalog_changed {
            if kind == HarnessKind::Antigravity {
                crate::provider_store::ProviderStore::antigravity_modes_learned(cx);
            }
            if self.providers[kind].connected() {
                self.load_catalog(kind, cx);
            }
        }
        if let Some(error) = lost {
            self.disconnect(kind, error, cx);
        }
        if resumed {
            // Whatever happened while nobody listened is read again.
            self.attach_live_on(kind, cx);
        }
        if changed {
            self.changed(cx);
        }
        for conversation_id in ended {
            let id = conversation_id.clone();
            let look = move |this: &mut Self, cx: &mut Context<Self>| {
                if this.lost_folder(&id).is_some()
                    && let Some(checkout) = this.checkout_of(&id)
                {
                    cx.emit(ChatEvent::FolderGone { checkout });
                }
            };
            self.look_at_folder(&conversation_id, look, cx);
        }
        for conversation_id in transcript_ids {
            cx.emit(ChatEvent::TranscriptUpdated { conversation_id });
        }
        for conversation_id in sync_ids {
            self.request_transcript_sync(&conversation_id, cx);
        }
    }

    /// Reads a conversation something happened in that is not loaded, which
    /// applies what happened.
    fn catch_up(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let id = conversation_id.to_owned();
        self.when_loaded(
            conversation_id,
            move |this, loaded, _| {
                if !loaded && let Some(chat) = this.chats.get_mut(&id) {
                    chat.missed.clear();
                }
            },
            cx,
        );
    }

    /// Applies what happened in a conversation while it was being read, before
    /// anything newer.
    pub(super) fn apply_missed(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let missed = std::mem::take(&mut self.chats.entry(conversation_id).missed);
        for (kind, update) in missed {
            self.apply_batch(vec![update], kind, cx);
        }
    }

    /// Answers a permission request immediately when the conversation's mode
    /// allows everything. Questions are never answered this way.
    pub(super) fn answer_permission_automatically(
        &mut self,
        conversation_id: &str,
        event: &AgentEvent,
        cx: &mut Context<Self>,
    ) {
        let request = match event {
            AgentEvent::PermissionAsked(request) => request,
            AgentEvent::StatusChanged(SessionLiveStatus::WaitingPermission(request)) => request,
            _ => return,
        };
        if !self.allows_all(conversation_id) {
            return;
        }
        let id = request.id.clone();
        self.decide(conversation_id, id, PermissionDecision::AllowOnce, cx);
    }

    /// Answers permissions held by a session that was opened in a mode that
    /// allows everything.
    pub(super) fn answer_held_permissions_automatically(
        &mut self,
        conversation_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.allows_all(conversation_id) {
            return;
        }
        let ids: Vec<String> = self
            .chats
            .live(conversation_id)
            .map(|live| {
                live.held
                    .iter()
                    .filter_map(|held| match held {
                        HeldRequest::Permission(request) => Some(request.id.clone()),
                        HeldRequest::Question(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            self.decide(conversation_id, id, PermissionDecision::AllowOnce, cx);
        }
    }

    /// Whether an event concerns the session its conversation runs on now. A
    /// session left behind by a provider switch may still speak up; only its
    /// background work is of interest then.
    fn belongs_to_active_session(
        &self,
        conversation_id: &str,
        kind: HarnessKind,
        native: &str,
        event: &AgentEvent,
    ) -> bool {
        let about_activities = matches!(
            event,
            AgentEvent::ActivityUpdated(_)
                | AgentEvent::ActivityOutput { .. }
                | AgentEvent::ActivityTool { .. }
                | AgentEvent::ActivitiesReconciled { .. }
        );
        about_activities
            || self.chats.live(conversation_id).is_some_and(|live| {
                live.harness == kind
                    && (native.is_empty() || live.native_session_id.as_deref() == Some(native))
            })
    }

    pub(super) fn apply_event_inner(
        &mut self,
        kind_hint: Option<HarnessKind>,
        conversation_id: &str,
        event: AgentEvent,
    ) -> EventEffect {
        let transcript_only = matches!(
            &event,
            AgentEvent::TextStarted
                | AgentEvent::TextDelta { .. }
                | AgentEvent::ThinkingStarted
                | AgentEvent::ThinkingDelta { .. }
                | AgentEvent::TextEnded
                | AgentEvent::ThinkingEnded
                | AgentEvent::ToolStarted { .. }
                | AgentEvent::ToolProgress { .. }
                | AgentEvent::ToolCompleted { .. }
                | AgentEvent::Notice { .. }
                | AgentEvent::LimitNear(_)
                | AgentEvent::Error(_)
                | AgentEvent::StreamResumed
                | AgentEvent::CatalogChanged
        );
        let mut transcript = transcript_only;
        let mut changed = !transcript_only;
        let mut refresh_sessions = None;
        let mut sync_transcript = false;
        let Some(mut live) = self.chats.take_live(conversation_id) else {
            return EventEffect::default();
        };
        let db = self.db.clone();
        let now = when::unix_now();
        let kind = kind_hint.unwrap_or(live.harness);

        // What was tried again got through: the list, the tab and the header
        // say so too.
        if event.is_answer() && matches!(live.status, SessionLiveStatus::Retrying { .. }) {
            live.status = SessionLiveStatus::Running;
            changed = true;
        }

        match event {
            AgentEvent::TurnStarted => {
                transcript = true;
                sync_transcript = true;
                live.status = SessionLiveStatus::Running;
                live.notices.clear();
                live.limits.clear();
                live.errors.clear();
                turn_runs(&db, &mut live, now);
                // One that came too late for the turn before started this
                // one.
                place_all_steered(&db, &mut live, now);
                touch(&db, conversation_id, now);
            }
            AgentEvent::TextStarted => live.streaming_text.clear(),
            AgentEvent::TextDelta { delta } => live.streaming_text.push_str(&delta),
            AgentEvent::TextEnded => {
                let text = std::mem::take(&mut live.streaming_text);
                if !text.is_empty() {
                    push_live_entry(&mut live, TranscriptEntry::AssistantText { text });
                }
                place_steered(&db, &mut live, now);
            }
            AgentEvent::ThinkingStarted => live.streaming_thinking.clear(),
            AgentEvent::ThinkingDelta { delta } => live.streaming_thinking.push_str(&delta),
            AgentEvent::ThinkingEnded => {
                let text = std::mem::take(&mut live.streaming_thinking);
                if !text.is_empty() {
                    push_live_entry(&mut live, TranscriptEntry::Reasoning { text });
                }
            }
            AgentEvent::ToolStarted { id, title, summary } => {
                // One that has no name for it still gets a step of its own
                // each time.
                let id = if id == COMPACTION {
                    match open_compaction(&live) {
                        Some(open) => open.to_owned(),
                        None => format!("{COMPACTION}-{}", db.new_id()),
                    }
                } else {
                    id
                };
                let existing = live.entries.iter_mut().find_map(|entry| match entry {
                    TranscriptEntry::Tool {
                        id: entry_id,
                        name,
                        summary: entry_summary,
                        ..
                    } if *entry_id == id => Some((name, entry_summary)),
                    _ => None,
                });
                match existing {
                    Some((name, entry_summary)) => {
                        if let Some(title) = title {
                            *name = title;
                        }
                        if !summary.is_empty() {
                            *entry_summary = summary;
                        }
                    }
                    None => push_live_entry(
                        &mut live,
                        TranscriptEntry::Tool {
                            id,
                            name: title.unwrap_or_else(|| "tool".to_owned()),
                            ok: None,
                            summary,
                        },
                    ),
                }
                place_steered(&db, &mut live, now);
            }
            AgentEvent::ToolProgress { id, summary } => {
                if let Some(TranscriptEntry::Tool {
                    summary: entry_summary,
                    ..
                }) = live.entries.iter_mut().find(
                    |entry| matches!(entry, TranscriptEntry::Tool { id: entry_id, .. } if *entry_id == id),
                ) {
                    // What it is about stays in front of how it goes.
                    *entry_summary = agent::images::merge_result(entry_summary, summary);
                }
            }
            AgentEvent::ToolCompleted {
                id,
                ok,
                summary: result,
            } => {
                let id = if id == COMPACTION {
                    open_compaction(&live).map_or(id, str::to_owned)
                } else {
                    id
                };
                let step =
                    live.entries
                        .iter_mut()
                        .enumerate()
                        .find_map(|(index, entry)| match entry {
                            TranscriptEntry::Tool {
                                id: entry_id,
                                ok,
                                summary,
                                ..
                            } if *entry_id == id => Some((index, ok, summary)),
                            _ => None,
                        });
                if let Some((index, entry_ok, entry_summary)) = step {
                    *entry_ok = Some(ok);
                    *entry_summary = agent::images::merge_result(entry_summary, result);
                    // Stored before it was done, for a message that came
                    // meanwhile.
                    if let Some(Some(row)) = live.persisted.get(index) {
                        let (row, summary) = (*row, entry_summary.clone());
                        db.write("store how a step ended", move |db| {
                            db.finish_tool_message(row, ok, &summary)
                        });
                    }
                }
            }
            AgentEvent::PermissionAsked(request) => {
                hold_request(&db, &mut live, HeldRequest::Permission(request), now);
            }
            AgentEvent::QuestionAsked(question) => {
                hold_request(&db, &mut live, HeldRequest::Question(question), now);
            }
            AgentEvent::PermissionSettled { id } | AgentEvent::QuestionSettled { id } => {
                if live.settle(&id).is_some() && live.held.is_empty() {
                    turn_resumes(&db, &mut live, now);
                }
            }
            AgentEvent::StatusChanged(status) => match status {
                SessionLiveStatus::WaitingPermission(request) => {
                    hold_request(&db, &mut live, HeldRequest::Permission(request), now);
                }
                SessionLiveStatus::WaitingAnswer(question) => {
                    hold_request(&db, &mut live, HeldRequest::Question(question), now);
                }
                // A held request outranks what the server thinks the session
                // is doing.
                _ if !live.held.is_empty() => {}
                SessionLiveStatus::Idle => live.status = status,
                SessionLiveStatus::Running | SessionLiveStatus::Retrying { .. } => {
                    turn_runs(&db, &mut live, now);
                    live.status = status;
                }
            },
            AgentEvent::ModeChanged { mode } => {
                live.agent = Some(mode.clone());
                let id = conversation_id.to_owned();
                db.write("store the permission mode", move |db| {
                    db.set_conversation_agent(&id, Some(&mode), now)
                });
            }
            AgentEvent::PermissionChanged { permission } => {
                live.permission = Some(permission.clone());
                let id = conversation_id.to_owned();
                db.write("store the permission mode", move |db| {
                    db.set_conversation_permission(&id, Some(&permission), now)
                });
            }
            AgentEvent::TitleChanged { title } => {
                // What openAE itself just told the provider about its title
                // is not a title the provider chose.
                let raw = title.trim();
                let ours = raw == live.title || raw == agent::titles::marked(&live.title);
                if !raw.is_empty() && !ours {
                    if kind == HarnessKind::Antigravity {
                        let locked = self
                            .row(conversation_id)
                            .is_some_and(|row| row.record.title_locked);
                        if !locked && is_meaningful_title(raw) && raw != live.title {
                            live.title = raw.to_owned();
                            let (id, title) = (conversation_id.to_owned(), raw.to_owned());
                            db.write("store the conversation's title", move |db| {
                                db.auto_title_conversation(&id, &title, now)
                            });
                            changed = true;
                        }
                    } else {
                        refresh_sessions = Some(kind);
                    }
                }
            }
            AgentEvent::CatalogChanged => {}
            AgentEvent::UsageUpdated(usage) => {
                live.usage = usage;
                store_usage(&db, &live, kind);
            }
            AgentEvent::TurnCompleted(outcome) => {
                end_turn(&db, &mut live, outcome, now);
                transcript = true;
                if kind != HarnessKind::Antigravity {
                    refresh_sessions = Some(kind);
                }
                sync_transcript = true;
            }
            AgentEvent::SessionLost(error) => {
                self.terminate_provider_activities(
                    conversation_id,
                    &mut live,
                    kind.id(),
                    &format!(
                        "Stopped when the {} connection ended: {}",
                        kind.label(),
                        error.detail
                    ),
                    now * 1000,
                );
                // An idle session comes back by itself with the next
                // message; only a turn cut short is worth showing.
                if live
                    .execution
                    .as_ref()
                    .is_some_and(|execution| execution.state.is_active())
                {
                    end_turn(&db, &mut live, TurnOutcome::Failed { error }, now);
                } else {
                    live.held.clear();
                    live.status = SessionLiveStatus::Idle;
                }
                transcript = true;
            }
            AgentEvent::StreamResumed => {}
            AgentEvent::Notice { text, level } => push_notice(&mut live, text, level),
            AgentEvent::LimitNear(warning) => self.limit_near(&mut live, kind, warning),
            AgentEvent::Error(error) => push_agent_error(&mut live, error),
            AgentEvent::ActivityUpdated(info) => {
                self.upsert_activity(conversation_id, &mut live, info, now * 1000)
            }
            AgentEvent::ActivityOutput { id, text } => {
                self.append_activity_output(conversation_id, &mut live, &id, &text, now * 1000)
            }
            AgentEvent::ActivityTool { activity_id, tool } => self.upsert_activity_tool(
                conversation_id,
                &mut live,
                &activity_id,
                tool,
                now * 1000,
            ),
            AgentEvent::ActivitiesReconciled {
                provider,
                scope,
                activities,
            } => self.reconcile_activities(
                conversation_id,
                &mut live,
                &provider,
                &scope,
                activities,
                now * 1000,
            ),
        }

        self.chats.load(live);
        EventEffect {
            changed,
            transcript,
            refresh_sessions,
            sync_transcript,
        }
    }
}

/// Closes the running turn: keeps what was shown, stores it and records how
/// it went.
fn end_turn(db: &Database, live: &mut LiveSession, outcome: TurnOutcome, now: i64) {
    // Some providers end a turn without closing the open text or reasoning
    // block (notably an interrupted stream).
    keep_streamed(live);
    live.held.clear();
    live.status = SessionLiveStatus::Idle;
    let (state, error) = match outcome {
        TurnOutcome::Completed => (ExecutionState::Completed, None),
        TurnOutcome::Interrupted => {
            push_notice(live, "Generation stopped".to_owned(), NoticeLevel::Info);
            (ExecutionState::Interrupted, None)
        }
        TurnOutcome::Failed { error } => {
            let detail = error.detail.clone();
            push_agent_error(live, error);
            (ExecutionState::Failed, Some(detail))
        }
    };
    let conversation_id = live.conversation_id.clone();
    turn_ended(db, live, state, error.as_deref(), now);
    let execution_id = live.execution.as_ref().map(|execution| execution.id);
    let provider_id = live.harness.id();
    flush_live_entries(
        db,
        &conversation_id,
        live,
        provider_id,
        execution_id,
        None,
        now,
    );
    place_steered(db, live, now);
    touch(db, &conversation_id, now);
}

/// Stores what a running turn said and did so far: openAE stops following it.
/// The turn itself stays open in the database, which the next start takes for
/// one that was cut off.
pub(super) fn keep_unfinished(db: &Database, live: &mut LiveSession, now: i64) {
    let Some(turn) = live
        .execution
        .as_ref()
        .filter(|turn| turn.state.is_active())
    else {
        return;
    };
    let turn_id = turn.id;
    keep_streamed(live);
    let (id, provider) = (live.conversation_id.clone(), live.harness.id());
    flush_live_entries(db, &id, live, provider, Some(turn_id), None, now);
    place_steered(db, live, now);
}

/// Moves what was being written into the transcript.
fn keep_streamed(live: &mut LiveSession) {
    if !live.streaming_text.is_empty() {
        let text = std::mem::take(&mut live.streaming_text);
        push_live_entry(live, TranscriptEntry::AssistantText { text });
    }
    if !live.streaming_thinking.is_empty() {
        let text = std::mem::take(&mut live.streaming_thinking);
        push_live_entry(live, TranscriptEntry::Reasoning { text });
    }
}

/// Notes that something happened in the conversation just now.
fn touch(db: &Database, conversation_id: &str, now: i64) {
    let id = conversation_id.to_owned();
    db.write("record the conversation's activity", move |db| {
        db.touch_conversation(&id, now)
    });
}
