//! Maps OpenCode's event stream onto the universal agent events.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::BufRead;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use host::steps::COMPACTION;
use parking_lot::Mutex;
use serde_json::Value;

use super::data::{
    code_call, content_summary, input_summary, input_words, is_subagent, left_running, own_call,
    step_result, usage, work_of,
};
use super::wire::{num_of, text_field, text_of};
use crate::activity::{
    ActivityInfo, ActivityKind, ActivityProgress, ActivityStatus, ActivityToolCall,
    infer_dev_server,
};
use crate::events::{
    AgentError, AgentEvent, ErrorCategory, PermissionRequest, Question, QuestionField,
    SessionLiveStatus, SessionRef, SessionUpdate, TranscriptEntry, TranscriptItem, TurnOutcome,
    classify_error,
};

/// How long to wait before each try to reopen a dropped event stream.
/// After the last one the connection counts as lost.
pub(super) const RECONNECT_DELAYS: [Duration; 5] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];

/// What the event stream learns that calls need too.
#[derive(Default)]
pub(super) struct Lineage {
    /// Child (subagent) session id -> parent session id, learned from
    /// session announcements and subagent jobs, so a child session's
    /// events become its activity under the parent conversation.
    pub(super) parents: HashMap<String, String>,
    /// Held request id -> the session that asked, which for a subagent is
    /// not the conversation it is shown in.
    pub(super) askers: HashMap<String, String>,
    /// Job id -> the tool call that started it. Jobs don't say, the calls do.
    steps: HashMap<String, Step>,
    /// Jobs of subagents that were running when their conversation was
    /// attached. They are shown in it, so it has to hear how they end.
    adopted: HashSet<String>,
}

/// A tool call that started a job.
struct Step {
    call: String,
    /// The job is more than the call: a subagent, or a command in the
    /// background.
    goes_on: bool,
}

impl Lineage {
    /// The conversation `session` belongs to: itself, or the one at the top
    /// of its chain of parents.
    pub(super) fn root<'a>(&'a self, session: &'a str) -> &'a str {
        let mut current = session;
        for _ in 0..16 {
            match self.parents.get(current) {
                Some(parent) => current = parent,
                None => break,
            }
        }
        current
    }

    fn learn(&mut self, event: &Value) {
        register_child(event, &mut self.parents);
        self.learn_step(event);
        let data = event.get("data");
        let asked = match text_of(event.get("type")) {
            Some("permission.asked") => text_field(data, "id"),
            Some("form.created") => text_field(data.and_then(|data| data.get("form")), "id"),
            Some("permission.replied" | "form.replied" | "form.cancelled") => {
                if let Some(id) = answered(data) {
                    self.askers.remove(id);
                }
                None
            }
            _ => None,
        };
        if let (Some(id), Some(session)) = (asked, event_session_id(event)) {
            self.askers.insert(id.to_string(), session.to_string());
        }
    }
}

impl Lineage {
    /// Learns which tool call started which job. A call names its job before
    /// the job is first reported.
    fn learn_step(&mut self, event: &Value) {
        let data = event.get("data");
        match text_of(event.get("type")) {
            Some("session.tool.progress" | "session.tool.success") => {
                let metadata = data.and_then(|data| data.get("metadata"));
                if let (Some(call), Some(job)) = (text_field(data, "id"), work_of(metadata)) {
                    let ended = text_of(event.get("type")) == Some("session.tool.success");
                    let goes_on = is_subagent(metadata) || (ended && left_running(metadata));
                    self.add_step(job, call, goes_on);
                }
            }
            // OpenCode speaks of a command only once it is over, unless it
            // was moved to the background.
            Some("experimental.job.updated") => {
                let info = data.and_then(|data| data.get("info"));
                if text_field(info, "status") == Some("running")
                    && let Some(step) =
                        text_field(info, "id").and_then(|job| self.steps.get_mut(job))
                {
                    step.goes_on = true;
                }
            }
            _ => {}
        }
    }

    fn add_step(&mut self, job: &str, call: &str, goes_on: bool) {
        let step = self.steps.entry(job.to_string()).or_insert_with(|| Step {
            call: call.to_string(),
            goes_on,
        });
        step.goes_on |= goes_on;
    }

