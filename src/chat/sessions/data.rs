use super::{
    ChatStore, ConversationRow, ExecutionRecord, ExecutionState, Glyph, HarnessKind,
    ProviderParticipation, Rgba, Section, SessionLiveStatus, Standing, color, display_model_name,
    model_label, when,
};

use agent::activity::{ActivityInfo, ActivityKind};
use agent::events::{ErrorCategory, TranscriptEntry};
use gpui_kit::{App, SharedString};

use crate::chat::drafts;
use crate::chat::store::{DelegationPhase, DelegationSummary, LiveSession};
use crate::chat::ui::activity::{self, one_line};

/// Owned row data gathered from the store before the row builders borrow
/// `cx` mutably.
#[derive(Clone)]
pub(super) struct RowData {
    pub(super) id: String,
    pub(super) title: String,
    /// How far it got, which decides how it goes away.
    pub(super) standing: Standing,
    /// It was used before, and something waits in its composer.
    pub(super) unsent: bool,
    /// Its model, and so its agent, is still to be picked.
    pub(super) unpicked: bool,
    /// Putting it away would stop its agent.
    pub(super) stops_work: bool,
    pub(super) provider: HarnessKind,
    pub(super) participations: Vec<ProviderParticipation>,
    pub(super) execution: Option<ExecutionRecord>,
    pub(super) live_status: SessionLiveStatus,
    pub(super) last_activity: i64,
    pub(super) snoozed_until: Option<i64>,
    pub(super) archived_at: Option<i64>,
    pub(super) done_at: Option<i64>,
    pub(super) deleted_at: Option<i64>,
    /// Background work still running while the main turn is not: how
    /// many activities, and when the oldest of them started (Unix ms).
    pub(super) waiting_on: Option<(usize, Option<i64>)>,
    /// The one such activity's title, when there is only one.
    pub(super) waiting_title: Option<String>,
    /// The completed execution already opened by the user, if any.
    pub(super) seen_execution_id: Option<i64>,
    /// The worktree it works in, when that isn't the project's own folder.
    pub(super) worktree: Option<SharedString>,
    /// The model's name, when known.
    pub(super) model: Option<String>,
    /// What the running turn is doing right now.
    pub(super) doing: Option<(Glyph, String)>,
    /// The sub-agents still working, oldest first.
    pub(super) agents: Vec<AgentLine>,
    /// Delegated sub-agents of this chat, for status and tray-like rows.
    pub(super) delegation: DelegationSummary,
    /// The permission it waits on, to answer from the row.
    pub(super) asks: Option<String>,
    /// Whether there is a message to send again after a failure.
    pub(super) can_retry: bool,
}

/// One working sub-agent under a row.
#[derive(Clone)]
pub(super) struct AgentLine {
    pub(super) id: String,
    pub(super) glyph: Glyph,
    /// Provider mark for a delegated sub-agent; native activities use `glyph`.
    pub(super) provider: Option<HarnessKind>,
    pub(super) title: String,
    /// When it started, Unix seconds.
    pub(super) since: Option<i64>,
    /// A short state word for a delegated child, such as "Queued".
    pub(super) state: Option<String>,
}

/// What a running turn's newest entry says it is doing.
fn doing_now(live: &LiveSession) -> (Glyph, String) {
    if !live.streaming_text.is_empty() {
        return (Glyph::Stream, "Writing the reply".to_owned());
    }
    match live.entries.last() {
        Some(TranscriptEntry::Tool {
            name,
            ok: None,
            summary,
            ..
        }) if live.streaming_thinking.is_empty() => activity::doing(name, summary),
        _ => (Glyph::Think, "Thinking".to_owned()),
    }
}

/// What a sub-agent does now, from its newest tool call.
fn agent_line(info: &ActivityInfo) -> AgentLine {
    let glyph = info.tools.last().map_or(Glyph::Think, |tool| {
        activity::doing(&tool.name, &tool.summary).0
    });
    AgentLine {
        id: info.id.clone(),
        glyph,
        provider: None,
        title: one_line(&info.title),
        since: info.started_at_ms.map(|started| started / 1000),
        state: None,
    }
}

