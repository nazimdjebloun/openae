//! Delegated sub-agents: hidden child chats a parent chat starts on another
//! provider, with their recipe, lifecycle, queue and display activities.

use agent::activity::{
    ActivityConfidence, ActivityInfo, ActivityKind, ActivityProgress, ActivityStatus,
    ActivityToolCall,
};
use agent::events::{HeldRequest, ModeAccess, ModelRef, TranscriptEntry};
use sessions::{DelegationRecord, DelegationState, NewDelegation};

use super::helpers::model_spec_from_ref;
use super::started::Draft;
use super::*;

/// How many delegated children one parent may have running at once.
pub(crate) const MOST_RUNNING: usize = 3;
/// How many running or queued children one parent may have in total.
pub(crate) const MOST_ACTIVE: usize = 8;
/// Prefix of a delegated run's display activity id.
pub(crate) const ACTIVITY_PREFIX: &str = "delegation:";

/// What the parent chat asked a child to do.
#[derive(Clone, Debug)]
pub(crate) struct DelegationRequest {
    pub(crate) agent: HarnessKind,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    pub(crate) access: Option<ModeAccess>,
    pub(crate) worktree: bool,
    pub(crate) title: String,
    pub(crate) task: String,
}

/// A started (or queued) delegated run, as the tool reports it.
#[derive(Clone, Debug)]
pub(crate) struct SpawnedDelegation {
    pub(crate) handle: String,
    pub(crate) child: String,
    pub(crate) title: String,
    pub(crate) provider: HarnessKind,
    pub(crate) model: Option<ModelRef>,
    pub(crate) effort: Option<String>,
    pub(crate) access: String,
    pub(crate) queued: bool,
    pub(crate) worktree: bool,
}

/// A parent's wait on other agents, for status and the clause in the row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaitMark {
    pub(crate) labels: Vec<String>,
    pub(crate) since_ms: i64,
}

/// Where a delegated run is right now, beyond its stored lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegationPhase {
    /// Waiting for a concurrency slot.
    Queued,
    /// Picked to run; the provider or worktree is getting ready.
    Starting,
    /// Working on its turn.
    Running,
    /// Holding for the user's permission or answer.
    WaitingUser,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl DelegationPhase {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Starting | Self::Running | Self::WaitingUser
        )
    }

    pub fn is_terminal(self) -> bool {
        !self.is_active()
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::WaitingUser => "Needs you",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Interrupted => "Interrupted",
        }
    }

    fn activity_status(self) -> ActivityStatus {
        match self {
            Self::Queued => ActivityStatus::Queued,
            Self::Starting => ActivityStatus::Starting,
            Self::Running => ActivityStatus::Running,
            Self::WaitingUser => ActivityStatus::Waiting,
            Self::Completed => ActivityStatus::Completed,
            Self::Failed => ActivityStatus::Failed,
            Self::Cancelled => ActivityStatus::Cancelled,
            Self::Interrupted => ActivityStatus::Interrupted,
        }
    }
}

/// One delegated run, with its live phase and pending request.
#[derive(Clone, Debug)]
pub struct DelegationRun {
    pub record: DelegationRecord,
    pub phase: DelegationPhase,
    /// The child's oldest pending permission or question, when it waits.
    pub held: Option<HeldRequest>,
    /// The child's newest live streaming text, for the summary line.
    pub streaming: String,
}

impl DelegationRun {
    pub fn provider(&self) -> Option<HarnessKind> {
        HarnessKind::from_id(&self.record.provider)
    }

    pub fn provider_label(&self) -> &str {
        match self.provider() {
            Some(kind) => kind.label(),
            None => &self.record.provider,
        }
    }

    pub fn label(&self) -> String {
        format!("{} · {}", self.provider_label(), self.record.title)
    }
}

/// Everything the parent's status, header, tray and sidebar need.
#[derive(Clone, Debug, Default)]
pub struct DelegationSummary {
    pub runs: Vec<DelegationRun>,
    pub active: usize,
    pub queued: usize,
    /// Children actively waiting for the user.
    pub needs_user: Option<DelegationRun>,
    /// What the parent is explicitly waiting on through a wait tool.
    pub wait: Option<WaitMark>,
    /// The oldest active child's start, Unix milliseconds.
    pub since_ms: Option<i64>,
}

impl DelegationSummary {
    pub fn has_active(&self) -> bool {
        self.active > 0
    }
}

pub(crate) fn access_word(access: ModeAccess) -> &'static str {
    match access {
        ModeAccess::ReadOnly => "read-only",
        ModeAccess::Ask => "ask",
        ModeAccess::Edits => "edits",
        ModeAccess::Auto => "auto",
        ModeAccess::Full => "full",
    }
}