    /// The same from a session's history, for what was started while nobody
    /// listened.
    pub(super) fn learn_history(&mut self, items: &[TranscriptItem]) {
        for item in items {
            if let TranscriptEntry::Tool { id, .. } = &item.entry
                && let Some(work) = &item.work
                && let Some(job) = &work.native_id
            {
                self.add_step(job, id, work.goes_on);
            }
        }
    }

    /// Learns from a job that runs as `conversation` is attached whose it is.
    pub(super) fn learn_job(&mut self, info: &Value, conversation: &str) {
        let Some(session) = text_of(info.get("sessionID")) else {
            return;
        };
        if session != conversation {
            // Any subagents in between are not told.
            self.parents
                .entry(session.to_string())
                .or_insert_with(|| conversation.to_string());
            if let Some(job) = text_of(info.get("id")) {
                self.adopted.insert(job.to_string());
            }
        }
        if let Some(child) = text_of(info.get("childSessionID")) {
            self.parents.insert(child.to_string(), session.to_string());
        }
    }

    /// The update for an adopted job, under the conversation that shows it.
    fn adopted_job(&self, event: &Value) -> Option<SessionUpdate> {
        if text_of(event.get("type")) != Some("experimental.job.updated") {
            return None;
        }
        let info = event.pointer("/data/info")?;
        if !self.adopted.contains(text_of(info.get("id"))?) {
            return None;
        }
        Some(SessionUpdate {
            session: SessionRef {
                provider_session_id: self.root(text_of(info.get("sessionID"))?).to_string(),
            },
            event: AgentEvent::ActivityUpdated(job_activity(info)?),
        })
    }

    /// Ties a job to the tool call that started it, or makes the two one when
    /// the job is no more than the call.
    pub(super) fn place(&self, activity: &mut ActivityInfo) {
        let step = activity
            .native_id
            .as_deref()
            .and_then(|job| self.steps.get(job));
        match step {
            Some(step) if step.goes_on => activity.parent_id = Some(step.call.clone()),
            Some(step) => activity.native_id = Some(step.call.clone()),
            None => {}
        }
    }
}

/// Everything the event stream's thread works with.
pub(super) struct EventStream {
    pub(super) base: String,
    pub(super) http: ureq::Agent,
    pub(super) auth: Option<String>,
    pub(super) tx: crossbeam_channel::Sender<SessionUpdate>,
    pub(super) subscribed: Arc<Mutex<BTreeSet<String>>>,
    pub(super) lineage: Arc<Mutex<Lineage>>,
    pub(super) stop: Arc<AtomicBool>,
}

impl EventStream {
    /// Reads the SSE stream and forwards this harness's sessions' updates
    /// until the harness goes away, reopening the stream when it drops.
    pub(super) fn run(self) {
        let mut failures = 0;
        let mut dropped = false;
        loop {
            let error = match self.open() {
                Ok(reader) => {
                    if dropped {
                        self.tell(AgentEvent::StreamResumed);
                    }
                    if self.forward(reader) {
                        failures = 0;
                    }
                    "the stream closed".to_string()
                }
                Err(error) => error,
            };
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            dropped = true;
            let Some(delay) = RECONNECT_DELAYS.get(failures) else {
                let text = format!("OpenCode stopped answering: {error}");
                host::log::warn("opencode", &text);
                self.tell(AgentEvent::SessionLost(AgentError::new(
                    ErrorCategory::Connection,
                    text,
                )));
                return;
            };
            failures += 1;
            if !self.pause(*delay) {
                return;
            }
        }
    }

    fn open(&self) -> Result<impl BufRead + use<>, String> {
        let mut request = self
            .http
            .get(format!("{}/api/event", self.base))
            // The stream stays open for as long as openAE runs.
            .config()
            .timeout_global(None)
            .build()
            .header("Accept", "text/event-stream");
        if let Some(auth) = &self.auth {
            request = request.header("Authorization", auth);
        }
        let response = request.call().map_err(|error| error.to_string())?;
        let status = response.status().as_u16();
        if status >= 400 {
            return Err(format!("HTTP {status}"));
        }
        Ok(std::io::BufReader::new(response.into_body().into_reader()))
    }

