//! Per-conversation activity state: subagents, background tasks, dev
//! servers and other long-running processes reported by providers.
//!
//! The store keeps one merged [`ActivityInfo`] per stable id in the
//! conversation's [`LiveSession`], persists snapshots to SQLite so
//! terminal activities stay readable after a tab closes or openAE
//! restarts, and cleans up running entries when a provider connection
//! is lost or a provider's authoritative list stops reporting them. A
//! turn ending never finishes an activity: background work outlives
//! turns, and only the provider's own activity events (or a lost
//! connection) end one.

use super::*;
use agent::activity::{
    ActivityConfidence, ActivityInfo, ActivityKind, ActivityStatus, MAX_TERMINAL_ACTIVITIES,
    infer_dev_server,
};
use agent::events::{StepWork, TranscriptEntry, TranscriptItem};
use sessions::ActivityRecord;

impl ChatStore {
    /// Merges one reported activity snapshot into the conversation,
    /// persisting it when anything actually changed.
    pub(super) fn upsert_activity(
        &self,
        conversation_id: &str,
        live: &mut LiveSession,
        mut fresh: ActivityInfo,
        now_ms: i64,
    ) {
        infer_dev_server(&mut fresh);
        if fresh.started_at_ms.is_none() && fresh.status.is_active() {
            fresh.started_at_ms = Some(now_ms);
        }
        if fresh.status.is_terminal() && fresh.completed_at_ms.is_none() {
            fresh.completed_at_ms = Some(now_ms);
        }
        // An unreported model falls back to the session's model,
        // labelled inherited in the UI (`model_reported` stays false).
        if fresh.model.is_none()
            && let Some(model) = &live.model
        {
            fresh.model = Some(if model.name.is_empty() {
                model.model_id.clone()
            } else {
                model.name.clone()
            });
            fresh.model_reported = false;
        }
        let fresh_id = fresh.id.clone();
        let activities = Arc::make_mut(&mut live.activities);
        let existing = activities
            .iter_mut()
            .find(|activity| activity.id == fresh_id);
        let changed = match existing {
            Some(current) => {
                let before = current.clone();
                current.merge(fresh);
                // Stamp an end the merge left unset.
                if current.status.is_terminal() && current.completed_at_ms.is_none() {
                    current.completed_at_ms = Some(now_ms);
                }
                *current != before
            }
            None => {
                if fresh.title.is_empty() {
                    fresh.title = fresh
                        .description
                        .clone()
                        .unwrap_or_else(|| "Background task".to_owned());
                }
                activities.push(fresh);
                true
            }
        };
        prune_terminal_activities(activities);
        if changed {
            self.persist_activity_by_id(conversation_id, live, &fresh_id);
        }
    }

    /// Appends streamed output to an activity, creating a minimal stub
    /// if the output arrived before any snapshot did.
    pub(super) fn append_activity_output(
        &self,
        conversation_id: &str,
        live: &mut LiveSession,
        id: &str,
        text: &str,
        now_ms: i64,
    ) {
        let activity = ensure_activity_stub(live, id, now_ms);
        activity.append_output(text);
        infer_dev_server(activity);
        if activity.status.is_terminal() {
            self.persist_activity_snapshot(conversation_id, activity);
        }
    }

    /// Upserts one tool call inside an activity.
    pub(super) fn upsert_activity_tool(
        &self,
        conversation_id: &str,
        live: &mut LiveSession,
        activity_id: &str,
        tool: agent::activity::ActivityToolCall,
        now_ms: i64,
    ) {
        let activity = ensure_activity_stub(live, activity_id, now_ms);
        activity.upsert_tool(tool);
        if activity.status.is_terminal() {
            self.persist_activity_snapshot(conversation_id, activity);
        }
    }

