//! The universal activity model: long-running work a provider reports
//! outside the main turn — subagents, background tasks, development
//! servers and other processes.
//!
//! Providers map their own wire shapes onto [`ActivityInfo`] in their
//! adapters; the chat UI renders only these shapes. Fields are honest
//! about provenance: [`ActivityInfo::confidence`] distinguishes what the
//! provider reported from what openAE inferred (a dev-server classification
//! from a command line), and [`ActivityInfo::model_reported`] distinguishes
//! a model the provider named for this activity from the session model
//! openAE fell back to. Nothing here invents progress, URLs or reasoning.

use serde::{Deserialize, Serialize};

/// How much recent output an activity keeps in memory. Long-running
/// processes can produce unbounded output; the newest tail is what a
/// person opens the detail for.
pub const MAX_OUTPUT_CHARS: usize = 64 * 1024;

/// The newest-oldest terminal activities kept per conversation.
pub const MAX_TERMINAL_ACTIVITIES: usize = 250;

/// What kind of long-running work this activity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivityKind {
    /// A delegated agent running beside the main session.
    Subagent,
    /// A provider-managed background task (a backgrounded shell job whose
    /// command does not look like a server).
    BackgroundTask,
    /// A long-running process whose command or output indicates a
    /// development server. openAE infers this classification; the raw
    /// command stays visible.
    DevServer,
    /// Any other long-running process.
    Process,
}

impl ActivityKind {
    /// The section title used in the unified activity panel.
    pub fn section_title(self) -> &'static str {
        match self {
            Self::Subagent => "Sub-agents",
            Self::BackgroundTask => "Background tasks",
            Self::DevServer => "Dev servers",
            Self::Process => "Processes",
        }
    }

    /// All kinds in panel section order.
    pub const ALL: [Self; 4] = [
        Self::Subagent,
        Self::BackgroundTask,
        Self::DevServer,
        Self::Process,
    ];

    /// Parses a persisted kind string.
    pub fn from_persisted(value: &str) -> Option<Self> {
        match value {
            "subagent" => Some(Self::Subagent),
            "background_task" => Some(Self::BackgroundTask),
            "dev_server" => Some(Self::DevServer),
            "process" => Some(Self::Process),
            _ => None,
        }
    }

    /// The stable persisted form of this kind.
    pub fn as_persisted(self) -> &'static str {
        match self {
            Self::Subagent => "subagent",
            Self::BackgroundTask => "background_task",
            Self::DevServer => "dev_server",
            Self::Process => "process",
        }
    }
}

/// Where the activity's classification came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivityConfidence {
    /// The provider reported this activity and its kind.
    Reported,
    /// openAE inferred the kind (a dev server guessed from its command or
    /// output). The UI labels it as such and keeps the raw data visible.
    Inferred,
}

/// The lifecycle state of an activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivityStatus {
    /// Created but not started yet.
    Queued,
    /// Starting up.
    Starting,
    /// Actively running.
    Running,
    /// Waiting for input or for a prerequisite.
    Waiting,
    /// Finished successfully.
    Completed,
    /// Finished with an error.
    Failed,
    /// Stopped on purpose (by the user or the provider).
    Cancelled,
    /// Stopped because its process or session ended.
    Stopped,
    /// Reloaded after an interruption; the provider has not re-reported
    /// it, so it must never read as running.
    Interrupted,
}