    /// Forwards events until the stream ends. True when it carried any.
    fn forward(&self, mut reader: impl BufRead) -> bool {
        let mut heard = false;
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return heard,
                Ok(_) => {}
            }
            if self.stop.load(Ordering::Relaxed) {
                return heard;
            }
            let Some(event) = parse_sse_line(&line) else {
                continue;
            };
            heard = true;
            let updates = {
                let mut lineage = self.lineage.lock();
                lineage.learn(&event);
                let subscribed = self.subscribed.lock();
                let mut updates = map_stream_event(&event, &subscribed, &lineage.parents);
                if updates.is_empty() {
                    updates.extend(lineage.adopted_job(&event));
                }
                for update in &mut updates {
                    if let AgentEvent::ActivityUpdated(activity) = &mut update.event {
                        lineage.place(activity);
                    }
                }
                updates
            };
            for update in updates {
                let _ = self.tx.send(update);
            }
        }
    }

    /// Waits, in short steps so closing openAE never waits with it. False when
    /// the harness went away meanwhile.
    fn pause(&self, delay: Duration) -> bool {
        const STEP: Duration = Duration::from_millis(100);
        let mut waited = Duration::ZERO;
        while waited < delay {
            if self.stop.load(Ordering::Relaxed) {
                return false;
            }
            std::thread::sleep(STEP);
            waited += STEP;
        }
        true
    }

    fn tell(&self, event: AgentEvent) {
        let _ = self.tx.send(SessionUpdate {
            session: SessionRef {
                provider_session_id: String::new(),
            },
            event,
        });
    }
}

/// Parses one Server-Sent-Events line into the event JSON it carries.
/// OpenCode sends each event as a single `data: {json}` line; the SSE
/// separators (`retry:`, empty lines) parse to `None`.
pub fn parse_sse_line(line: &str) -> Option<Value> {
    let payload = line.strip_prefix("data:")?.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return None;
    }
    serde_json::from_str(payload).ok()
}

/// The held request an event says was answered. Permissions name it
/// differently from forms.
fn answered(data: Option<&Value>) -> Option<&str> {
    text_field(data, "requestID").or_else(|| text_field(data, "id"))
}

/// The session an event belongs to, when the wire says so. Form events
/// carry it one level down, inside the form.
fn event_session_id(event: &Value) -> Option<&str> {
    let data = event.get("data")?;
    data.get("sessionID").and_then(Value::as_str).or_else(|| {
        data.get("form")
            .and_then(|form| form.get("sessionID"))
            .and_then(Value::as_str)
    })
}

/// Maps one wire event onto one tagged update. Events openAE does not use
/// (and a newer OpenCode's new types) map to `None`, degrading to
/// missing features instead of breaking the stream.
pub fn map_update(event: &Value) -> Option<SessionUpdate> {
    let session = event_session_id(event)?;
    let event = map_event(event)?;
    Some(SessionUpdate {
        session: SessionRef {
            provider_session_id: session.to_string(),
        },
        event,
    })
}

/// The stable universal id of an OpenCode subagent activity, keyed by
/// its child session id so job updates and child-session events merge.
pub fn subagent_activity_id(child_session_id: &str) -> String {
    format!("opencode:sub:{child_session_id}")
}

/// Maps one stream event onto zero or more updates for the harness's
/// subscribed sessions: main-session events as before, job and shell
/// events as activities, and child-session events as the subagent's
/// activity output/tools (never into the main transcript).
pub fn map_stream_event(
    event: &Value,
    subscribed: &BTreeSet<String>,
    child_parents: &HashMap<String, String>,
) -> Vec<SessionUpdate> {
    let kind = text_of(event.get("type")).unwrap_or_default();
    let data = event.get("data");
    // Job lifecycle: the authoritative activity feed for subagent and
    // shell jobs under their parent session.
    if kind == "experimental.job.updated"
        && let Some(info) = data.and_then(|data| data.get("info"))
        && let Some(session_id) = text_of(info.get("sessionID"))
        && subscribed.contains(session_id)
        && let Some(activity) = job_activity(info)
    {
        return vec![SessionUpdate {
            session: SessionRef {
                provider_session_id: session_id.to_string(),
            },
            event: AgentEvent::ActivityUpdated(activity),
        }];
    }
    // Shell lifecycle on a session (`session.shell.started/ended` carry
    // the session and the shell info).
    if matches!(kind, "session.shell.started" | "session.shell.ended")
        && let Some(session_id) = event_session_id(event).map(str::to_string)
        && subscribed.contains(&session_id)
        && let Some(activity) = shell_activity(data.and_then(|data| data.get("shell")))
    {
        return vec![SessionUpdate {
            session: SessionRef {
                provider_session_id: session_id,
            },
            event: AgentEvent::ActivityUpdated(activity),
        }];
    }
    let Some(session_id) = event_session_id(event).map(str::to_string) else {
        return Vec::new();
    };
    if subscribed.contains(&session_id) {
        return map_update(event).into_iter().collect();
    }
    // A child session's events feed its subagent activity instead.
    let mut parent = child_parents.get(&session_id);
    // Past the first parent only for a subagent's own subagent.
    for _ in 0..16 {
        match parent {
            Some(id) if !subscribed.contains(id) => parent = child_parents.get(id),
            _ => break,
        }
    }
    if let Some(parent) = parent
        && subscribed.contains(parent)
    {
        return child_session_updates(event, parent, &subagent_activity_id(&session_id));
    }
    Vec::new()
}