    /// Applies a provider's authoritative activity list for one scope:
    /// every listed activity is upserted, and a still-active activity
    /// in the same provider and scope that the list no longer reports
    /// is marked stopped.
    pub(super) fn reconcile_activities(
        &self,
        conversation_id: &str,
        live: &mut LiveSession,
        provider: &str,
        scope: &str,
        activities: Vec<ActivityInfo>,
        now_ms: i64,
    ) {
        let reported: HashSet<String> = activities
            .iter()
            .map(|activity| activity.id.clone())
            .collect();
        for activity in activities {
            self.upsert_activity(conversation_id, live, activity, now_ms);
        }
        let mut stopped = Vec::new();
        let activities = Arc::make_mut(&mut live.activities);
        for activity in activities.iter_mut() {
            if activity.provider == provider
                && activity.scope.as_deref() == Some(scope)
                && activity.status.is_active()
                && !reported.contains(activity.id.as_str())
            {
                activity.status = ActivityStatus::Stopped;
                activity.completed_at_ms = Some(now_ms);
                activity.error = Some(format!(
                    "No longer reported by {}",
                    HarnessKind::from_id(provider)
                        .map(|kind| kind.label())
                        .unwrap_or(provider)
                ));
                stopped.push(activity.clone());
            }
        }
        for activity in &stopped {
            self.persist_activity_snapshot(conversation_id, activity);
        }
        prune_terminal_activities(activities);
    }

    /// Marks every still-active activity of one provider as stopped.
    /// Called when the provider connection or process is lost, so no
    /// stale spinner survives a session loss.
    pub(super) fn terminate_provider_activities(
        &self,
        conversation_id: &str,
        live: &mut LiveSession,
        provider: &str,
        reason: &str,
        now_ms: i64,
    ) {
        let mut ended = Vec::new();
        for activity in Arc::make_mut(&mut live.activities) {
            if activity.provider == provider && activity.status.is_active() {
                activity.status = ActivityStatus::Stopped;
                activity.completed_at_ms = Some(now_ms);
                activity.error = Some(reason.to_string());
                ended.push(activity.clone());
            }
        }
        for activity in &ended {
            self.persist_activity_snapshot(conversation_id, activity);
        }
    }

    /// Ties activities to the steps that started them, from the provider's
    /// history: ones stored before their provider told, or that began while
    /// nobody listened. Returns whether any was.
    pub(super) fn link_activities(
        &mut self,
        conversation_id: &str,
        items: &[TranscriptItem],
    ) -> bool {
        let Some(live) = self.chats.live_mut(conversation_id) else {
            return false;
        };
        if live.activities.is_empty() {
            return false;
        }
        let provider = live.harness.id();
        let steps: Vec<(&str, &StepWork)> = items
            .iter()
            .filter_map(|item| match (&item.entry, &item.work) {
                (TranscriptEntry::Tool { id, .. }, Some(work)) => Some((id.as_str(), work)),
                _ => None,
            })
            .collect();
        let mut known: HashSet<String> = live
            .activities
            .iter()
            .flat_map(|activity| [&activity.native_id, &activity.parent_id])
            .flatten()
            .cloned()
            .collect();
        let mut linked = Vec::new();
        for (step, work) in steps {
            if known.contains(step) {
                continue;
            }
            let Some(at) = live
                .activities
                .iter()
                .position(|activity| activity.provider == provider && is_work(activity, work))
            else {
                continue;
            };
            let activity = &mut Arc::make_mut(&mut live.activities)[at];
            if work.goes_on {
                activity.parent_id = Some(step.to_owned());
            } else {
                activity.native_id = Some(step.to_owned());
                activity.parent_id = None;
            }
            known.insert(step.to_owned());
            linked.push(activity.clone());
        }
        for activity in &linked {
            self.persist_activity_snapshot(conversation_id, activity);
        }
        !linked.is_empty()
    }