/// A delegated child line for the sidebar row.
fn delegation_line(run: &crate::chat::store::DelegationRun) -> AgentLine {
    let glyph = match run.phase {
        DelegationPhase::Queued => Glyph::Queued,
        DelegationPhase::WaitingUser => Glyph::Paused,
        _ => Glyph::Think,
    };
    AgentLine {
        id: format!("delegation:{}", run.record.id),
        glyph,
        provider: run.provider(),
        title: format!("{} · {}", run.provider_label(), run.record.title),
        since: run.record.started_at.or(Some(run.record.created_at)),
        state: Some(run.phase.word().to_owned()),
    }
}

/// A permission as the row asks it. Some providers send a sentence, some
/// only the tool's name.
fn asked(title: &str) -> String {
    let title = one_line(title.trim_end_matches(['?', '.']));
    if title.contains(' ') {
        format!("{title}?")
    } else {
        format!("Allow {title}?")
    }
}

impl RowData {
    pub(super) fn from_row(store: &ChatStore, row: &ConversationRow, now: i64, cx: &App) -> Self {
        let record = &row.record;
        let standing = store.standing_of(row, cx);
        // A draft goes by what is in it, unless the user named it.
        let draft = (standing == Standing::Draft && !record.title_locked)
            .then(|| drafts::get(&record.id, cx))
            .flatten()
            .map(drafts::Draft::label);
        let live = store.live(&record.id);
        let title = draft
            .or_else(|| store.shown_title(&record.id, cx))
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| {
                if record.title.trim().is_empty() {
                    "Untitled".to_owned()
                } else {
                    record.title.clone()
                }
            });
        let execution = live
            .and_then(|live| live.execution.clone())
            .or_else(|| row.execution.clone());
        let live_status = live
            .map(|live| live.status.clone())
            .unwrap_or(SessionLiveStatus::Idle);
        // Expired timed snoozes count as snoozed only until the ticker
        // clears them; a stale timestamp already in the past is not shown.
        let snoozed_until = record
            .snoozed_until
            .filter(|&until| until == 0 || until > now);
        let delegation = store.delegation_summary(&record.id);
        let active: Vec<&ActivityInfo> = live
            .map(|live| live.activities.iter())
            .into_iter()
            .flatten()
            .filter(|activity| activity.status.is_active())
            .collect();
        let active_delegations: Vec<&crate::chat::store::DelegationRun> = delegation
            .runs
            .iter()
            .filter(|run| run.phase.is_active())
            .collect();
        let active_count = active.len() + active_delegations.len();
        let waiting_on = (active_count > 0).then(|| {
            let oldest = active
                .iter()
                .filter_map(|activity| activity.started_at_ms)
                .chain(active_delegations.iter().filter_map(|run| {
                    run.record
                        .started_at
                        .or(Some(run.record.created_at))
                        .map(|at| at * 1000)
                }))
                .min();
            (active_count, oldest)
        });
        let waiting_title = match (active.as_slice(), active_delegations.as_slice()) {
            ([only], []) => Some(
                match only
                    .command
                    .as_deref()
                    .filter(|command| !command.trim().is_empty())
                {
                    Some(command) => activity::command_words(command),
                    None => one_line(&only.title),
                },
            ),
            ([], [only]) => Some(only.label()),
            _ => None,
        };
        let mut agents: Vec<AgentLine> = active
            .iter()
            .filter(|activity| activity.kind == ActivityKind::Subagent)
            .map(|activity| agent_line(activity))
            .collect();
        agents.extend(active_delegations.iter().map(|run| delegation_line(run)));
        let model = live
            .and_then(|live| live.model.as_ref())
            .map(|model| display_model_name(&model.name))
            .or_else(|| record.model.as_ref().map(model_label))
            .filter(|label| !label.is_empty());
        let unpicked = standing != Standing::Started && store.needs_model(&record.id);
        let model = model.filter(|_| !unpicked);
        let failed = execution
            .as_ref()
            .is_some_and(|execution| execution.state == ExecutionState::Failed);
        Self {
            id: record.id.clone(),
            title,
            standing,
            unsent: standing == Standing::Started
                && record.deleted_at.is_none()
                && drafts::get(&record.id, cx).is_some(),
            unpicked,
            stops_work: store.stops_work(&record.id),
            provider: live
                .map(|live| live.harness)
                .or_else(|| HarnessKind::from_id(&record.active_provider))
                .unwrap_or_else(|| store.default_provider()),
            participations: row.participations.clone(),
            execution,
            live_status,
            last_activity: record.last_activity_at,
            snoozed_until,
            archived_at: record.archived_at,
            done_at: record.done_at,
            deleted_at: record.deleted_at,
            waiting_on,
            waiting_title,
            worktree: store.worktree_of(&record.id),
            model,
            doing: live.map(doing_now),
            agents,
            delegation,
            asks: live
                .and_then(LiveSession::pending_permission)
                .map(|request| request.id.clone()),
            can_retry: failed && store.last_message(&record.id).is_some(),
            seen_execution_id: live.map_or(record.seen_execution_id, |live| live.seen_execution_id),
        }
    }

    /// Whether its last turn is over, nothing goes on in it and the user hasn't
    /// put it away.
    pub(super) fn finished(&self) -> bool {
        !self.working()
            && self.deleted_at.is_none()
            && self.done_at.is_none()
            && self.archived_at.is_none()
            && self
                .execution
                .as_ref()
                .is_some_and(|execution| !execution.state.is_active())
    }

    fn working(&self) -> bool {
        self.deleted_at.is_none()
            && self.done_at.is_none()
            && self.snoozed_until.is_none()
            && self.archived_at.is_none()
            && (self
                .execution
                .as_ref()
                .is_some_and(|execution| execution.state.is_active())
                || !matches!(self.live_status, SessionLiveStatus::Idle)
                // A finished turn waiting on a subagent or background
                // task stays working instead of bouncing to inactive.
                || self.waiting_on.is_some())
    }
}