/// Converts one child-session event into subagent activity events:
/// reply text becomes output, tool events become the subagent's tool
/// calls, and reasoning/turn lifecycle stay out of the parent chat.
fn child_session_updates(
    event: &Value,
    parent_session_id: &str,
    activity_id: &str,
) -> Vec<SessionUpdate> {
    let session = SessionRef {
        provider_session_id: parent_session_id.to_string(),
    };
    let wrap = |event: AgentEvent| SessionUpdate {
        session: session.clone(),
        event,
    };
    match map_event(event) {
        Some(AgentEvent::TextDelta { delta }) if !delta.is_empty() => {
            vec![wrap(AgentEvent::ActivityOutput {
                id: activity_id.to_string(),
                text: delta,
            })]
        }
        Some(AgentEvent::ToolStarted { id, title, summary }) => {
            vec![wrap(AgentEvent::ActivityTool {
                activity_id: activity_id.to_string(),
                tool: ActivityToolCall {
                    id,
                    name: title.unwrap_or_else(|| "tool".to_string()),
                    summary,
                    status: ActivityStatus::Running,
                },
            })]
        }
        Some(AgentEvent::ToolProgress { id, summary }) => {
            vec![wrap(AgentEvent::ActivityTool {
                activity_id: activity_id.to_string(),
                tool: ActivityToolCall {
                    id,
                    name: String::new(),
                    summary,
                    status: ActivityStatus::Running,
                },
            })]
        }
        Some(AgentEvent::ToolCompleted { id, ok, summary }) => {
            vec![wrap(AgentEvent::ActivityTool {
                activity_id: activity_id.to_string(),
                tool: ActivityToolCall {
                    id,
                    name: String::new(),
                    summary: crate::images::words_only(summary),
                    status: if ok {
                        ActivityStatus::Completed
                    } else {
                        ActivityStatus::Failed
                    },
                },
            })]
        }
        // The subagent waits on the user like the conversation itself
        // would, so what it asks belongs in front of them.
        Some(
            event @ (AgentEvent::PermissionAsked(_)
            | AgentEvent::PermissionSettled { .. }
            | AgentEvent::QuestionAsked(_)
            | AgentEvent::QuestionSettled { .. }),
        ) => vec![wrap(event)],
        _ => Vec::new(),
    }
}

/// Learns child -> parent session links from session announcements and
/// subagent jobs in one stream event.
fn register_child(event: &Value, child_parents: &mut HashMap<String, String>) {
    let data = event.get("data");
    // A session object carrying its own id and parentID.
    if let Some(session) = data.and_then(|data| data.get("session"))
        && let (Some(id), Some(parent)) =
            (text_of(session.get("id")), text_of(session.get("parentID")))
        && !id.is_empty()
        && !parent.is_empty()
    {
        child_parents.insert(id.to_string(), parent.to_string());
        return;
    }
    // A subagent job names its child session and parent session.
    if let Some(info) = data.and_then(|data| data.get("info"))
        && let (Some(child), Some(parent)) = (
            text_of(info.get("childSessionID")),
            text_of(info.get("sessionID")),
        )
        && !child.is_empty()
        && !parent.is_empty()
    {
        child_parents.insert(child.to_string(), parent.to_string());
    }
}

/// Parses a `Job.Progress` object; every field stays optional and a
/// `progress` with no `total` reads as a fraction, per the schema.
fn job_progress(value: Option<&Value>) -> Option<ActivityProgress> {
    let progress = value?;
    let total = progress.get("total").and_then(Value::as_f64);
    let reported = progress.get("progress").and_then(Value::as_f64);
    let (current, fraction) = match (reported, total) {
        (Some(value), Some(total)) if total > 0.0 => (Some(value.min(total)), None),
        (Some(value), None) => (None, Some(value.clamp(0.0, 1.0))),
        _ => (None, None),
    };
    let parsed = ActivityProgress {
        current,
        total: total.filter(|total| *total > 0.0),
        fraction,
        message: text_of(progress.get("message")).map(str::to_string),
        phase: text_of(progress.get("phase")).map(str::to_string),
    };
    (!parsed.is_empty()).then_some(parsed)
}