    /// Gives work that ended while nobody listened the end its provider's
    /// history tells. Until then it reads as interrupted. Returns whether
    /// any did.
    pub(super) fn settle_activities(
        &mut self,
        conversation_id: &str,
        items: &[TranscriptItem],
    ) -> bool {
        let Some(live) = self.chats.live_mut(conversation_id) else {
            return false;
        };
        let cut_off = |activity: &ActivityInfo| {
            matches!(
                activity.status,
                ActivityStatus::Interrupted | ActivityStatus::Stopped
            )
        };
        if !live.activities.iter().any(cut_off) {
            return false;
        }
        let provider = live.harness.id();
        let mut settled = Vec::new();
        for item in items {
            let (TranscriptEntry::Tool { id: step, .. }, Some(work)) = (&item.entry, &item.work)
            else {
                continue;
            };
            let Some(end) = work.ended else {
                continue;
            };
            let Some(at) = live.activities.iter().position(|activity| {
                activity.provider == provider
                    && cut_off(activity)
                    && (activity.native_id.as_ref() == Some(step)
                        || activity.parent_id.as_ref() == Some(step)
                        || (work.native_id.is_some() && activity.native_id == work.native_id))
            }) else {
                continue;
            };
            let activity = &mut Arc::make_mut(&mut live.activities)[at];
            activity.status = end.status;
            activity.completed_at_ms = end.at_ms.or(activity.completed_at_ms);
            activity.exit_code = end.exit_code.or(activity.exit_code);
            activity.error = None;
            settled.push(activity.clone());
        }
        for activity in &settled {
            self.persist_activity_snapshot(conversation_id, activity);
        }
        !settled.is_empty()
    }

    /// Persists the current snapshot of one activity by id.
    fn persist_activity_by_id(&self, conversation_id: &str, live: &LiveSession, id: &str) {
        if let Some(activity) = live.activities.iter().find(|activity| activity.id == id) {
            self.persist_activity_snapshot(conversation_id, activity);
        }
    }

    fn persist_activity_snapshot(&self, conversation_id: &str, activity: &ActivityInfo) {
        let record = activity_record(activity, when::unix_now());
        let id = conversation_id.to_owned();
        self.db.write("store an activity", move |db| {
            db.upsert_activity(&id, &record)
        });
    }

    /// Stops one activity through its provider, when the adapter set a
    /// real stop handle. The provider's own events confirm the end;
    /// on success the local row is also marked cancelled so the UI
    /// never waits on an event that may not come.
    pub fn stop_activity(
        &mut self,
        conversation_id: &str,
        activity_id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(delegation_id) = activity_id.strip_prefix(super::delegations::ACTIVITY_PREFIX) {
            if let Some(record) = self.delegation_record_by_id(delegation_id) {
                let _ = self.cancel_delegation(conversation_id, &record.handle, cx);
            }
            return;
        }
        let Some(activity) = self
            .chats
            .live(conversation_id)
            .and_then(|live| {
                live.activities
                    .iter()
                    .find(|activity| activity.id == activity_id)
            })
            .filter(|activity| activity.can_stop && activity.status.is_active())
            .cloned()
        else {
            return;
        };
        let Some(target) = self.send_target(conversation_id) else {
            return;
        };
        let id = conversation_id.to_owned();
        let activity_id = activity_id.to_owned();
        let stop_id = activity_id.clone();
        let session = target.session;
        self.provider_call(
            target.harness,
            move |harness| {
                harness.stop_activity(&session, &stop_id, activity.stop_handle.as_deref())
            },
            move |this, stopped, cx| {
                if let Err(error) = stopped {
                    this.report(&id, "Couldn't stop this activity", error, cx);
                    return;
                }
                let snapshot = this
                    .chats
                    .live_mut(&id)
                    .and_then(|live| {
                        Arc::make_mut(&mut live.activities)
                            .iter_mut()
                            .find(|activity| activity.id == activity_id)
                    })
                    .filter(|activity| activity.status.is_active())
                    .map(|activity| {
                        activity.status = ActivityStatus::Cancelled;
                        activity.completed_at_ms = Some(when::unix_now() * 1000);
                        activity.clone()
                    });
                if let Some(snapshot) = snapshot {
                    this.persist_activity_snapshot(&id, &snapshot);
                }
                this.changed(cx);
            },
            cx,
        );
    }
}