impl ActivityStatus {
    /// Whether this activity is still going.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Starting | Self::Running | Self::Waiting
        )
    }

    /// Whether this activity has ended for good.
    pub fn is_terminal(self) -> bool {
        !self.is_active()
    }

    /// The short word shown next to the status dot.
    pub fn word(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::Waiting => "Waiting",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Stopped => "Stopped",
            Self::Interrupted => "Interrupted",
        }
    }

    /// The stable persisted form of this status.
    pub fn as_persisted(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Stopped => "stopped",
            Self::Interrupted => "interrupted",
        }
    }

    /// Parses a persisted status string.
    pub fn from_persisted(value: &str) -> Option<Self> {
        Some(match value {
            "queued" => Self::Queued,
            "starting" => Self::Starting,
            "running" => Self::Running,
            "waiting" => Self::Waiting,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "stopped" => Self::Stopped,
            "interrupted" => Self::Interrupted,
            _ => return None,
        })
    }

    /// Maps a provider's free-form status word onto the universal state.
    /// Unknown words become `Running` for activities the provider lists
    /// as current, or `Completed` otherwise — callers pass the fallback.
    pub fn from_provider(word: &str, fallback: Self) -> Self {
        match word.trim().to_ascii_lowercase().as_str() {
            "queued" | "pending" | "pendinginit" | "pending_init" => Self::Queued,
            "starting" | "initializing" | "inprogress" | "in_progress" => {
                if word.trim().eq_ignore_ascii_case("inProgress") {
                    Self::Running
                } else {
                    Self::Starting
                }
            }
            "running" | "active" | "busy" => Self::Running,
            "waiting" | "blocked" | "waitingforinput" | "idle" => Self::Waiting,
            "completed" | "complete" | "succeeded" | "success" | "done" | "exited" => {
                Self::Completed
            }
            "failed" | "error" | "errored" | "failure" => Self::Failed,
            "cancelled" | "canceled" | "killed" | "interrupted" => Self::Cancelled,
            "shutdown" | "stopped" => Self::Stopped,
            "notfound" | "not_found" => Self::Stopped,
            _ => fallback,
        }
    }
}

/// Progress the provider actually reported; every part is optional and
/// absent means "the provider did not say", never a guess.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityProgress {
    /// Steps/units done, when reported as a count.
    pub current: Option<f64>,
    /// Total units, when reported.
    pub total: Option<f64>,
    /// Fraction complete (0..=1) when the provider gives one directly.
    pub fraction: Option<f64>,
    /// A short progress message in the provider's words.
    pub message: Option<String>,
    /// The phase name, when reported.
    pub phase: Option<String>,
}

impl ActivityProgress {
    /// The completion fraction, derived only from reported numbers.
    pub fn fraction(&self) -> Option<f64> {
        if let Some(fraction) = self.fraction {
            return Some(fraction.clamp(0.0, 1.0));
        }
        match (self.current, self.total) {
            (Some(current), Some(total)) if total > 0.0 => Some((current / total).clamp(0.0, 1.0)),
            _ => None,
        }
    }

    /// Whether the provider reported anything at all.
    pub fn is_empty(&self) -> bool {
        self.current.is_none()
            && self.total.is_none()
            && self.fraction.is_none()
            && self.message.is_none()
            && self.phase.is_none()
    }
}

/// One tool call an activity (usually a subagent) has made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityToolCall {
    /// The provider's tool-call id, stable for this call.
    pub id: String,
    /// The provider's tool name.
    pub name: String,
    /// A short provider-reported summary (input or result line).
    pub summary: String,
    /// Running or how it ended.
    pub status: ActivityStatus,
}