/// Maps one `Job.Info` onto its universal activity. Subagent jobs key
/// by child session so streamed child output merges into the same row;
/// shell jobs key by job id and can really be cancelled. A job doesn't name
/// the tool call that started it; [`Lineage::place`] adds that.
pub fn job_activity(info: &Value) -> Option<ActivityInfo> {
    let kind = text_of(info.get("kind")).unwrap_or_default();
    let title = text_of(info.get("title"))
        .filter(|title| !title.is_empty())
        .unwrap_or(kind)
        .to_string();
    let status = ActivityStatus::from_provider(
        text_of(info.get("status")).unwrap_or_default(),
        ActivityStatus::Running,
    );
    let time = info.get("time");
    let started_ms = time
        .and_then(|time| time.get("started"))
        .and_then(Value::as_f64)
        .map(|ms| ms as i64);
    let completed_ms = time
        .and_then(|time| time.get("completed"))
        .and_then(Value::as_f64)
        .map(|ms| ms as i64);
    match kind {
        "subagent" => {
            let child = text_of(info.get("childSessionID"))?;
            let job_id = text_of(info.get("id")).unwrap_or_default();
            let mut activity = ActivityInfo::new(
                subagent_activity_id(child),
                "opencode",
                ActivityKind::Subagent,
                title,
            );
            activity.native_id = Some(child.to_string());
            activity.description = text_of(info.get("description")).map(str::to_string);
            activity.agent_type = text_of(info.get("agent")).map(str::to_string);
            activity.status = status;
            activity.scope = Some("jobs".to_string());
            activity.started_at_ms = started_ms;
            activity.completed_at_ms = completed_ms;
            activity.progress = job_progress(info.get("progress"));
            activity.can_stop = true;
            activity.stop_handle = Some(format!("job:{job_id}"));
            Some(activity)
        }
        "shell" => {
            let job_id = text_of(info.get("id"))?;
            let mut activity = ActivityInfo::new(
                format!("opencode:job:{job_id}"),
                "opencode",
                ActivityKind::Process,
                title,
            );
            activity.native_id = Some(job_id.to_string());
            activity.command = text_of(info.get("command")).map(str::to_string);
            if let Some(shell_id) = text_of(info.get("shellID")) {
                activity.resources = vec![shell_id.to_string()];
            }
            activity.status = status;
            activity.scope = Some("jobs".to_string());
            activity.started_at_ms = started_ms;
            activity.completed_at_ms = completed_ms;
            activity.progress = job_progress(info.get("progress"));
            activity.can_stop = true;
            activity.stop_handle = Some(format!("job:{job_id}"));
            infer_dev_server(&mut activity);
            Some(activity)
        }
        other if !other.is_empty() => {
            let job_id = text_of(info.get("id"))?;
            let mut activity = ActivityInfo::new(
                format!("opencode:job:{job_id}"),
                "opencode",
                ActivityKind::Process,
                title,
            );
            activity.native_id = Some(job_id.to_string());
            activity.status = status;
            activity.scope = Some("jobs".to_string());
            activity.started_at_ms = started_ms;
            activity.completed_at_ms = completed_ms;
            activity.can_stop = true;
            activity.stop_handle = Some(format!("job:{job_id}"));
            Some(activity)
        }
        _ => None,
    }
}