/// Whether `activity` is what a step ran. A command that ended with its step
/// is told by its text and by having begun while the step ran.
fn is_work(activity: &ActivityInfo, work: &StepWork) -> bool {
    if let Some(id) = &work.native_id {
        return activity.native_id.as_ref() == Some(id);
    }
    let (Some(command), Some((from, to))) = (&work.command, work.ran_ms) else {
        return false;
    };
    activity.status.is_terminal()
        && activity.command.as_ref() == Some(command)
        && activity
            .started_at_ms
            .is_some_and(|began| (from..=to).contains(&began))
}

/// What an activity known only by its id most likely is: `claude:<task>` and
/// `<provider>:sub:<agent>` are background work, the rest a process. Claude's
/// tasks and shell commands look alike, and the provider's first snapshot
/// corrects a wrong guess.
fn stub_kind(id: &str) -> ActivityKind {
    let (provider, rest) = id.split_once(':').unwrap_or((id, ""));
    let claude_task = provider == "claude" && !rest.is_empty();
    if claude_task || id.contains(":sub:") {
        ActivityKind::BackgroundTask
    } else {
        ActivityKind::Process
    }
}

/// Finds an activity by id or creates a minimal stub for output or a
/// tool that arrived before the provider's first snapshot.
fn ensure_activity_stub<'a>(
    live: &'a mut LiveSession,
    id: &str,
    now_ms: i64,
) -> &'a mut ActivityInfo {
    let activities = Arc::make_mut(&mut live.activities);
    if let Some(position) = activities.iter().position(|activity| activity.id == id) {
        return &mut activities[position];
    }
    let provider = id.split(':').next().unwrap_or("unknown").to_string();
    let kind = stub_kind(id);
    let mut stub = ActivityInfo::new(
        id.to_string(),
        provider,
        kind,
        id.rsplit(':').next().unwrap_or(id),
    );
    stub.started_at_ms = Some(now_ms);
    activities.push(stub);
    activities.last_mut().expect("stub was just pushed")
}

/// Drops the oldest terminal activities past the retention cap.
fn prune_terminal_activities(activities: &mut Vec<ActivityInfo>) {
    let terminal_count = activities
        .iter()
        .filter(|activity| activity.status.is_terminal())
        .count();
    let mut excess = terminal_count.saturating_sub(MAX_TERMINAL_ACTIVITIES);
    if excess == 0 {
        return;
    }
    activities.retain(|activity| {
        if excess > 0 && activity.status.is_terminal() {
            excess -= 1;
            return false;
        }
        true
    });
}

/// Converts a live activity into its persisted snapshot. Output is
/// already bounded in memory; tools and progress ride as JSON.
fn activity_record(activity: &ActivityInfo, now: i64) -> ActivityRecord {
    ActivityRecord {
        id: activity.id.clone(),
        provider_id: activity.provider.clone(),
        kind: activity.kind.as_persisted().to_string(),
        confidence: match activity.confidence {
            ActivityConfidence::Reported => "reported".to_string(),
            ActivityConfidence::Inferred => "inferred".to_string(),
        },
        scope: activity.scope.clone(),
        native_id: activity.native_id.clone(),
        parent_id: activity.parent_id.clone(),
        title: activity.title.clone(),
        description: activity.description.clone(),
        prompt: activity.prompt.clone(),
        agent_type: activity.agent_type.clone(),
        model: activity.model.clone(),
        model_reported: activity.model_reported,
        status: activity.status.as_persisted().to_string(),
        started_at_ms: activity.started_at_ms,
        completed_at_ms: activity.completed_at_ms,
        progress_json: activity
            .progress
            .as_ref()
            .and_then(|progress| serde_json::to_string(progress).ok()),
        output: activity.output.clone(),
        tools_json: serde_json::to_string(&activity.tools).unwrap_or_else(|_| "[]".to_string()),
        error: activity.error.clone(),
        exit_code: activity.exit_code,
        url: activity.url.clone(),
        port: activity.port.map(i64::from),
        pid: activity.pid,
        cwd: activity.cwd.clone(),
        command: activity.command.clone(),
        resources: activity.resources.join("\n"),
        can_stop: activity.can_stop,
        stop_handle: activity.stop_handle.clone(),
        updated_at: now,
    }
}