/// The universal snapshot of one long-running activity. Adapters emit
/// whole snapshots; the store merges a later snapshot over an earlier
/// one by stable id, treating `None` fields as "not reported this time"
/// and keeping the previous value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityInfo {
    /// Stable id, unique within its conversation. Adapters prefix it
    /// with the provider so ids never collide across providers.
    pub id: String,
    /// The provider id that reported it ("claude", "codex", "opencode").
    pub provider: String,
    /// What kind of work this is.
    pub kind: ActivityKind,
    /// Whether the kind was reported or inferred by openAE.
    pub confidence: ActivityConfidence,
    /// The provider handle this activity belongs to for reconciliation
    /// (for example Claude's background-task list, or OpenCode's job
    /// list). A reconciled list in this scope that omits this activity
    /// means the provider no longer reports it as running.
    pub scope: Option<String>,
    /// The provider-native id of the work itself (task id, job id,
    /// child session/thread id, shell id), when the provider gives one.
    /// The tool call's id for a command that is no more than its call.
    pub native_id: Option<String>,
    /// The id of the work or tool that spawned this activity, when known
    /// (a tool-use id, a parent thread id).
    pub parent_id: Option<String>,
    /// Display title (the provider's description or title).
    pub title: String,
    /// Short description of the task, when the provider gives one.
    pub description: Option<String>,
    /// The original task prompt, when the provider exposes it.
    pub prompt: Option<String>,
    /// The subagent type/agent name, when reported.
    pub agent_type: Option<String>,
    /// The model, when anyone knows it.
    pub model: Option<String>,
    /// Whether `model` was reported for this activity itself. `false`
    /// with a model present means the UI labels it as inherited from the
    /// session; `false` with none means unavailable.
    pub model_reported: bool,
    /// Reasoning effort chosen for this activity, when openAE orchestrated it.
    pub effort: Option<String>,
    /// Current state.
    pub status: ActivityStatus,
    /// When the work started, Unix milliseconds.
    pub started_at_ms: Option<i64>,
    /// When the work ended, Unix milliseconds.
    pub completed_at_ms: Option<i64>,
    /// Real progress, when exposed.
    pub progress: Option<ActivityProgress>,
    /// Streamed output text (bounded tail; never reasoning).
    pub output: String,
    /// Tool calls the activity has made.
    pub tools: Vec<ActivityToolCall>,
    /// The provider's error text, when it failed.
    pub error: Option<String>,
    /// Exit code, when the provider reports one.
    pub exit_code: Option<i64>,
    /// Local URL a dev server announced, when known.
    pub url: Option<String>,
    /// Port a dev server announced, when known.
    pub port: Option<u16>,
    /// Operating-system process id, when reported.
    pub pid: Option<i64>,
    /// Working directory, when reported.
    pub cwd: Option<String>,
    /// The command line, when reported.
    pub command: Option<String>,
    /// Files/resources the provider ties to this activity.
    pub resources: Vec<String>,
    /// Whether openAE can really stop this activity through the provider.
    /// Set only by adapters whose protocol supports it.
    pub can_stop: bool,
    /// The provider handle used to stop it (for example an OpenCode job
    /// or shell id). Only meaningful when `can_stop` is set.
    pub stop_handle: Option<String>,
}