/// Maps one `Shell.Info` onto a process activity whose stop handle is
/// the shell id (DELETE /api/shell/{id} really stops it).
pub fn shell_activity(info: Option<&Value>) -> Option<ActivityInfo> {
    let info = info?;
    let id = text_of(info.get("id"))?;
    let mut activity = ActivityInfo::new(
        format!("opencode:shell:{id}"),
        "opencode",
        ActivityKind::Process,
        text_of(info.get("command"))
            .map(|command| truncate_text(command, 80))
            .unwrap_or_else(|| "Shell".to_string()),
    );
    activity.native_id = Some(id.to_string());
    activity.command = text_of(info.get("command")).map(str::to_string);
    activity.cwd = text_of(info.get("cwd")).map(str::to_string);
    activity.pid = info.get("pid").and_then(Value::as_i64);
    activity.exit_code = info.get("exit").and_then(Value::as_i64);
    if let Some(time) = info.get("time") {
        activity.started_at_ms = time
            .get("started")
            .and_then(Value::as_f64)
            .map(|ms| ms as i64);
        activity.completed_at_ms = time
            .get("completed")
            .and_then(Value::as_f64)
            .map(|ms| ms as i64);
    }
    activity.status = ActivityStatus::from_provider(
        text_of(info.get("status")).unwrap_or_default(),
        ActivityStatus::Running,
    );
    if let Some(signal) = text_of(info.get("signal")).filter(|signal| !signal.is_empty()) {
        activity.error = Some(format!("terminated by signal {signal}"));
        if activity.status.is_active() {
            activity.status = ActivityStatus::Stopped;
        }
    }
    activity.can_stop = true;
    activity.stop_handle = Some(format!("shell:{id}"));
    infer_dev_server(&mut activity);
    Some(activity)
}

fn truncate_text(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let cut: String = text.chars().take(max).collect();
        format!("{cut}...")
    }
}

/// Maps one wire event onto the universal model.
pub fn map_event(event: &Value) -> Option<AgentEvent> {
    let kind = text_of(event.get("type")).unwrap_or_default();
    let data = event.get("data");
    match kind {
        "session.execution.started" => Some(AgentEvent::TurnStarted),
        "session.text.started" => Some(AgentEvent::TextStarted),
        "session.text.delta" => {
            text_of(data.and_then(|data| data.get("delta"))).map(|delta| AgentEvent::TextDelta {
                delta: delta.to_string(),
            })
        }
        "session.text.ended" => Some(AgentEvent::TextEnded),
        "session.reasoning.started" => Some(AgentEvent::ThinkingStarted),
        "session.reasoning.delta" => {
            text_of(data.and_then(|data| data.get("delta"))).map(|delta| {
                AgentEvent::ThinkingDelta {
                    delta: delta.to_string(),
                }
            })
        }
        "session.reasoning.ended" => Some(AgentEvent::ThinkingEnded),
        "session.tool.input.started" => Some(AgentEvent::ToolStarted {
            id: text_field(data, "id").unwrap_or_default().to_string(),
            title: text_field(data, "name").map(str::to_string),
            summary: String::new(),
        }),
        "session.tool.called" => {
            let input = data.and_then(|data| data.get("input"));
            let (title, summary) = match code_call(input) {
                Some((name, summary)) => (Some(name), summary),
                None => (None, input.map_or_else(String::new, input_summary)),
            };
            Some(AgentEvent::ToolStarted {
                id: text_field(data, "id").unwrap_or_default().to_string(),
                title,
                summary,
            })
        }
        "session.tool.progress" => {
            let id = text_field(data, "id").unwrap_or_default().to_string();
            let metadata = data.and_then(|data| data.get("metadata"));
            match own_call(metadata) {
                Some((name, summary)) => Some(AgentEvent::ToolStarted {
                    id,
                    title: Some(name),
                    summary,
                }),
                // Without words in it, what the call was about stays.
                None => metadata
                    .and_then(input_words)
                    .map(|summary| AgentEvent::ToolProgress { id, summary }),
            }
        }
        "session.tool.success" => Some(AgentEvent::ToolCompleted {
            id: text_field(data, "id").unwrap_or_default().to_string(),
            ok: true,
            summary: step_result(
                data.and_then(|data| data.get("metadata")),
                None,
                data.and_then(|data| data.get("content")),
                true,
            ),
        }),
        "session.tool.failed" => Some(AgentEvent::ToolCompleted {
            id: text_field(data, "id").unwrap_or_default().to_string(),
            ok: false,
            summary: data
                .and_then(|data| data.get("content"))
                .map_or_else(String::new, content_summary),
        }),
        "permission.asked" => permission_request(data).map(AgentEvent::PermissionAsked),
        "permission.replied" => {
            answered(data).map(|id| AgentEvent::PermissionSettled { id: id.to_string() })
        }
        "form.created" => {
            question(data.and_then(|data| data.get("form"))).map(AgentEvent::QuestionAsked)
        }
        "form.replied" | "form.cancelled" => {
            text_field(data, "id").map(|id| AgentEvent::QuestionSettled { id: id.to_string() })
        }
        "session.status" => Some(AgentEvent::StatusChanged(status_of(data))),
        "session.usage.updated" => Some(AgentEvent::UsageUpdated(usage(data))),
        "session.execution.succeeded" => Some(AgentEvent::TurnCompleted(TurnOutcome::Completed)),
        "session.execution.failed" => {
            let error = data.and_then(|data| data.get("error"));
            let detail = error.map_or_else(|| "the turn failed".to_string(), structured_error_text);
            let category =
                error.map_or_else(|| classify_error(&detail, None), structured_error_category);
            Some(AgentEvent::TurnCompleted(TurnOutcome::Failed {
                error: AgentError::new(category, detail),
            }))
        }
        "session.execution.interrupted" => {
            Some(AgentEvent::TurnCompleted(TurnOutcome::Interrupted))
        }
        "session.retry.scheduled" => data.map(|data| {
            let error = data.get("error");
            let message = error.map_or_else(
                || "The backend hit an error and is retrying".to_string(),
                structured_error_text,
            );
            let category =
                error.map_or_else(|| classify_error(&message, None), structured_error_category);
            AgentEvent::StatusChanged(SessionLiveStatus::Retrying {
                attempt: num_of(data.get("attempt")).max(1),
                message,
                reason: error
                    .and_then(|error| text_of(error.get("type")))
                    .map(str::to_string),
                link: None,
                resets_at: data
                    .get("at")
                    .and_then(Value::as_f64)
                    .and_then(millis_to_unix),
                category,
            })
        }),
        "session.compaction.started" => Some(AgentEvent::ToolStarted {
            id: COMPACTION.to_string(),
            title: Some(COMPACTION.to_string()),
            summary: String::new(),
        }),
        "session.compaction.ended" => Some(AgentEvent::ToolCompleted {
            id: COMPACTION.to_string(),
            ok: true,
            summary: String::new(),
        }),
        "session.compaction.failed" => Some(AgentEvent::ToolCompleted {
            id: COMPACTION.to_string(),
            ok: false,
            summary: data
                .and_then(|data| data.get("error"))
                .map_or_else(String::new, structured_error_text),
        }),
        _ => None,
    }
}