/// How many of `rows` have something typed in them that wasn't sent.
pub(super) fn unsent_in(rows: &[RowData]) -> usize {
    rows.iter()
        .filter(|row| row.unsent || (row.standing == Standing::Draft && row.deleted_at.is_none()))
        .count()
}

/// The openAE section a conversation belongs to.
pub(super) fn section_of(row: &RowData) -> Section {
    if row.deleted_at.is_some() {
        Section::Trash
    } else if row.snoozed_until.is_some() {
        Section::Snoozed
    } else if row.archived_at.is_some() {
        Section::Archived
    } else if row.done_at.is_some() {
        Section::Done
    } else if row.working() {
        Section::Working
    } else {
        Section::Inactive
    }
}

/// What a row's thread is doing or needs, which decides its glyph, color
/// and wash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Working,
    /// The turn is over but sub-agents or background tasks are not.
    Waiting,
    NeedsInput,
    Limit,
    Retrying,
    Failed,
    Queued,
    /// Finished, and not looked at since.
    Done,
    Interrupted,
    Snoozed,
    /// Something is typed in it that wasn't sent, and nothing else goes on.
    Draft,
    /// Nothing to say.
    Rest,
}

impl State {
    /// Rows that ask for nothing step back.
    pub(super) fn is_quiet(self) -> bool {
        matches!(self, Self::Interrupted | Self::Snoozed | Self::Rest)
    }

    /// Whether the words move while the state lasts.
    pub(super) fn is_moving(self) -> bool {
        matches!(self, Self::Working | Self::Waiting | Self::Retrying)
    }
}

/// How a row shows its [`State`].
pub(super) struct Face {
    pub(super) state: State,
    pub(super) glyph: Glyph,
    pub(super) tint: Rgba,
    /// The second line.
    pub(super) words: String,
    /// When what is going on started, for a running clock.
    pub(super) since: Option<i64>,
    pub(super) tooltip: String,
}

/// What is left of a pause, to the minute: nothing redraws a resting row
/// every second.
fn time_left(seconds: i64) -> String {
    let minutes = (seconds + 59) / 60;
    match minutes {
        ..=1 => "1m".to_owned(),
        2..=59 => format!("{minutes}m"),
        _ => format!("{}h", (minutes + 59) / 60),
    }
}