impl ActivityInfo {
    /// A minimal running activity; adapters fill in what they know.
    pub fn new(
        id: impl Into<String>,
        provider: impl Into<String>,
        kind: ActivityKind,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            provider: provider.into(),
            kind,
            confidence: ActivityConfidence::Reported,
            scope: None,
            native_id: None,
            parent_id: None,
            title: title.into(),
            description: None,
            prompt: None,
            agent_type: None,
            model: None,
            model_reported: false,
            effort: None,
            status: ActivityStatus::Running,
            started_at_ms: None,
            completed_at_ms: None,
            progress: None,
            output: String::new(),
            tools: Vec::new(),
            error: None,
            exit_code: None,
            url: None,
            port: None,
            pid: None,
            cwd: None,
            command: None,
            resources: Vec::new(),
            can_stop: false,
            stop_handle: None,
        }
    }

    /// Merges a fresher snapshot over this one: `Some` fields win and
    /// empty output/tools keep the accumulated ones. Kind precedence:
    /// a subagent stays a subagent; an inferred dev server is not
    /// downgraded by a later generic process/background snapshot, but
    /// a fresh inferred dev-server reading may reclassify a generic
    /// process or background task; otherwise a reported kind wins. A
    /// genuinely finished activity (completed/failed/cancelled) is
    /// never overwritten back to active by a stale snapshot, while a
    /// stopped/interrupted one (connection loss, restart reload) may
    /// be revived by an authoritative fresh active snapshot.
    pub fn merge(&mut self, fresh: ActivityInfo) {
        let was_status = self.status;
        let was_terminal = was_status.is_terminal();
        self.provider = fresh.provider;
        let fresh_kind = fresh.kind;
        let fresh_confidence = fresh.confidence;
        let take_fresh_kind = if self.kind == ActivityKind::Subagent {
            // Sticky: only a fresh subagent reading keeps/confirms it.
            fresh_kind == ActivityKind::Subagent
        } else if fresh_kind == ActivityKind::Subagent {
            fresh_confidence == ActivityConfidence::Reported
        } else if self.kind == ActivityKind::DevServer {
            // Keep the dev-server reading against generic snapshots;
            // a fresh dev-server reading also lands here (same kind).
            fresh_kind == ActivityKind::DevServer
        } else if fresh_kind == ActivityKind::DevServer
            && fresh_confidence == ActivityConfidence::Inferred
            && matches!(
                self.kind,
                ActivityKind::Process | ActivityKind::BackgroundTask
            )
        {
            // A command/output that now reads like a server reclassifies
            // a generic process or background task (inferred).
            true
        } else {
            fresh_confidence == ActivityConfidence::Reported
                || self.confidence == ActivityConfidence::Inferred
        };
        if take_fresh_kind {
            self.kind = fresh_kind;
            self.confidence = fresh_confidence;
        }
        if self.scope.is_none() {
            self.scope = fresh.scope;
        }
        if fresh.native_id.is_some() {
            self.native_id = fresh.native_id;
        }
        if fresh.parent_id.is_some() {
            self.parent_id = fresh.parent_id;
        }
        if !fresh.title.is_empty() {
            self.title = fresh.title;
        }
        if fresh.description.is_some() {
            self.description = fresh.description;
        }
        if fresh.prompt.is_some() {
            self.prompt = fresh.prompt;
        }
        if fresh.agent_type.is_some() {
            self.agent_type = fresh.agent_type;
        }
        if fresh.model.is_some() {
            self.model = fresh.model;
            self.model_reported = fresh.model_reported;
        }
        if fresh.effort.is_some() {
            self.effort = fresh.effort;
        }
        // Revival: a stopped/interrupted row may come back when the
        // provider authoritatively reports it active again (job list on
        // attach, reconnect). Completed/failed/cancelled stay terminal.
        let reviving = was_terminal
            && matches!(
                was_status,
                ActivityStatus::Stopped | ActivityStatus::Interrupted
            )
            && fresh.status.is_active();
        if reviving {
            self.completed_at_ms = None;
            if fresh.error.is_none() {
                self.error = None;
            }
        }
        if !(was_terminal && fresh.status.is_active() && !reviving) {
            self.status = fresh.status;
        }
        if self.started_at_ms.is_none() {
            self.started_at_ms = fresh.started_at_ms;
        }
        if fresh.completed_at_ms.is_some() {
            self.completed_at_ms = fresh.completed_at_ms;
        }
        if let Some(progress) = fresh.progress.filter(|progress| !progress.is_empty()) {
            self.progress = Some(progress);
        }
        if !fresh.output.is_empty() {
            push_output(&mut self.output, &fresh.output);
        }
        for tool in fresh.tools {
            self.upsert_tool(tool);
        }
        if fresh.error.is_some() {
            self.error = fresh.error;
        }
        if fresh.exit_code.is_some() {
            self.exit_code = fresh.exit_code;
        }
        if fresh.url.is_some() {
            self.url = fresh.url;
        }
        if fresh.port.is_some() {
            self.port = fresh.port;
        }
        if fresh.pid.is_some() {
            self.pid = fresh.pid;
        }
        if fresh.cwd.is_some() {
            self.cwd = fresh.cwd;
        }
        if fresh.command.is_some() {
            self.command = fresh.command;
        }
        for resource in fresh.resources {
            if !self.resources.contains(&resource) {
                self.resources.push(resource);
            }
        }
        if fresh.can_stop {
            self.can_stop = true;
            if fresh.stop_handle.is_some() {
                self.stop_handle = fresh.stop_handle;
            }
        }
    }

    /// Appends streamed output, keeping only the newest tail.
    pub fn append_output(&mut self, text: &str) {
        push_output(&mut self.output, text);
    }

    /// Inserts or updates one tool call by id, keeping the order tools
    /// first appeared in.
    pub fn upsert_tool(&mut self, tool: ActivityToolCall) {
        if let Some(existing) = self.tools.iter_mut().find(|entry| entry.id == tool.id) {
            let named = tool.name;
            if !named.is_empty() && named != "tool" {
                existing.name.clone_from(&named);
            }
            // A call that is told again tells what it was asked for; what
            // comes of it goes under that.
            let told_again = tool.status.is_active() && !named.is_empty();
            if told_again && !tool.summary.is_empty() {
                existing.summary = tool.summary;
            } else if !told_again {
                let result = host::steps::kept_short(&tool.summary);
                existing.summary = crate::images::merge_result(&existing.summary, result);
            }
            // A finished tool never flips back to running.
            if !(existing.status.is_terminal() && tool.status.is_active()) {
                existing.status = tool.status;
            }
            return;
        }
        self.tools.push(tool);
    }

    /// Running time in whole seconds at `now_ms`, when a start is known.
    pub fn elapsed_seconds(&self, now_ms: i64) -> Option<i64> {
        let start = self.started_at_ms?;
        let end = self
            .completed_at_ms
            .filter(|_| self.status.is_terminal())
            .unwrap_or(now_ms);
        Some(((end - start) / 1000).max(0))
    }
}