/// Reads a `session.status` event: `idle`, `busy`, or `retry`, where
/// `retry` is the "stopped because of the limit" state.
fn status_of(data: Option<&Value>) -> SessionLiveStatus {
    let status = data.and_then(|data| data.get("status"));
    match status.and_then(|status| text_of(status.get("type"))) {
        Some("busy") => SessionLiveStatus::Running,
        Some("retry") => {
            let attempt = num_of(status.and_then(|status| status.get("attempt")));
            let action = status.and_then(|status| status.get("action"));
            let message = text_of(status.and_then(|status| status.get("message")))
                .or_else(|| action.and_then(|action| text_of(action.get("message"))))
                .or_else(|| action.and_then(|action| text_of(action.get("title"))))
                .unwrap_or("retrying")
                .to_string();
            let reason = action
                .and_then(|action| text_of(action.get("reason")))
                .map(str::to_string);
            let link = action
                .and_then(|action| text_of(action.get("link")))
                .filter(|link| !link.is_empty())
                .map(str::to_string);
            let resets_at = status
                .and_then(|status| status.get("next"))
                .and_then(Value::as_f64)
                .and_then(millis_to_unix);
            let category = classify_error(
                &format!("{} {}", reason.as_deref().unwrap_or_default(), message),
                None,
            );
            SessionLiveStatus::Retrying {
                attempt,
                message,
                reason,
                link,
                resets_at,
                category,
            }
        }
        _ => SessionLiveStatus::Idle,
    }
}

/// Classifies one `Session.StructuredError` from its typed fields, falling
/// back to the rendered text and HTTP status.
fn structured_error_category(error: &Value) -> ErrorCategory {
    let detail = structured_error_text(error);
    let kind = text_of(error.get("type"))
        .unwrap_or_default()
        .to_lowercase();
    let status = error
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|status| u16::try_from(status).ok());
    if kind.contains("quota")
        || kind.contains("usage")
        || detail.to_lowercase().contains("usage limit")
    {
        return ErrorCategory::UsageLimit;
    }
    if kind.contains("ratelimit") || kind.contains("rate_limit") {
        return ErrorCategory::RateLimit;
    }
    if kind.contains("auth") || kind.contains("unauthorized") || kind.contains("forbidden") {
        return ErrorCategory::Authentication;
    }
    if kind.contains("billing") || kind.contains("payment") {
        return ErrorCategory::Billing;
    }
    if kind.contains("context") {
        return ErrorCategory::ContextWindow;
    }
    if kind.contains("model") && (kind.contains("notfound") || kind.contains("unavailable")) {
        return ErrorCategory::ModelUnavailable;
    }
    classify_error(&detail, status)
}

