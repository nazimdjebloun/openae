//! Turning provider events into conversation state.

use super::helpers::{
    EventEffect, coalesce_updates, finish_current_execution, flush_live_entries, hold_request,
    mark_execution_running, native_key, place_all_steered, place_steered, push_agent_error,
    push_live_entry, push_notice, resume_execution,
};
use super::*;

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
                // Token deltas come faster than frames: a frame's worth lands
                // in one apply pass, as nobody sees the ones between.
                if batch.len() < 512 {
                    cx.background_executor()
                        .timer(Duration::from_millis(16))
                        .await;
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
    /// Hits the in-memory index first; a miss (a session linked before this
    /// workspace knew it) asks SQLite once and remembers the answer.
    pub(super) fn conversation_for_update(
        &mut self,
        kind: HarnessKind,
        native: &str,
    ) -> Option<String> {
        let key = native_key(Some(kind), native);
        if let Some(id) = self.native_index.get(&key) {
            return Some(id.clone());
        }
        if let Ok(Some(id)) = self
            .sessions_db
            .conversation_for_native_session(kind.id(), native)
        {
            self.native_index.insert(key, id.clone());
            return Some(id);
        }
        self.live
            .values()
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
        &mut self,
        kind: HarnessKind,
        native: &str,
    ) -> Option<crate::agent_tools::Caller> {
        let conversation = self.conversation_for_update(kind, native)?;
        let title = self
            .live
            .get(&conversation)
            .map(|live| live.title.clone())
            .or_else(|| {
                let mut rows = self.conversations.iter();
                rows.find(|row| row.record.id == conversation)
                    .map(|row| row.record.title.clone())
            })
            .unwrap_or_default();
        Some(crate::agent_tools::Caller {
            root: self.root.clone(),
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
        let mut changed = false;
        let mut transcript_ids: Vec<String> = Vec::new();
        let mut sync_ids: Vec<String> = Vec::new();
        let mut refresh: Option<HarnessKind> = None;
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
                self.live
                    .iter()
                    .filter(|(_, live)| live.harness == kind)
                    .map(|(id, _)| id.clone())
                    .collect()
            } else {
                let Some(conversation_id) = self.conversation_for_update(kind, &native) else {
                    continue;
                };
                if !self.live.contains_key(&conversation_id) {
                    let Some(record) = self
                        .sessions_db
                        .conversation(&conversation_id)
                        .ok()
                        .flatten()
                    else {
                        continue;
                    };
                    let live = self.make_live_from_db(&record);
                    self.live.insert(conversation_id.clone(), live);
                }
                vec![conversation_id]
            };
            for conversation_id in targets {
                if !self.belongs_to_active_session(&conversation_id, kind, &native, &event) {
                    continue;
                }
                let effect = self.apply_event_inner(Some(kind), &conversation_id, event.clone());
                if effect.changed {
                    changed = true;
                }
                if effect.transcript && !transcript_ids.contains(&conversation_id) {
                    transcript_ids.push(conversation_id.clone());
                }
                if effect.refresh_sessions.is_some() {
                    refresh = effect.refresh_sessions;
                }
                if effect.sync_transcript && !sync_ids.contains(&conversation_id) {
                    sync_ids.push(conversation_id);
                }
            }
        }
        if let Some(kind) = refresh {
            self.reload_lists();
            self.refresh_sessions(kind, cx);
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
        for conversation_id in transcript_ids {
            cx.emit(ChatEvent::TranscriptUpdated { conversation_id });
        }
        for conversation_id in sync_ids {
            self.request_transcript_sync(&conversation_id, cx);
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
            || self.live.get(conversation_id).is_some_and(|live| {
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
                | AgentEvent::Error(_)
                | AgentEvent::StreamResumed
        );
        let mut transcript = transcript_only;
        let changed = !transcript_only;
        let mut refresh_sessions = None;
        let mut sync_transcript = false;
        let Some(mut live) = self.live.remove(conversation_id) else {
            return EventEffect::default();
        };
        let db = self.sessions_db.clone();
        let now = when::unix_now();
        let kind = kind_hint.unwrap_or(live.harness);
        let native = live.native_session_id.clone();

        match event {
            AgentEvent::TurnStarted => {
                transcript = true;
                sync_transcript = true;
                live.status = SessionLiveStatus::Running;
                live.notices.clear();
                live.errors.clear();
                mark_execution_running(
                    &db,
                    conversation_id,
                    kind,
                    native.as_deref(),
                    &mut live.execution,
                    now,
                );
                // One that came too late for the turn before started this
                // one.
                place_all_steered(&db, &mut live, now);
                db.touch_conversation(conversation_id, now)
                    .log_err("chat", "record the conversation's activity");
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
            AgentEvent::ToolStarted {
                id,
                title,
                summary,
            } => {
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
                    *entry_summary = summary;
                }
            }
            AgentEvent::ToolCompleted { id, ok, summary: result } => {
                let step = live.entries.iter_mut().enumerate().find_map(|(index, entry)| {
                    match entry {
                        TranscriptEntry::Tool {
                            id: entry_id,
                            ok,
                            summary,
                            ..
                        } if *entry_id == id => Some((index, ok, summary)),
                        _ => None,
                    }
                });
                if let Some((index, entry_ok, entry_summary)) = step {
                    *entry_ok = Some(ok);
                    *entry_summary = agent::images::merge_result(entry_summary, result);
                    // Stored before it was done, for a message that came
                    // meanwhile.
                    if let Some(Some(row)) = live.persisted.get(index) {
                        db.finish_tool_message(*row, ok, entry_summary)
                            .log_err("chat", "store how a step ended");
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
                    resume_execution(&db, &mut live.execution, now);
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
                    mark_execution_running(
                        &db,
                        conversation_id,
                        kind,
                        native.as_deref(),
                        &mut live.execution,
                        now,
                    );
                    live.status = status;
                }
            },
            AgentEvent::ModeChanged { mode } => {
                db.set_conversation_agent(conversation_id, Some(&mode), now)
                    .log_err("chat", "store the permission mode");
                live.agent = Some(mode);
            }
            AgentEvent::UsageUpdated(usage) => live.usage = usage,
            AgentEvent::TurnCompleted(outcome) => {
                end_turn(&db, &mut live, outcome, now);
                transcript = true;
                refresh_sessions = Some(kind);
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
            AgentEvent::Error(error) => push_agent_error(&mut live, error),
            AgentEvent::ActivityUpdated(info) => {
                self.upsert_activity(conversation_id, &mut live, info, now * 1000)
            }
            AgentEvent::ActivityOutput { id, text } => {
                self.append_activity_output(conversation_id, &mut live, &id, &text, now * 1000)
            }
            AgentEvent::ActivityTool {
                activity_id,
                tool,
            } => self.upsert_activity_tool(conversation_id, &mut live, &activity_id, tool, now * 1000),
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

        self.live.insert(conversation_id.to_owned(), live);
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
fn end_turn(db: &SessionStore, live: &mut LiveSession, outcome: TurnOutcome, now: i64) {
    // Some providers end a turn without closing the open text or reasoning
    // block (notably an interrupted stream). Keep what was shown by moving
    // it into the transcript.
    if !live.streaming_text.is_empty() {
        let text = std::mem::take(&mut live.streaming_text);
        push_live_entry(live, TranscriptEntry::AssistantText { text });
    }
    if !live.streaming_thinking.is_empty() {
        let text = std::mem::take(&mut live.streaming_thinking);
        push_live_entry(live, TranscriptEntry::Reasoning { text });
    }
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
    let native = live.native_session_id.clone();
    finish_current_execution(
        db,
        &conversation_id,
        live.harness,
        native.as_deref(),
        &mut live.execution,
        state,
        error.as_deref(),
        now,
    );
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
    db.touch_conversation(&conversation_id, now)
        .log_err("chat", "record the conversation's activity");
}