fn access_from_word(word: &str) -> Option<ModeAccess> {
    Some(match word {
        "read-only" | "read_only" | "readonly" => ModeAccess::ReadOnly,
        "ask" => ModeAccess::Ask,
        "edits" | "edit" => ModeAccess::Edits,
        "auto" => ModeAccess::Auto,
        "full" => ModeAccess::Full,
        _ => return None,
    })
}

/// What the tools accept for `access`.
pub(crate) fn parse_access(word: &str) -> Result<ModeAccess, String> {
    access_from_word(word.trim().to_ascii_lowercase().as_str())
        .ok_or_else(|| "\"access\" is one of read-only, ask, edits, auto or full.".to_owned())
}

impl ChatStore {
    /// The delegation that owns hidden child `child`, if any.
    pub(crate) fn delegation_of_child(&self, child: &str) -> Option<DelegationRecord> {
        self.lists
            .delegations
            .iter()
            .find(|delegation| delegation.child_chat_id == child)
            .cloned()
    }

    /// Whether `id` is a delegated child conversation.
    pub(crate) fn is_delegated(&self, id: &str) -> bool {
        self.delegation_of_child(id).is_some()
    }

    /// Every delegation row of `parent`, oldest first.
    pub(crate) fn delegation_records(&self, parent: &str) -> Vec<DelegationRecord> {
        let mut records: Vec<DelegationRecord> = self
            .lists
            .delegations
            .iter()
            .filter(|delegation| delegation.parent_chat_id == parent)
            .cloned()
            .collect();
        records.sort_by_key(|delegation| delegation.position);
        records
    }

    /// One delegation of `parent`.
    pub(crate) fn delegation_by_handle(
        &self,
        parent: &str,
        handle: &str,
    ) -> Option<DelegationRecord> {
        self.lists.delegations.iter().find_map(|delegation| {
            (delegation.parent_chat_id == parent && delegation.handle == handle)
                .then(|| delegation.clone())
        })
    }

    /// The phase of `record`, from its stored state and the child's live one.
    pub fn delegation_phase(&self, record: &DelegationRecord) -> DelegationPhase {
        match record.state {
            DelegationState::Queued => DelegationPhase::Queued,
            DelegationState::Completed => DelegationPhase::Completed,
            DelegationState::Failed => DelegationPhase::Failed,
            DelegationState::Cancelled => DelegationPhase::Cancelled,
            DelegationState::Interrupted => DelegationPhase::Interrupted,
            DelegationState::Running => {
                let Some(live) = self.chats.live(&record.child_chat_id) else {
                    return DelegationPhase::Starting;
                };
                if !live.held.is_empty() {
                    return DelegationPhase::WaitingUser;
                }
                match live.execution.as_ref().map(|execution| execution.state) {
                    Some(ExecutionState::Queued) => DelegationPhase::Queued,
                    Some(ExecutionState::Running | ExecutionState::WaitingForInput) => {
                        DelegationPhase::Running
                    }
                    Some(ExecutionState::Completed) => DelegationPhase::Completed,
                    Some(ExecutionState::Failed) => DelegationPhase::Failed,
                    Some(ExecutionState::Interrupted) => DelegationPhase::Interrupted,
                    None => match live.status {
                        SessionLiveStatus::Running
                        | SessionLiveStatus::Retrying { .. }
                        | SessionLiveStatus::WaitingPermission(_)
                        | SessionLiveStatus::WaitingAnswer(_) => DelegationPhase::Running,
                        SessionLiveStatus::Idle => DelegationPhase::Starting,
                    },
                }
            }
        }
    }

    /// The run view of one record.
    pub fn delegation_run(&self, record: &DelegationRecord) -> DelegationRun {
        let live = self.chats.live(&record.child_chat_id);
        DelegationRun {
            record: record.clone(),
            phase: self.delegation_phase(record),
            held: live.and_then(|live| live.held.first().cloned()),
            streaming: live.map_or_else(String::new, |live| live.streaming_text.clone()),
        }
    }

    /// All runs of `parent`.
    pub fn delegation_runs(&self, parent: &str) -> Vec<DelegationRun> {
        self.delegation_records(parent)
            .iter()
            .map(|record| self.delegation_run(record))
            .collect()
    }