/// A one-line human reading of a `Session.StructuredError`: the
/// provider's message, its error code, HTTP status and retry delay.
fn structured_error_text(error: &Value) -> String {
    let message = text_of(error.get("message")).unwrap_or("the request failed");
    let mut text = message.to_string();
    if let Some(kind) =
        text_of(error.get("type")).filter(|kind| !kind.is_empty() && !message.contains(kind))
    {
        text.push_str(&format!(" [{kind}]"));
    }
    if let Some(status) = error.get("status").and_then(Value::as_u64) {
        text.push_str(&format!(" · HTTP {status}"));
    }
    if let Some(ms) = error.get("retryAfterMs").and_then(Value::as_u64) {
        text.push_str(&format!(" · retry in {}", duration_text(ms)));
    }
    text
}

/// Epoch milliseconds from the wire as Unix seconds; small values are a
/// delay, not a timestamp, and are ignored.
fn millis_to_unix(value: f64) -> Option<f64> {
    (value > 1e12).then(|| value / 1000.0)
}

/// A short duration: "800ms", "45s", "2m 30s", "1h 34m".
fn duration_text(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 => format!("{ms}ms"),
        1..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60),
    }
}

/// Builds a [`PermissionRequest`] from a pending permission, whose shape
/// is `Permission.Request` (`id`, `sessionID`, `action`, `resources`, ...).
pub(super) fn permission_request(request: Option<&Value>) -> Option<PermissionRequest> {
    let request = request?;
    let id = text_of(request.get("id"))?;
    let action = text_of(request.get("action")).unwrap_or_default();
    let title = text_of(request.get("message"))
        .filter(|message| !message.is_empty())
        .unwrap_or(action)
        .to_string();
    let resources = request
        .get("resources")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |items| {
            items
                .iter()
                .filter_map(|item| text_of(Some(item)))
                .map(str::to_string)
                .collect()
        });
    Some(PermissionRequest {
        id: id.to_string(),
        action: action.to_string(),
        title,
        resources,
    })
}

/// Builds a [`Question`] from a pending form (`Form.Detail`).
pub(super) fn question(form: Option<&Value>) -> Option<Question> {
    let form = form?;
    let id = text_of(form.get("id"))?.to_string();
    let title = text_of(form.get("title")).unwrap_or_default().to_string();
    let fields = form
        .get("fields")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |items| {
            items.iter().filter_map(question_field).collect()
        });
    Some(Question { id, title, fields })
}

/// Maps one form field. Provider number fields (the wire's
/// `number`/`integer` types) surface as text and are answered with
/// [`FormValue::Number`](crate::events::FormValue::Number), keeping the
/// universal model small.
fn question_field(field: &Value) -> Option<QuestionField> {
    let key = text_of(field.get("key"))?.to_string();
    let title = text_of(field.get("title")).unwrap_or_default().to_string();
    let description = text_of(field.get("description")).map(str::to_string);
    let required = field
        .get("required")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    match text_of(field.get("type")).unwrap_or_default() {
        "boolean" => Some(QuestionField::Boolean {
            key,
            title,
            description,
            default: field.get("default").and_then(Value::as_bool),
        }),
        "multiselect" => Some(QuestionField::MultiChoice {
            key,
            title,
            description,
            options: field.get("options").and_then(Value::as_array).map_or_else(
                Vec::new,
                |items| {
                    items
                        .iter()
                        .filter_map(|item| text_of(Some(item)))
                        .map(str::to_string)
                        .collect()
                },
            ),
            required,
        }),
        "external" => {
            let url = text_of(field.get("url"))?.to_string();
            Some(QuestionField::Link { key, url, title })
        }
        // string and the number/integer types: a text field, numbers
        // answered as [`FormValue::Number`](crate::events::FormValue::Number).
        kind => Some(QuestionField::Text {
            key,
            title,
            description,
            required,
            number: matches!(kind, "number" | "integer"),
        }),
    }
}