/// A usage limit's usual length, for how full its clock starts.
const LIMIT_WINDOW: f32 = 5. * 3600.;

/// A limit that ends at `resets_at`, when the provider said so.
fn limit_face(resets_at: Option<i64>, detail: &str, now: i64) -> Face {
    let left = resets_at.map(|at| (at - now).max(0));
    let words = match left {
        Some(left) => format!("Limit hit · resets {}", when::elapsed(left)),
        None => "Limit hit".to_owned(),
    };
    Face {
        state: State::Limit,
        glyph: Glyph::Limit(left.map_or(1., |left| left as f32 / LIMIT_WINDOW)),
        tint: color::warning(),
        words,
        since: None,
        tooltip: detail.to_owned(),
    }
}

fn is_limit(category: ErrorCategory) -> bool {
    matches!(
        category,
        ErrorCategory::RateLimit | ErrorCategory::UsageLimit
    )
}

/// The turn is over, and work it started is not.
fn waiting_face(row: &RowData) -> Option<Face> {
    let (count, oldest_ms) = row.waiting_on?;
    let agents = row.agents.len();
    let words = match (agents, &row.waiting_title) {
        (0, Some(title)) if count == 1 => format!("Running {title}"),
        (1, Some(title)) => format!("Waiting on {title}"),
        (1, _) => "Waiting on 1 agent".to_owned(),
        (0, _) => format!("Waiting on {count} tasks"),
        (agents, _) => format!("Waiting on {agents} agents"),
    };
    Some(Face {
        state: State::Waiting,
        glyph: Glyph::Waiting,
        tint: color::success(),
        tooltip: format!(
            "The turn is over; {count} background {} still going",
            if count == 1 { "task is" } else { "tasks are" }
        ),
        words,
        since: oldest_ms.map(|started| started / 1000),
    })
}