    /// What the parent's status, header and tray need to know.
    pub fn delegation_summary(&self, parent: &str) -> DelegationSummary {
        let runs = self.delegation_runs(parent);
        let active = runs.iter().filter(|run| run.phase.is_active()).count();
        let queued = runs
            .iter()
            .filter(|run| run.phase == DelegationPhase::Queued)
            .count();
        let needs_user = runs
            .iter()
            .find(|run| run.phase == DelegationPhase::WaitingUser)
            .cloned();
        let since_ms = runs
            .iter()
            .filter(|run| run.phase.is_active())
            .filter_map(|run| {
                run.record
                    .started_at
                    .or(Some(run.record.created_at))
                    .map(|at| at * 1000)
            })
            .min();
        DelegationSummary {
            runs,
            active,
            queued,
            needs_user,
            wait: self.delegation_waits.get(parent).cloned(),
            since_ms,
        }
    }

    /// On opening a project, delegated runs left active by an earlier
    /// process are marked interrupted. Never replay a task that may have
    /// side effects; the user can send a follow-up when they want it to go on.
    pub(crate) fn reconcile_delegations_on_open(&mut self) {
        let now = when::unix_now();
        let stale: Vec<DelegationRecord> = self
            .lists
            .delegations
            .iter()
            .filter(|delegation| delegation.state.is_active())
            .cloned()
            .collect();
        for mut record in stale {
            record.state = DelegationState::Interrupted;
            record.error = Some("openAE closed before this run finished.".to_owned());
            record.ended_at = Some(now);
            record.updated_at = now;
            let id = record.id.clone();
            self.db.write("close a delegated run left open", move |db| {
                db.set_delegation_state(
                    &id,
                    DelegationState::Interrupted,
                    Some("openAE closed before this run finished."),
                    now,
                )
                .map(drop)
            });
            if let Some(existing) = self
                .lists
                .delegations
                .iter_mut()
                .find(|delegation| delegation.id == record.id)
            {
                *existing = record;
            }
        }
    }

    /// Marks that `parent` is blocked in a wait tool on `labels`.
    pub(crate) fn begin_delegation_wait(&mut self, parent: &str, labels: Vec<String>) {
        self.delegation_waits.insert(
            parent.to_owned(),
            WaitMark {
                labels,
                since_ms: when::unix_now() * 1000,
            },
        );
        self.refresh_delegated_for(parent);
    }

    /// Clears `parent`'s wait mark.
    pub(crate) fn end_delegation_wait(&mut self, parent: &str) {
        if self.delegation_waits.remove(parent).is_some() {
            self.refresh_delegated_for(parent);
        }
    }

    /// A parent's wait labels, for an `agent_wait` call that only has handles.
    pub(crate) fn delegation_wait_labels(&self, parent: &str, handles: &[String]) -> Vec<String> {
        handles
            .iter()
            .filter_map(|handle| self.delegation_by_handle(parent, handle))
            .map(|record| self.delegation_run(&record).label())
            .collect()
    }

    /// The last assistant text of a hidden child, since its last user prompt.
    pub(crate) fn delegation_answer(&self, child: &str) -> String {
        let Some(live) = self.chats.live(child) else {
            return String::new();
        };
        let mut parts: Vec<&str> = Vec::new();
        for entry in live.entries.iter().rev() {
            match entry {
                TranscriptEntry::User { .. } => break,
                TranscriptEntry::AssistantText { text } => parts.push(text.as_str()),
                _ => {}
            }
        }
        parts.reverse();
        let mut answer = parts.join("\n\n");
        if !live.streaming_text.is_empty() {
            if !answer.is_empty() {
                answer.push_str("\n\n");
            }
            answer.push_str(&live.streaming_text);
        }
        answer
    }

    /// Builds the display activities that represent delegated runs inside
    /// the parent chat. They are synthetic views over the child's real
    /// conversation and are never persisted as provider activities.
    fn delegation_activities(&self, parent: &str) -> Vec<ActivityInfo> {
        self.delegation_runs(parent)
            .into_iter()
            .map(|run| self.delegation_activity(&run))
            .collect()
    }