/// Converts a persisted snapshot back into a live activity. An
/// still-active row reloads as interrupted: after a restart the
/// provider has not re-reported it, so it must never read as running.
pub(super) fn activity_info_from_record(record: &ActivityRecord) -> Option<ActivityInfo> {
    let kind = ActivityKind::from_persisted(&record.kind)?;
    let mut status = ActivityStatus::from_persisted(&record.status)?;
    let mut completed_at_ms = record.completed_at_ms;
    if status.is_active() {
        status = ActivityStatus::Interrupted;
        completed_at_ms = completed_at_ms.or(Some(record.updated_at * 1000));
    }
    let tools = serde_json::from_str(&record.tools_json).unwrap_or_default();
    let progress = record
        .progress_json
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok());
    Some(ActivityInfo {
        id: record.id.clone(),
        provider: record.provider_id.clone(),
        kind,
        confidence: if record.confidence == "inferred" {
            ActivityConfidence::Inferred
        } else {
            ActivityConfidence::Reported
        },
        scope: record.scope.clone(),
        native_id: record.native_id.clone(),
        parent_id: record.parent_id.clone(),
        title: record.title.clone(),
        description: record.description.clone(),
        prompt: record.prompt.clone(),
        agent_type: record.agent_type.clone(),
        model: record.model.clone(),
        model_reported: record.model_reported,
        effort: None,
        status,
        started_at_ms: record.started_at_ms,
        completed_at_ms,
        progress,
        output: record.output.clone(),
        tools,
        error: record.error.clone(),
        exit_code: record.exit_code,
        url: record.url.clone(),
        port: record.port.and_then(|port| u16::try_from(port).ok()),
        pid: record.pid,
        cwd: record.cwd.clone(),
        command: record.command.clone(),
        resources: record
            .resources
            .lines()
            .map(str::to_string)
            .filter(|line| !line.is_empty())
            .collect(),
        can_stop: record.can_stop,
        stop_handle: record.stop_handle.clone(),
    })
}

/// Loads a conversation's persisted activities for its live session.
pub(super) fn load_activities(store: &SessionStore, conversation_id: &str) -> Vec<ActivityInfo> {
    let mut activities: Vec<ActivityInfo> = store
        .activities(conversation_id)
        .unwrap_or_default()
        .iter()
        .filter_map(activity_info_from_record)
        .collect();
    tidy_claude_tasks(&mut activities);
    activities
}

/// Older versions stored every command `claude` waited for as background work
/// next to its step, a subagent's own ones too, and named some by their id.
fn tidy_claude_tasks(activities: &mut Vec<ActivityInfo>) {
    let of_subagents: HashSet<String> = activities
        .iter()
        .flat_map(|activity| &activity.tools)
        .map(|tool| tool.id.clone())
        .collect();
    activities.retain_mut(|activity| {
        if activity.provider != HarnessKind::Claude.id() {
            return true;
        }
        if Some(&activity.title) == activity.native_id.as_ref()
            && let Some(description) = &activity.description
        {
            activity.title = description.clone();
        }
        let waited_for = activity.kind != ActivityKind::Subagent && activity.scope.is_none();
        let Some(step) = activity.parent_id.take_if(|_| waited_for) else {
            return true;
        };
        let of_subagent = of_subagents.contains(&step);
        activity.native_id = Some(step);
        !of_subagent
    });
}