/// Appends `text` to `output`, dropping from the front past the cap so a
/// chatty process cannot grow memory without bound. Cuts on a char
/// boundary.
pub fn push_output(output: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    output.push_str(text);
    if output.len() > MAX_OUTPUT_CHARS {
        let excess = output.len() - MAX_OUTPUT_CHARS;
        let cut = output
            .char_indices()
            .map(|(index, _)| index)
            .find(|index| *index >= excess)
            .unwrap_or(output.len());
        output.drain(..cut);
    }
}

/// The words that mark a command or its output as a development server.
/// This is an inference over provider-reported text, never a fact: the
/// activity is labelled inferred and keeps its raw command.
const DEV_SERVER_MARKERS: &[&str] = &[
    "npm run dev",
    "pnpm dev",
    "yarn dev",
    "bun run dev",
    "npm run start",
    "vite",
    "next dev",
    "nuxt dev",
    "astro dev",
    "svelte-kit dev",
    "ng serve",
    "webpack serve",
    "webpack-dev-server",
    "cargo run",
    "cargo watch",
    "python -m http.server",
    "python -m http_server",
    "uvicorn",
    "flask run",
    "django runserver",
    "rails server",
    "php -s",
    "php artisan serve",
    "serve ",
    "nodemon",
    "tsx watch",
    "ts-node",
    "localhost:",
    "127.0.0.1:",
    "--port",
    "listening on",
];