    fn delegation_activity(&self, run: &DelegationRun) -> ActivityInfo {
        let record = &run.record;
        let provider = record.provider.clone();
        let mut info = ActivityInfo::new(
            format!("{ACTIVITY_PREFIX}{}", record.id),
            provider,
            ActivityKind::Subagent,
            record.title.clone(),
        );
        info.confidence = ActivityConfidence::Reported;
        info.native_id = Some(record.id.clone());
        info.prompt = Some(record.task.clone());
        info.agent_type = Some("Delegated".to_owned());
        info.model = record.model.as_ref().map(|model| {
            if model.name.trim().is_empty() {
                model.model_id.clone()
            } else {
                model.name.clone()
            }
        });
        info.model_reported = info.model.is_some();
        info.status = run.phase.activity_status();
        info.started_at_ms = Some(record.started_at.unwrap_or(record.created_at) * 1000);
        info.completed_at_ms = record.ended_at.map(|at| at * 1000);
        info.can_stop = run.phase.is_active();
        info.stop_handle = Some(record.id.clone());
        info.description = Some(format!(
            "Delegated by this chat · {} · effort {} · {}",
            info.model.as_deref().unwrap_or("provider default"),
            record.effort.as_deref().unwrap_or("default"),
            record.access.as_deref().unwrap_or("ask")
        ));

        if let Some(live) = self.chats.live(&record.child_chat_id) {
            info.output = self.delegation_answer(&record.child_chat_id);
            let active = run.phase.is_active();
            let tools: Vec<ActivityToolCall> = live
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    TranscriptEntry::Tool {
                        id,
                        name,
                        ok,
                        summary,
                    } => Some(ActivityToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        summary: summary.clone(),
                        status: match ok {
                            Some(true) => ActivityStatus::Completed,
                            Some(false) => ActivityStatus::Failed,
                            None if active => ActivityStatus::Running,
                            None => ActivityStatus::Stopped,
                        },
                    }),
                    _ => None,
                })
                .rev()
                .take(8)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            info.tools = tools;
            if run.phase == DelegationPhase::WaitingUser {
                let message = live
                    .held
                    .first()
                    .map(|held| match held {
                        HeldRequest::Permission(request) => request.title.clone(),
                        HeldRequest::Question(question) => question.title.clone(),
                    })
                    .unwrap_or_else(|| "Waiting for the user".to_owned());
                info.progress = Some(ActivityProgress {
                    current: None,
                    total: None,
                    fraction: None,
                    message: Some(message),
                    phase: Some("waiting for you".to_owned()),
                });
            }
            info.error = live.errors.last().map(|error| error.detail.clone());
        }
        if info.error.is_none() {
            info.error = record.error.clone();
        }
        info
    }

    /// Rebuilds the parent chat's delegated activities from its delegation
    /// rows and each child's live state.
    pub(crate) fn refresh_delegated_for(&mut self, parent: &str) {
        let activities = self.delegation_activities(parent);
        let summary = self.delegation_summary(parent);
        if let Some(live) = self.chats.live_mut(parent) {
            live.delegated = Arc::new(activities);
            live.delegation_waiting = summary.wait.is_some();
            live.delegation_needs_input = summary
                .needs_user
                .as_ref()
                .map(|run| matches!(run.held.as_ref(), Some(HeldRequest::Permission(_)) | None));
            let active = summary.active;
            live.delegation_queued = active > 0 && summary.queued == active;
        }
    }

    /// Rebuilds every loaded parent's delegated activities.
    pub(crate) fn refresh_all_delegated_views(&mut self) {
        let parents: Vec<String> = self
            .lists
            .delegations
            .iter()
            .map(|delegation| delegation.parent_chat_id.clone())
            .collect();
        for parent in parents {
            self.refresh_delegated_for(&parent);
        }
    }

    /// Replaces one delegation row in memory and updates its parent's view.
    fn store_delegation_record(&mut self, record: DelegationRecord) {
        if let Some(existing) = self
            .lists
            .delegations
            .iter_mut()
            .find(|delegation| delegation.id == record.id)
        {
            *existing = record.clone();
        } else {
            self.lists.delegations.push(record.clone());
        }
        self.refresh_delegated_for(&record.parent_chat_id);
    }

    fn set_delegation_record_state(
        &mut self,
        id: &str,
        state: DelegationState,
        error: Option<String>,
        now: i64,
    ) -> Option<DelegationRecord> {
        let index = self
            .lists
            .delegations
            .iter()
            .position(|delegation| delegation.id == id)?;
        let mut record = self.lists.delegations[index].clone();
        if record.state == state && record.error == error {
            return Some(record);
        }
        record.state = state;
        record.error = error.clone();
        record.updated_at = now;
        if state == DelegationState::Running {
            record.started_at.get_or_insert(now);
            record.ended_at = None;
        } else if state.is_terminal() {
            record.ended_at = Some(now);
        }
        let parent = record.parent_chat_id.clone();
        self.lists.delegations[index] = record.clone();
        let (record_id, error) = (record.id.clone(), error);
        self.db
            .write("store the delegated sub-agent state", move |db| {
                db.set_delegation_state(&record_id, state, error.as_deref(), now)
            });
        self.refresh_delegated_for(&parent);
        Some(record)
    }

    /// Called before a chat is archived, trashed or loses its folder: its
    /// active children stop too.
    pub(crate) fn cancel_delegations_of(&mut self, parent: &str, cx: &mut Context<Self>) {
        let records: Vec<DelegationRecord> = self
            .delegation_records(parent)
            .into_iter()
            .filter(|record| self.delegation_phase(record).is_active())
            .collect();
        for record in records {
            self.cancel_delegation_record(&record, cx);
        }
        self.end_delegation_wait(parent);
    }

    fn cancel_delegation_record(&mut self, record: &DelegationRecord, cx: &mut Context<Self>) {
        let now = when::unix_now();
        let phase = self.delegation_phase(record);
        if phase == DelegationPhase::Queued || phase == DelegationPhase::Starting {
            self.set_delegation_record_state(&record.id, DelegationState::Cancelled, None, now);
            return;
        }
        if phase.is_active() {
            self.set_delegation_record_state(&record.id, DelegationState::Cancelled, None, now);
            if self.turn_active(&record.child_chat_id) {
                self.interrupt(&record.child_chat_id, cx);
            }
        }
    }

    /// Cancels the child `handle` of `parent`.
    pub(crate) fn cancel_delegation(
        &mut self,
        parent: &str,
        handle: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let record = self
            .delegation_by_handle(parent, handle)
            .ok_or_else(|| format!("This chat has no delegated sub-agent called {handle}."))?;
        if self.delegation_phase(&record).is_terminal() {
            return Err(format!("{handle} has already finished."));
        }
        self.cancel_delegation_record(&record, cx);
        self.changed(cx);
        Ok(())
    }

    /// Finds a delegation by its internal id, for activity Stop.
    pub(crate) fn delegation_record_by_id(&self, id: &str) -> Option<DelegationRecord> {
        self.lists
            .delegations
            .iter()
            .find(|delegation| delegation.id == id)
            .cloned()
    }

    /// Syncs a delegated child after an event or a finished turn. Also
    /// starts the next queued child when a slot frees.
    pub(crate) fn sync_delegation_for_child(&mut self, child: &str, cx: &mut Context<Self>) {
        let Some(record) = self.delegation_of_child(child) else {
            return;
        };
        if record.state != DelegationState::Running {
            return;
        }
        let phase = self.delegation_phase(&record);
        if phase.is_terminal() {
            let state = match phase {
                DelegationPhase::Completed => DelegationState::Completed,
                DelegationPhase::Failed => DelegationState::Failed,
                DelegationPhase::Interrupted => DelegationState::Interrupted,
                DelegationPhase::Cancelled => DelegationState::Cancelled,
                _ => DelegationState::Completed,
            };
            let now = when::unix_now();
            let error = if state == DelegationState::Failed {
                self.chats
                    .live(child)
                    .and_then(|live| live.errors.last().map(|error| error.detail.clone()))
            } else {
                None
            };
            self.set_delegation_record_state(&record.id, state, error, now);
            self.changed(cx);
            self.pump_delegations(&record.parent_chat_id, cx);
        } else {
            self.refresh_delegated_for(&record.parent_chat_id);
        }
    }

    /// Starts queued children of `parent` while there is a free slot.
    pub(crate) fn pump_delegations(&mut self, parent: &str, cx: &mut Context<Self>) {
        loop {
            let records = self.delegation_records(parent);
            let running = records
                .iter()
                .filter(|record| {
                    let phase = self.delegation_phase(record);
                    matches!(
                        phase,
                        DelegationPhase::Starting
                            | DelegationPhase::Running
                            | DelegationPhase::WaitingUser
                    )
                })
                .count();
            if running >= MOST_RUNNING {
                break;
            }
            let Some(next) = records
                .iter()
                .find(|record| self.delegation_phase(record) == DelegationPhase::Queued)
                .cloned()
            else {
                break;
            };
            let now = when::unix_now();
            let Some(record) =
                self.set_delegation_record_state(&next.id, DelegationState::Running, None, now)
            else {
                break;
            };
            let signed = self.signed_by(parent, &self.root, &record.task);
            if !self.send(&record.child_chat_id, signed, cx) {
                self.set_delegation_record_state(
                    &record.id,
                    DelegationState::Failed,
                    Some("The task could not be sent to the child.".to_owned()),
                    when::unix_now(),
                );
                self.refresh_delegated_for(parent);
                continue;
            }
            self.refresh_delegated_for(parent);
            self.changed(cx);
        }
    }

    /// A compact catalogue of enabled providers, models and effort levels,
    /// for the parent to choose from without opening a picker.
    pub fn agent_options_text(&self) -> String {
        let mut lines = Vec::new();
        for kind in HarnessKind::ALL {
            if self.provider_unavailable(kind).is_some() {
                continue;
            }
            let Some(catalog) = self.providers[kind].catalog.as_ref() else {
                lines.push(format!(
                    "{}: available (its models are not read yet)",
                    kind.label()
                ));
                continue;
            };
            let default = catalog
                .default_model
                .as_ref()
                .map(|model| model.model_id.as_str())
                .unwrap_or("provider default");
            let models: Vec<String> = catalog
                .models
                .iter()
                .map(|model| {
                    let name = model.name.trim();
                    let mut words = if name.is_empty() {
                        model.model_id.clone()
                    } else {
                        format!("{} ({})", model.model_id, name)
                    };
                    if let Some(efforts) = catalog.efforts_for(model) {
                        words.push_str(&format!(
                            " [effort: {}{}]",
                            efforts.levels.join(", "),
                            efforts
                                .default
                                .as_ref()
                                .map(|default| format!("; default {default}"))
                                .unwrap_or_default()
                        ));
                    }
                    words
                })
                .collect();
            lines.push(format!(
                "{}: default model {default}; models: {}",
                kind.label(),
                if models.is_empty() {
                    "none reported".to_owned()
                } else {
                    models.join("; ")
                }
            ));
        }
        if lines.is_empty() {
            "No other provider is switched on.".to_owned()
        } else {
            lines.join("\n")
        }
    }

    /// Sends a follow-up message to an idle delegated child, keeping its
    /// session, model and context. Returns when the message has gone out.
    pub(crate) fn message_delegation(
        &mut self,
        parent: &str,
        handle: &str,
        message: &str,
        cx: &mut Context<Self>,
    ) -> smol::channel::Receiver<Result<DelegationRecord, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let Some(record) = self.delegation_by_handle(parent, handle) else {
            let _ = tx.try_send(Err(format!(
                "This chat has no delegated sub-agent called {handle}."
            )));
            return rx;
        };
        let phase = self.delegation_phase(&record);
        if matches!(
            phase,
            DelegationPhase::Queued
                | DelegationPhase::Starting
                | DelegationPhase::Running
                | DelegationPhase::WaitingUser
        ) {
            let _ = tx.try_send(Err(format!(
                "{handle} is still working. Wait for it to finish before sending another message."
            )));
            return rx;
        }
        let signed = self.signed_by(parent, &self.root, message);
        let child = record.child_chat_id.clone();
        let load_id = child.clone();
        let record_id = record.id.clone();
        let kind = HarnessKind::from_id(&record.provider);
        let parent = parent.to_owned();
        self.when_loaded(
            &load_id,
            move |this, there, cx| {
                if !there {
                    let _ = tx.try_send(Err("That delegated sub-agent is gone.".to_owned()));
                    return;
                }
                let Some(kind) = kind else {
                    let _ = tx.try_send(Err("Its provider is not known.".to_owned()));
                    return;
                };
                let connected = this.connected(kind, cx);
                cx.spawn(async move |this, cx| {
                    let result = match connected.recv().await {
                        Ok(Ok(_)) => this
                            .update(cx, |this, cx| {
                                if !this.send(&child, signed, cx) {
                                    return Err("The message could not be sent to it.".to_owned());
                                }
                                let now = when::unix_now();
                                this.set_delegation_record_state(
                                    &record_id,
                                    DelegationState::Running,
                                    None,
                                    now,
                                );
                                this.changed(cx);
                                this.delegation_records(&parent)
                                    .into_iter()
                                    .find(|record| record.id == record_id)
                                    .ok_or_else(|| "The delegated run is gone.".to_owned())
                            })
                            .unwrap_or_else(|_| Err("The chat's project was closed.".to_owned())),
                        Ok(Err(why)) => Err(why),
                        Err(_) => Err("Its provider could not be started.".to_owned()),
                    };
                    let _ = tx.try_send(result);
                })
                .detach();
            },
            cx,
        );
        rx
    }

    /// Resolves the recipe for a delegated child and starts it, or queues it
    /// when the parent already has enough running.
    pub(crate) fn delegate(
        &mut self,
        parent: &str,
        request: DelegationRequest,
        cx: &mut Context<Self>,
    ) -> Result<SpawnedDelegation, String> {
        if self.is_delegated(parent) {
            return Err("A delegated sub-agent cannot start another sub-agent.".to_owned());
        }
        if self
            .started
            .iter()
            .any(|started| started.conversation == parent)
        {
            return Err(
                "This chat was started by another agent, so it can't start sub-agents itself."
                    .to_owned(),
            );
        }
        let parent_kind = self.harness_of_conversation(parent);
        if parent_kind == request.agent {
            return Err(format!(
                "This chat already runs on {}. Use its own sub-agents, or choose another provider.",
                parent_kind.label()
            ));
        }
        if let Some(why) = self.provider_unavailable(request.agent) {
            return Err(why);
        }
        let records = self.delegation_records(parent);
        let active = records
            .iter()
            .filter(|record| self.delegation_phase(record).is_active())
            .count();
        if active >= MOST_ACTIVE {
            return Err(format!(
                "This chat already has {MOST_ACTIVE} delegated sub-agents running or queued. \
                 Wait for one or stop one first."
            ));
        }
        let catalog = self.providers[request.agent]
            .catalog
            .clone()
            .ok_or_else(|| {
                format!(
                    "{} hasn't said which models and permission modes it offers yet.",
                    request.agent.label()
                )
            })?;

        // Model and effort: use exactly what the user gave, or the provider's
        // defaults. Never open a chooser or ask again.
        let model = match request
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            Some(wanted) => {
                let matches: Vec<ModelRef> = catalog
                    .models
                    .iter()
                    .filter(|model| {
                        model.model_id.eq_ignore_ascii_case(wanted)
                            || model.name.eq_ignore_ascii_case(wanted)
                    })
                    .cloned()
                    .collect();
                match matches.as_slice() {
                    [only] => Some(only.clone()),
                    [] => {
                        let choices = catalog
                            .models
                            .iter()
                            .map(|model| {
                                if model.name.trim().is_empty() {
                                    model.model_id.clone()
                                } else {
                                    format!("{} ({})", model.model_id, model.name)
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        return Err(format!(
                            "{} has no model called \"{wanted}\". Its models are: {choices}.",
                            request.agent.label()
                        ));
                    }
                    _ => {
                        return Err(format!(
                            "\"{wanted}\" names more than one {} model. Use the model id.",
                            request.agent.label()
                        ));
                    }
                }
            }
            None => catalog
                .default_model
                .clone()
                .or_else(|| self.preferred_model(request.agent)),
        };
        let effort = match request
            .effort
            .as_deref()
            .map(str::trim)
            .filter(|effort| !effort.is_empty())
        {
            Some(wanted) => {
                let Some(model) = &model else {
                    return Err(format!(
                        "Name a {} model when choosing a reasoning effort.",
                        request.agent.label()
                    ));
                };
                let Some(efforts) = catalog.efforts_for(model) else {
                    return Err(format!(
                        "{} {} has no reasoning effort levels.",
                        request.agent.label(),
                        model.name
                    ));
                };
                let level = efforts
                    .levels
                    .iter()
                    .find(|level| level.eq_ignore_ascii_case(wanted))
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "{} {} has no effort called \"{wanted}\". Its levels are: {}.",
                            request.agent.label(),
                            model.name,
                            efforts.levels.join(", ")
                        )
                    })?;
                Some(level)
            }
            None => {
                let level = model
                    .as_ref()
                    .and_then(|model| catalog.efforts_for(model))
                    .and_then(|efforts| efforts.default.clone());
                level
            }
        };

        // Access: never more than the parent has now. Tightening only.
        let parent_access = if self.allows_all(parent) {
            ModeAccess::Full
        } else {
            self.picked_access(parent).unwrap_or(ModeAccess::Ask)
        };
        let wanted_access = request.access.unwrap_or(parent_access);
        if wanted_access > parent_access {
            return Err(format!(
                "{} would be allowed more than this chat is. It can use at most {}.",
                request.agent.label(),
                access_word(parent_access)
            ));
        }
        let mode = catalog
            .mode_for_access(Some(wanted_access))
            .ok_or_else(|| {
                format!(
                    "{} has no mode that allows at most {} with full access.",
                    request.agent.label(),
                    access_word(wanted_access)
                )
            })?
            .clone();
        let permission = if catalog.permissions.is_empty() {
            None
        } else {
            Some(
                catalog
                    .permission_for_access(Some(wanted_access))
                    .ok_or_else(|| {
                        format!(
                            "{} has no permission mode that allows at most {}.",
                            request.agent.label(),
                            access_word(wanted_access)
                        )
                    })?
                    .clone(),
            )
        };
        let allowed = if let Some(allows) = mode.access {
            allows <= parent_access
        } else if let Some(permission) = &permission {
            permission
                .access
                .is_some_and(|allows| allows <= parent_access)
        } else {
            parent_access == ModeAccess::Full
        };
        if !allowed {
            return Err(format!(
                "{} would be allowed more than this chat is, so it can't be started from here.",
                request.agent.label()
            ));
        }
        let effective_access = mode
            .access
            .or_else(|| permission.as_ref().and_then(|permission| permission.access))
            .unwrap_or(wanted_access);
        let effective_access = effective_access.min(parent_access);

        if request.worktree && !self.can_have_worktrees() {
            return Err(
                "The project's folder is no Git repo, so it can't have worktrees.".to_owned(),
            );
        }
        let (checkout, folder) = self
            .row(parent)
            .map(|row| (row.record.checkout_id, row.record.folder.clone()))
            .or_else(|| {
                self.chats
                    .live(parent)
                    .map(|live| (0, live.folder.to_string_lossy().into_owned()))
            })
            .ok_or_else(|| "The parent chat couldn't be found.".to_owned())?;

        let position = records
            .iter()
            .map(|record| record.position)
            .max()
            .unwrap_or(0)
            + 1;
        let handle = format!("d{position}");
        let id = format!("dg-{}", self.db.new_id());
        let now = when::unix_now();
        let parent_turn = self
            .chats
            .live(parent)
            .and_then(|live| live.execution.as_ref())
            .map(|execution| execution.id)
            .or_else(|| {
                self.row(parent)
                    .and_then(|row| row.execution.as_ref())
                    .map(|e| e.id)
            });
        let queued = records
            .iter()
            .filter(|record| {
                matches!(
                    self.delegation_phase(record),
                    DelegationPhase::Starting
                        | DelegationPhase::Running
                        | DelegationPhase::WaitingUser
                )
            })
            .count()
            >= MOST_RUNNING;
        let state = if queued {
            DelegationState::Queued
        } else {
            DelegationState::Running
        };

        let place = (checkout != 0).then(|| (checkout, PathBuf::from(&folder)));
        let child = self.make_draft(
            Draft {
                kind: request.agent,
                title: request.title.clone(),
                model: model.clone(),
                effort: effort.clone(),
                mode: Some(mode.id.clone()),
                permission: permission.as_ref().map(|permission| permission.id.clone()),
                place,
                delegated: true,
            },
            cx,
        );
        self.chats.entry(&child).new_worktree = request.worktree;
        self.rename_conversation(&child, &request.title, cx);

        let new = NewDelegation {
            id: id.clone(),
            parent_chat_id: parent.to_owned(),
            child_chat_id: child.clone(),
            handle: handle.clone(),
            position,
            parent_turn_id: parent_turn,
            title: request.title.clone(),
            state,
            provider: request.agent.id().to_owned(),
            model: model.as_ref().map(model_spec_from_ref),
            effort: effort.clone(),
            access: Some(access_word(effective_access).to_owned()),
            worktree: request.worktree,
            task: request.task.clone(),
            created_at: now,
        };
        let record = DelegationRecord {
            id,
            parent_chat_id: parent.to_owned(),
            child_chat_id: child.clone(),
            handle: handle.clone(),
            position,
            parent_turn_id: parent_turn,
            title: request.title.clone(),
            state,
            provider: request.agent.id().to_owned(),
            model: new.model.clone(),
            effort: effort.clone(),
            access: new.access.clone(),
            worktree: request.worktree,
            task: request.task.clone(),
            error: None,
            created_at: now,
            started_at: (state == DelegationState::Running).then_some(now),
            ended_at: None,
            updated_at: now,
        };
        let new_for_db = new.clone();
        self.db.write("store a delegated sub-agent", move |db| {
            db.create_delegation(&new_for_db).map(drop)
        });
        self.lists.delegations.push(record);
        self.refresh_delegated_for(parent);
        self.reload_lists(cx);

        if !queued {
            let signed = self.signed_by(parent, &self.root, &request.task);
            if !self.send(&child, signed, cx) {
                self.set_delegation_record_state(
                    &new.id,
                    DelegationState::Failed,
                    Some("The task could not be sent to the child.".to_owned()),
                    when::unix_now(),
                );
                return Err("The child was created, but its task couldn't be sent.".to_owned());
            }
        }
        self.changed(cx);
        Ok(SpawnedDelegation {
            handle,
            child,
            title: request.title,
            provider: request.agent,
            model,
            effort,
            access: access_word(effective_access).to_owned(),
            queued,
            worktree: request.worktree,
        })
    }
}