/// How `row` looks now: snooze first, then the newest execution's state,
/// then a live provider status when no execution was recorded.
pub(super) fn face(row: &RowData, now: i64) -> Face {
    let plain = |state: State, glyph: Glyph, tint: Rgba, words: &str, tooltip: &str| Face {
        state,
        glyph,
        tint,
        words: words.to_owned(),
        since: None,
        tooltip: tooltip.to_owned(),
    };
    let filed = row.deleted_at.is_some() || row.done_at.is_some() || row.archived_at.is_some();
    let rest = || {
        let words = match &row.model {
            Some(model) => format!("{} · {model}", row.provider.label()),
            None if row.unpicked => "No model picked".to_owned(),
            None => row.provider.label().to_owned(),
        };
        let draft = if row.unsent {
            Some(("Unsent", "You typed something here and didn't send it"))
        } else {
            (row.standing == Standing::Draft && !filed).then_some(("Draft", "Not sent yet"))
        };
        if let Some((name, tooltip)) = draft {
            return plain(
                State::Draft,
                Glyph::Draft,
                color::draft(),
                &format!("{name} · {}", row.model.as_ref().unwrap_or(&words)),
                tooltip,
            );
        }
        plain(
            State::Rest,
            Glyph::Paused,
            color::text_tertiary(),
            &words,
            &when::ago((now - row.last_activity).max(0)),
        )
    };
    if filed {
        return rest();
    }
    if let Some(until) = row.snoozed_until {
        let words = if until == 0 {
            "Paused until you resume it".to_owned()
        } else {
            format!("Paused for {}", time_left(until - now))
        };
        return plain(
            State::Snoozed,
            Glyph::Paused,
            color::text_tertiary(),
            &words,
            &words,
        );
    }
    // A delegated child waiting for the user outranks everything else in
    // this chat: without an answer it cannot go on. A wait tool in flight
    // outranks the parent's own working state, because nothing is being
    // generated while it waits.
    if let Some(run) = &row.delegation.needs_user {
        let (state, glyph, tint, words) = match run.held.as_ref() {
            Some(agent::events::HeldRequest::Question(_)) => (
                State::NeedsInput,
                Glyph::Ask,
                color::info(),
                format!(
                    "{} has a question · {}",
                    run.provider_label(),
                    run.record.title
                ),
            ),
            _ => (
                State::NeedsInput,
                Glyph::Permission,
                color::permission(),
                format!(
                    "{} needs approval · {}",
                    run.provider_label(),
                    run.record.title
                ),
            ),
        };
        return Face {
            state,
            glyph,
            tint,
            words,
            since: None,
            tooltip: "A delegated sub-agent is waiting for your answer".to_owned(),
        };
    }
    if let Some(wait) = &row.delegation.wait {
        let who = if wait.labels.len() == 1 {
            wait.labels[0].clone()
        } else {
            format!(
                "{} +{} more",
                wait.labels.first().cloned().unwrap_or_default(),
                wait.labels.len() - 1
            )
        };
        return Face {
            state: State::Waiting,
            glyph: Glyph::Waiting,
            tint: color::success(),
            words: format!("Waiting on {who}"),
            since: Some(wait.since_ms / 1000),
            tooltip: format!("Waiting on {}", wait.labels.join(", ")),
        };
    }
    // A question outranks the turn it holds up, a limit the turn it stops.
    match &row.live_status {
        SessionLiveStatus::WaitingPermission(request) => {
            return plain(
                State::NeedsInput,
                Glyph::Permission,
                color::permission(),
                &asked(&request.title),
                "The agent is waiting for your permission",
            );
        }
        SessionLiveStatus::WaitingAnswer(_) => {
            return plain(
                State::NeedsInput,
                Glyph::Ask,
                color::info(),
                "Has a question for you",
                "The agent is waiting for your answer",
            );
        }
        SessionLiveStatus::Retrying {
            message,
            resets_at,
            category,
            attempt,
            ..
        } => {
            if is_limit(*category) {
                return limit_face(resets_at.map(|at| at as i64), message, now);
            }
            return plain(
                State::Retrying,
                Glyph::Spin,
                color::warning(),
                &format!("Trying again · attempt {attempt}"),
                message,
            );
        }
        SessionLiveStatus::Idle | SessionLiveStatus::Running => {}
    }
    let working = |since: Option<i64>| {
        let (glyph, words) = row
            .doing
            .clone()
            .unwrap_or_else(|| (Glyph::Think, "Thinking".to_owned()));
        Face {
            state: State::Working,
            glyph,
            tint: color::success(),
            tooltip: words.clone(),
            words,
            since,
        }
    };
    let Some(execution) = &row.execution else {
        return match row.live_status {
            SessionLiveStatus::Running => working(None),
            _ => waiting_face(row).unwrap_or_else(rest),
        };
    };
    match execution.state {
        ExecutionState::Running => {
            working(Some(execution.started_at.unwrap_or(execution.created_at)))
        }
        ExecutionState::Queued => plain(
            State::Queued,
            Glyph::Queued,
            color::text_tertiary(),
            "Queued",
            "Waiting for the provider to start",
        ),
        ExecutionState::WaitingForInput => plain(
            State::NeedsInput,
            Glyph::Ask,
            color::info(),
            "Needs your input",
            "The agent is waiting for your answer",
        ),
        ExecutionState::Failed => {
            let error = execution.error.as_deref().unwrap_or("It didn't say why");
            let category = agent::events::classify_error(error, None);
            if is_limit(category) {
                return limit_face(None, error, now);
            }
            let title = crate::chat::ui::transcript::error_copy(category).0;
            plain(State::Failed, Glyph::Error, color::danger(), title, error)
        }
        ExecutionState::Interrupted => plain(
            State::Interrupted,
            Glyph::Stopped,
            color::text_tertiary(),
            "Interrupted",
            "The turn was stopped",
        ),
        ExecutionState::Completed => {
            // Work still going outranks the check.
            if let Some(waiting) = waiting_face(row) {
                return waiting;
            }
            // Opening the conversation acknowledged this completion.
            if row.seen_execution_id == Some(execution.id) {
                return rest();
            }
            let finished = execution.finished_at.unwrap_or(execution.created_at);
            let took = finished - execution.started_at.unwrap_or(execution.created_at);
            plain(
                State::Done,
                Glyph::Done,
                color::done(),
                &format!("Finished in {}", when::elapsed(took)),
                &format!("The agent finished {}", when::ago((now - finished).max(0))),
            )
        }
    }
}