/// Whether a command or output line reads like a development server.
pub fn looks_like_dev_server(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    DEV_SERVER_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

/// Finds the first local URL (`http://localhost:5173`, …) in `text`.
pub fn find_local_url(text: &str) -> Option<String> {
    for token in text.split(|ch: char| {
        ch.is_whitespace() || matches!(ch, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>')
    }) {
        let token = token.trim_end_matches(['.', ',', ';', ':']);
        let Some(rest) = token
            .strip_prefix("http://")
            .or_else(|| token.strip_prefix("https://"))
        else {
            continue;
        };
        let host = rest.split('/').next().unwrap_or_default();
        if host.starts_with("localhost")
            || host.starts_with("127.0.0.1")
            || host.starts_with("[::1]")
            || host.starts_with("0.0.0.0")
        {
            return Some(token.to_string());
        }
    }
    None
}

/// Finds a port in a local URL in `text`, or from an explicit
/// `port 5173` / `--port=5173` mention.
pub fn find_port(text: &str) -> Option<u16> {
    if let Some(url) = find_local_url(text)
        && let Some(port) = url
            .rsplit(':')
            .next()
            .and_then(|port| port.split('/').next())
            .and_then(|port| port.parse::<u16>().ok())
    {
        return Some(port);
    }
    let lower = text.to_ascii_lowercase();
    for needle in ["--port=", "--port ", "port="] {
        if let Some(at) = lower.find(needle) {
            let digits: String = lower[at + needle.len()..]
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect();
            if let Ok(port) = digits.parse::<u16>() {
                return Some(port);
            }
        }
    }
    // A bare "on port 5173" / "listening on 5173" mention.
    if let Some(at) = lower.rfind("port ") {
        let digits: String = lower[at + 5..]
            .chars()
            .skip_while(|ch| !ch.is_ascii_digit())
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        if let Ok(port) = digits.parse::<u16>() {
            return Some(port);
        }
    }
    None
}

/// Reclassifies a process-like activity as a dev server when its command
/// or output says so, marking the classification inferred and filling in
/// the URL/port the text actually announced. Reported kinds the provider
/// already named (subagents) are left alone.
pub fn infer_dev_server(activity: &mut ActivityInfo) {
    if activity.kind == ActivityKind::Subagent {
        return;
    }
    let mut probe = activity.command.clone().unwrap_or_default();
    probe.push('\n');
    probe.push_str(&activity.title);
    probe.push('\n');
    if let Some(description) = &activity.description {
        probe.push_str(description);
        probe.push('\n');
    }
    probe.push_str(&activity.output);
    if !looks_like_dev_server(&probe) {
        return;
    }
    activity.kind = ActivityKind::DevServer;
    activity.confidence = ActivityConfidence::Inferred;
    if activity.url.is_none() {
        activity.url = find_local_url(&probe);
    }
    if activity.port.is_none() {
        activity.port = activity
            .url
            .as_deref()
            .and_then(find_port)
            .or_else(|| find_port(&probe));
    }
    if activity.url.is_none()
        && let Some(port) = activity.port
    {
        activity.url = Some(format!("http://localhost:{port}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn activity() -> ActivityInfo {
        ActivityInfo::new("claude:t1", "claude", ActivityKind::BackgroundTask, "Sleep")
    }

    #[test]
    fn merge_keeps_terminal_status_against_stale_active_snapshot() {
        let mut current = activity();
        current.status = ActivityStatus::Completed;
        current.output = "done".into();
        let mut stale = activity();
        stale.status = ActivityStatus::Running;
        stale.title = "Sleep 4s".into();
        current.merge(stale);
        assert_eq!(current.status, ActivityStatus::Completed);
        assert_eq!(current.title, "Sleep 4s");
        assert_eq!(current.output, "done");
    }

    #[test]
    fn merge_keeps_accumulated_output_and_tools() {
        let mut current = activity();
        current.append_output("first ");
        let mut fresh = activity();
        fresh.tools.push(ActivityToolCall {
            id: "tool-1".into(),
            name: "Bash".into(),
            summary: "ls".into(),
            status: ActivityStatus::Running,
        });
        current.merge(fresh);
        current.append_output("second");
        assert_eq!(current.output, "first second");
        assert_eq!(current.tools.len(), 1);
    }

    #[test]
    fn output_tail_is_bounded() {
        let mut text = String::new();
        for _ in 0..(MAX_OUTPUT_CHARS + 100) {
            push_output(&mut text, "x");
        }
        assert!(text.len() <= MAX_OUTPUT_CHARS);
        assert!(text.is_ascii());
    }

    #[test]
    fn dev_server_inference_reads_command_and_announced_url() {
        let mut act =
            ActivityInfo::new("codex:cmd-1", "codex", ActivityKind::Process, "npm run dev");
        act.command = Some("npm run dev -- --port 5173".into());
        act.append_output("  VITE ready in 200ms\n  Local: http://localhost:5173/\n");
        infer_dev_server(&mut act);
        assert_eq!(act.kind, ActivityKind::DevServer);
        assert_eq!(act.confidence, ActivityConfidence::Inferred);
        assert_eq!(act.url.as_deref(), Some("http://localhost:5173/"));
        assert_eq!(act.port, Some(5173));
    }

    #[test]
    fn dev_server_inference_leaves_plain_commands_alone() {
        let mut act = ActivityInfo::new("codex:cmd-2", "codex", ActivityKind::Process, "ls");
        act.command = Some("ls -la".into());
        infer_dev_server(&mut act);
        assert_eq!(act.kind, ActivityKind::Process);
        assert_eq!(act.confidence, ActivityConfidence::Reported);
        assert!(act.url.is_none());
    }

    #[test]
    fn provider_status_words_map_onto_universal_states() {
        assert_eq!(
            ActivityStatus::from_provider("inProgress", ActivityStatus::Queued),
            ActivityStatus::Running
        );
        assert_eq!(
            ActivityStatus::from_provider("pendingInit", ActivityStatus::Running),
            ActivityStatus::Queued
        );
        assert_eq!(
            ActivityStatus::from_provider("errored", ActivityStatus::Running),
            ActivityStatus::Failed
        );
        assert_eq!(
            ActivityStatus::from_provider("somethingNew", ActivityStatus::Waiting),
            ActivityStatus::Waiting
        );
        // A collab agent Codex can no longer find must not read as
        // running forever.
        assert_eq!(
            ActivityStatus::from_provider("notFound", ActivityStatus::Running),
            ActivityStatus::Stopped
        );
    }
    #[test]
    fn an_inferred_dev_server_survives_a_later_generic_update() {
        let mut current =
            ActivityInfo::new("id-1", "codex", ActivityKind::DevServer, "npm run dev");
        current.confidence = ActivityConfidence::Inferred;
        current.command = Some("npm run dev".into());
        current.status = ActivityStatus::Running;
        // A completion snapshot with no output and a generic kind.
        let mut fresh = ActivityInfo::new("id-1", "codex", ActivityKind::Process, "npm run dev");
        fresh.status = ActivityStatus::Completed;
        fresh.exit_code = Some(0);
        current.merge(fresh);
        assert_eq!(current.kind, ActivityKind::DevServer);
        assert_eq!(current.confidence, ActivityConfidence::Inferred);
        assert_eq!(current.status, ActivityStatus::Completed);
    }

    #[test]
    fn a_generic_process_upgrades_to_an_inferred_dev_server() {
        let mut current = ActivityInfo::new("id-1", "codex", ActivityKind::Process, "npm run dev");
        current.status = ActivityStatus::Running;
        current.command = Some("npm run dev".into());
        // Output now announces the server: the fresh snapshot is inferred.
        let mut fresh = ActivityInfo::new("id-1", "codex", ActivityKind::DevServer, "npm run dev");
        fresh.confidence = ActivityConfidence::Inferred;
        fresh.command = Some("npm run dev".into());
        fresh.output = "Local: http://localhost:5173/".into();
        current.merge(fresh);
        assert_eq!(current.kind, ActivityKind::DevServer);
        assert_eq!(current.confidence, ActivityConfidence::Inferred);
        assert_eq!(current.output, "Local: http://localhost:5173/");
    }

    #[test]
    fn a_background_task_also_upgrades_to_an_inferred_dev_server() {
        let mut current =
            ActivityInfo::new("id-1", "claude", ActivityKind::BackgroundTask, "sleep");
        let mut fresh = ActivityInfo::new("id-1", "claude", ActivityKind::DevServer, "vite");
        fresh.confidence = ActivityConfidence::Inferred;
        current.merge(fresh);
        assert_eq!(current.kind, ActivityKind::DevServer);
    }

    #[test]
    fn a_subagent_kind_is_sticky_against_generic_snapshots() {
        let mut current = ActivityInfo::new("id-1", "claude", ActivityKind::Subagent, "Research");
        let fresh = ActivityInfo::new("id-1", "claude", ActivityKind::BackgroundTask, "Research");
        current.merge(fresh);
        assert_eq!(current.kind, ActivityKind::Subagent);
        assert_eq!(current.confidence, ActivityConfidence::Reported);
    }

    #[test]
    fn stopped_and_interrupted_activities_revive_on_a_fresh_active_report() {
        for (terminal, label) in [
            (ActivityStatus::Stopped, "stopped"),
            (ActivityStatus::Interrupted, "interrupted"),
        ] {
            let mut current = activity();
            current.status = terminal;
            current.completed_at_ms = Some(1_700_000_100_000);
            current.error = Some(format!("ended ({label})"));
            let mut fresh = activity();
            fresh.status = ActivityStatus::Running;
            current.merge(fresh);
            assert_eq!(current.status, ActivityStatus::Running, "{label}");
            assert_eq!(current.completed_at_ms, None, "{label}");
            assert_eq!(current.error, None, "{label}");
        }
    }

    #[test]
    fn genuinely_finished_activities_do_not_revive_from_stale_active_snapshots() {
        for terminal in [
            ActivityStatus::Completed,
            ActivityStatus::Failed,
            ActivityStatus::Cancelled,
        ] {
            let mut current = activity();
            current.status = terminal;
            current.completed_at_ms = Some(1_700_000_100_000);
            let fresh = activity();
            assert_eq!(fresh.status, ActivityStatus::Running);
            current.merge(fresh);
            assert_eq!(current.status, terminal);
            assert_eq!(current.completed_at_ms, Some(1_700_000_100_000));
        }
    }
}
