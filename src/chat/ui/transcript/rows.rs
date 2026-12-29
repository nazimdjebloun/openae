//! The rows of a conversation: what the live session becomes on screen, and
//! the keys and fingerprints that tell the virtual list what changed.

use std::hash::{Hash as _, Hasher as _};
use std::sync::Arc;

use agent::activity::{ActivityInfo, ActivityKind, ActivityStatus};
use agent::asked::split_asked;
use agent::events::{ErrorCategory, LimitWarning, SessionLiveStatus, TranscriptEntry};

use host::steps::COMPACTION;
use sessions::HandoffRecord;

use crate::chat::store::{ErrorLine, HarnessKind, LiveSession, NoticeLine};
use crate::chat::ui::activity::{self, ActivityGroup, ActivityTool, ToolState};
use crate::chat::ui::activity_monitor;
use crate::chat::ui::from_chat::{Sender, from_chat};
use crate::ui::glyph::Glyph;

/// One row of the conversation, derived from the live session each frame.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatRow {
    /// The chat moved to another agent, with what that one was given.
    Handoff(Arc<HandoffRecord>),
    /// A message the person sent.
    User {
        text: String,
        /// Its stored row, for a link to it.
        message: Option<i64>,
    },
    /// A message the agent of another chat wrote.
    FromChat { from: Sender, text: String },
    /// A markdown reply from the agent, complete or still streaming.
    Assistant {
        text: String,
        streaming: bool,
        /// Its stored row, the first of them when it is several.
        message: Option<i64>,
    },
    /// One compact activity group: consecutive tool calls and reasoning steps.
    Activity(ActivityGroup),
    /// The sub-agents and background work one step started.
    Agents(AgentsBlock),
    /// A quiet status line.
    Notice(NoticeLine),
    /// Where the agent shortened its own session, and how that went.
    Compacted {
        id: String,
        state: ToolState,
        /// Why it failed, when it did.
        why: String,
    },
    /// Between the message that began a long turn and what is loaded of it.
    Earlier,
    /// A usage limit of the provider's is nearly used up.
    Limit(HarnessKind, LimitWarning),
    /// A failed turn or provider error, shown as an expandable card.
    Error(ErrorLine),
    /// The provider is retrying after a stop or rate limit.
    Retry {
        attempt: u64,
        message: String,
        reason: Option<String>,
        link: Option<String>,
        resets_at: Option<f64>,
        category: ErrorCategory,
    },
    /// A live, non-reasoning state line while the agent is working.
    Working { kind: WorkingKind },
}

/// Sub-agents and background work, in the order they started.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentsBlock {
    /// Stable key for the block's fold state.
    pub key: String,
    pub agents: Vec<AgentStep>,
}

impl AgentsBlock {
    pub fn working(&self) -> usize {
        self.agents
            .iter()
            .filter(|agent| agent.status.is_active())
            .count()
    }
}

/// One sub-agent or background task as the transcript shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentStep {
    pub id: String,
    pub title: String,
    pub kind: ActivityKind,
    pub status: ActivityStatus,
    /// What it does now, or what is known about it.
    pub detail: String,
    /// The provider the agent runs on, for a delegated sub-agent.
    pub provider: Option<HarnessKind>,
    /// The glyph of what it does now.
    pub glyph: Glyph,
    pub started_at_ms: Option<i64>,
    pub completed_at_ms: Option<i64>,
}

impl AgentStep {
    pub fn new(info: &ActivityInfo) -> Self {
        let title = activity::one_line(&info.title);
        let provider = info
            .id
            .starts_with(crate::chat::store::DELEGATION_ACTIVITY_PREFIX)
            .then(|| HarnessKind::from_id(&info.provider))
            .flatten();
        let doing = info
            .tools
            .last()
            .filter(|_| info.status.is_active())
            .map(|tool| activity::doing(&tool.name, &tool.summary));
        let (glyph, detail) = match doing {
            Some(doing) => doing,
            None => {
                let glyph = match info.kind {
                    ActivityKind::Subagent => Glyph::Think,
                    _ => Glyph::Run,
                };
                let failure = info
                    .error
                    .as_deref()
                    .filter(|_| info.status == ActivityStatus::Failed)
                    .map(activity::one_line);
                let detail = failure
                    .or_else(|| activity_monitor::strip_meta(info))
                    .unwrap_or_default();
                (glyph, activity::beyond_title(&title, detail))
            }
        };
        // A delegated sub-agent's main-chat line names the provider and
        // effort the user chose; its live tool activity stays in the child's
        // own panel.
        let detail = match provider {
            Some(kind) => {
                let effort = info.effort.as_deref().unwrap_or("default");
                match info.model.as_deref().filter(|model| !model.is_empty()) {
                    Some(model) => format!("{} · {model} · {effort}", kind.label()),
                    None => format!("{} · {effort}", kind.label()),
                }
            }
            None => detail,
        };
        Self {
            id: info.id.clone(),
            title,
            kind: info.kind,
            status: info.status,
            detail,
            provider,
            glyph,
            started_at_ms: info.started_at_ms,
            completed_at_ms: info.completed_at_ms,
        }
    }

    /// How long it has been going, or took.
    pub fn seconds(&self, now_ms: i64) -> Option<i64> {
        let started = self.started_at_ms?;
        let end = self.completed_at_ms.unwrap_or(now_ms);
        // Ended, but nobody said when: no time rather than a growing one.
        (self.status.is_active() || self.completed_at_ms.is_some())
            .then_some((end - started).max(0) / 1000)
    }
}

/// The concise activity label shown while a turn is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkingKind {
    Waiting,
    Analyzing,
    Writing,
}

impl WorkingKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Preparing response",
            Self::Analyzing => "Analyzing your request",
            Self::Writing => "Writing response",
        }
    }
}

/// Builds the transcript's rows from the live session. No raw reasoning text
/// leaves this function; only the count of reasoning blocks is kept.
pub fn build_rows(live: &LiveSession) -> Vec<ChatRow> {
    let turn_active = !matches!(live.status, SessionLiveStatus::Idle);
    let turn_start = turn_start(live);
    let entries = &live.entries;
    // Work that no step in sight started goes with the turn it began in.
    let mut unplaced: Vec<&ActivityInfo> = live
        .activities
        .iter()
        .chain(live.delegated.iter())
        .collect();
    let mut turns: Vec<Turn> = Vec::new();
    let mut rows = Vec::new();
    let mut index = 0usize;
    // A message that didn't go out brings it again.
    let mut last_switch = None;
    let mut lines = Lines::of(live);
    if let Some(began) = &live.began {
        turns.push(Turn {
            start: 0,
            row: 0,
            message: Some(began.id),
            from_ms: Some(began.created_at * 1000),
        });
        rows.push(said(&began.text, Some(began.id)));
        rows.push(ChatRow::Earlier);
    }

    while let Some(entry) = entries.get(index) {
        rows.extend(lines.up_to(index));
        match entry {
            TranscriptEntry::User { text } => {
                let start = rows.len();
                if let Some(switch) = live.brought_by(index)
                    && last_switch.replace(switch.id) != Some(switch.id)
                {
                    rows.push(ChatRow::Handoff(switch.clone()));
                }
                turns.push(Turn {
                    start,
                    row: rows.len(),
                    message: live.persisted.get(index).copied().flatten(),
                    from_ms: live.said_at_ms(index),
                });
                rows.push(said(text, live.persisted.get(index).copied().flatten()));
                index += 1;
            }
            TranscriptEntry::AssistantText { text } => {
                // Some providers split a reply into adjacent text blocks;
                // render them as one continuous markdown message.
                let message = live.persisted.get(index).copied().flatten();
                let mut merged = text.clone();
                let mut next = index + 1;
                while let Some(TranscriptEntry::AssistantText { text: more }) = entries.get(next)
                    && !lines.is_at(next)
                    && !live.starts_page(next)
                {
                    merged.push_str("\n\n");
                    merged.push_str(more);
                    next += 1;
                }
                rows.push(ChatRow::Assistant {
                    text: merged,
                    streaming: false,
                    message,
                });
                index = next;
            }
            TranscriptEntry::Tool {
                id,
                name,
                ok,
                summary,
            } if name == COMPACTION => {
                rows.push(ChatRow::Compacted {
                    id: id.clone(),
                    state: ToolState::of(*ok, turn_active && index >= turn_start),
                    why: split_asked(summary).1.trim().to_owned(),
                });
                index += 1;
            }
            TranscriptEntry::Reasoning { .. } | TranscriptEntry::Tool { .. } => {
                let first_entry = index;
                let mut group = ActivityGroup::new(format!("reasoning-{first_entry}"));
                let mut has_tools = false;
                while let Some(entry) = entries.get(index)
                    && (index == first_entry || (!lines.is_at(index) && !live.starts_page(index)))
                {
                    match entry {
                        TranscriptEntry::Tool { name, .. } if name == COMPACTION => break,
                        TranscriptEntry::Reasoning { .. } => {
                            group.push_thought();
                            index += 1;
                        }
                        TranscriptEntry::Tool {
                            id,
                            name,
                            ok,
                            summary,
                        } => {
                            if !has_tools {
                                group.key = if id.is_empty() {
                                    format!("activity-{first_entry}")
                                } else {
                                    format!("tool-group-{id}")
                                };
                                has_tools = true;
                            }
                            let tool_key = if id.is_empty() {
                                format!("{}:{}", group.key, group.tools.len())
                            } else {
                                id.clone()
                            };
                            group.push_tool(ActivityTool::new(
                                tool_key,
                                name.clone(),
                                summary.clone(),
                                *ok,
                                turn_active && index >= turn_start,
                            ));
                            index += 1;
                        }
                        _ => break,
                    }
                }
                let started = |info: &&ActivityInfo| {
                    info.parent_id
                        .as_deref()
                        .is_some_and(|parent| group.tools.iter().any(|tool| tool.key == parent))
                };
                let (placed, rest) = unplaced.into_iter().partition::<Vec<_>, _>(started);
                unplaced = rest;
                // A command that is a step of its own is in the group
                // already. It is worth a second line only when it goes on
                // after its turn.
                unplaced.retain(|info| {
                    let step = group
                        .tools
                        .iter()
                        .find(|tool| info.native_id.as_deref() == Some(tool.key.as_str()));
                    step.is_none_or(|step| info.status.is_active() && !step.state.is_running())
                });
                let agents = agents_block(format!("agents:{}", group.key), &placed);
                rows.push(ChatRow::Activity(group));
                rows.extend(agents);
            }
        }
    }

    place_in_turns(live, &turns, &unplaced, &mut rows);
    // What came last, before anything that is still being said.
    rows.extend(lines.up_to(usize::MAX));

    if !live.streaming_text.is_empty() {
        rows.push(ChatRow::Assistant {
            text: live.streaming_text.clone(),
            streaming: true,
            message: None,
        });
    }
    for text in live.waiting_messages() {
        rows.push(said(text, None));
    }

    if let SessionLiveStatus::Retrying {
        attempt,
        message,
        reason,
        link,
        resets_at,
        category,
    } = &live.status
    {
        rows.push(ChatRow::Retry {
            attempt: *attempt,
            message: message.clone(),
            reason: reason.clone(),
            link: link.clone(),
            resets_at: *resets_at,
            category: *category,
        });
    }

    for limit in &live.limits {
        rows.push(ChatRow::Limit(live.harness, limit.clone()));
    }

    if matches!(live.status, SessionLiveStatus::Running) {
        let has_running_tool = rows.iter().any(|row| match row {
            ChatRow::Activity(group) => group.is_running(),
            ChatRow::Compacted { state, .. } => state.is_running(),
            _ => false,
        });
        if !live.streaming_text.is_empty() {
            rows.push(ChatRow::Working {
                kind: WorkingKind::Writing,
            });
        } else if !live.streaming_thinking.is_empty() {
            rows.push(ChatRow::Working {
                kind: WorkingKind::Analyzing,
            });
        } else if !has_running_tool {
            rows.push(ChatRow::Working {
                kind: WorkingKind::Waiting,
            });
        }
    }

    rows
}

/// The notices and errors of a conversation, handed out where they came.
struct Lines<'a> {
    notices: std::iter::Peekable<std::slice::Iter<'a, NoticeLine>>,
    errors: std::iter::Peekable<std::slice::Iter<'a, ErrorLine>>,
}

impl<'a> Lines<'a> {
    fn of(live: &'a LiveSession) -> Self {
        Self {
            notices: live.notices.iter().peekable(),
            errors: live.errors.iter().peekable(),
        }
    }

    /// Whether one belongs in front of entry `index`.
    fn is_at(&mut self, index: usize) -> bool {
        self.notices.peek().is_some_and(|line| line.at <= index)
            || self.errors.peek().is_some_and(|line| line.at <= index)
    }

    /// Those in front of entry `index` that weren't handed out yet.
    fn up_to(&mut self, index: usize) -> Vec<ChatRow> {
        let mut rows = Vec::new();
        while let Some(notice) = self.notices.next_if(|line| line.at <= index) {
            rows.push(ChatRow::Notice(notice.clone()));
        }
        while let Some(error) = self.errors.next_if(|line| line.at <= index) {
            rows.push(ChatRow::Error(error.clone()));
        }
        rows
    }
}

/// The row of what the agent was told: by the user, or by another agent.
fn said(text: &str, message: Option<i64>) -> ChatRow {
    match from_chat(text) {
        Some((from, text)) => ChatRow::FromChat {
            from,
            text: text.to_owned(),
        },
        None => ChatRow::User {
            text: text.to_owned(),
            message,
        },
    }
}

/// A message to the agent and what followed it.
struct Turn {
    /// The first row that belongs to it: the switch before the message, or
    /// the message.
    start: usize,
    /// The message's row.
    row: usize,
    /// Its stored id.
    message: Option<i64>,
    /// When it was sent, when that is known.
    from_ms: Option<i64>,
}

/// The entry the running turn starts at. What came before it is over, even a
/// step that never said how it ended.
fn turn_start(live: &LiveSession) -> usize {
    let Some(since) = live
        .execution
        .as_ref()
        .filter(|execution| execution.state.is_active())
        .map(|execution| execution.created_at * 1000)
    else {
        return 0;
    };
    // A message from another client was said before openAE heard of the turn.
    (0..live.entries.len())
        .rfind(|index| live.said_at_ms(*index).is_some_and(|said| said <= since))
        .unwrap_or(0)
}

/// Puts work that names no step in sight with the turn it began in: after
/// that turn's last step, before what was said once it was over. Work of a
/// turn that isn't loaded is left out, rather than shown under a message it
/// has nothing to do with; the activity panel has all of it.
fn place_in_turns(
    live: &LiveSession,
    turns: &[Turn],
    unplaced: &[&ActivityInfo],
    rows: &mut Vec<ChatRow>,
) {
    let timed = turns.iter().any(|turn| turn.from_ms.is_some());
    // Only the end of a long turn is loaded: what began since that turn did
    // is still its own.
    let newest_since = live
        .execution
        .as_ref()
        .map(|execution| execution.created_at * 1000);
    let mut by_turn: Vec<Vec<&ActivityInfo>> = vec![Vec::new(); turns.len().max(1)];
    let newest = by_turn.len() - 1;
    for info in unplaced {
        // A command that ended and that no step started is a step itself,
        // one that isn't loaded.
        let command = matches!(info.kind, ActivityKind::Process | ActivityKind::DevServer);
        if command && info.status.is_terminal() && info.parent_id.is_none() {
            continue;
        }
        let began = info.started_at_ms.or(info.completed_at_ms);
        let turn = match began {
            None => info.status.is_active().then_some(newest),
            Some(began) if timed => turns
                .iter()
                .rposition(|turn| turn.from_ms.is_some_and(|from| from <= began)),
            Some(began) => newest_since
                .is_none_or(|since| since <= began)
                .then_some(newest),
        };
        if let Some(turn) = turn {
            by_turn[turn].push(info);
        }
    }
    // From the last turn back, so the rows still to be used stay where they
    // are.
    for (index, activities) in by_turn.iter().enumerate().rev() {
        let from = turns.get(index).map_or(0, |turn| turn.row + 1);
        let to = turns.get(index + 1).map_or(rows.len(), |turn| turn.start);
        let at = rows[from..to]
            .iter()
            .rposition(|row| matches!(row, ChatRow::Activity(_) | ChatRow::Agents(_)))
            .map_or(to, |last| from + last + 1);
        let key = match turns.get(index).and_then(|turn| turn.message) {
            Some(message) => format!("agents-of:{message}"),
            None => "agents".to_owned(),
        };
        rows.splice(at..at, agents_block(key, activities));
    }
}

fn agents_block(key: String, activities: &[&ActivityInfo]) -> Option<ChatRow> {
    (!activities.is_empty()).then(|| {
        ChatRow::Agents(AgentsBlock {
            key,
            agents: activities.iter().map(|info| AgentStep::new(info)).collect(),
        })
    })
}

/// A stable identity for a row, used to diff the virtualized scroller.
#[cfg(test)]
pub fn row_key(row: &ChatRow, index: usize) -> String {
    match row {
        ChatRow::Handoff(switch) => format!("handoff:{}", switch.id),
        ChatRow::User { .. } => format!("user:{index}"),
        ChatRow::FromChat { .. } => format!("from-chat:{index}"),
        ChatRow::Assistant {
            streaming: true, ..
        } => format!("assistant-stream:{index}"),
        ChatRow::Assistant { .. } => format!("assistant:{index}"),
        ChatRow::Activity(group) => format!("activity:{index}:{}", group.key),
        ChatRow::Agents(block) => block.key.clone(),
        ChatRow::Notice(_) => format!("notice:{index}"),
        ChatRow::Compacted { id, .. } => format!("compacted:{id}"),
        ChatRow::Earlier => "earlier".to_owned(),
        ChatRow::Limit(_, warning) => format!("limit:{}", warning.limit),
        ChatRow::Error(_) => format!("error:{index}"),
        ChatRow::Retry { .. } => "retry".to_owned(),
        ChatRow::Working { kind } => format!("working:{kind:?}"),
    }
}

fn hash_text(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Marker identity of an assistant reply: its key is resolved against the row
/// before it so it survives streaming and prepended history alike.
const ASSISTANT_ROW: &str = "assistant";

/// A content-derived identity for a row that does not depend on its index,
/// so older history prepended above keeps every existing row's key.
fn row_base_identity(row: &ChatRow) -> String {
    match row {
        ChatRow::Handoff(switch) => format!("handoff:{}", switch.id),
        ChatRow::User { text, message } => match message {
            Some(id) => format!("user:{id}"),
            None => format!("user:{:x}", hash_text(text)),
        },
        ChatRow::FromChat { from, text } => {
            format!(
                "from-chat:{:x}",
                hash_text(&format!("{}{text}", from.title))
            )
        }
        // A reply keeps one identity while it streams and after it is whole,
        // resolved against the row before it in `stable_row_keys`.
        ChatRow::Assistant { .. } => ASSISTANT_ROW.to_owned(),
        ChatRow::Activity(group) => {
            // Tool groups keyed by a tool id are already stable. Groups
            // made only of reasoning blocks have an index-based key, so
            // derive one from their visible content instead.
            if group.key.starts_with("reasoning-") || group.key.starts_with("activity-") {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                group.summary().hash(&mut hasher);
                group.thoughts.hash(&mut hasher);
                group.tools.len().hash(&mut hasher);
                format!("activity:{:x}", hasher.finish())
            } else {
                format!("activity:{}", group.key)
            }
        }
        ChatRow::Agents(block) => block.key.clone(),
        ChatRow::Notice(notice) => format!("notice:{:x}", hash_text(&notice.text)),
        ChatRow::Compacted { id, .. } => format!("compacted:{id}"),
        ChatRow::Earlier => "earlier".to_owned(),
        ChatRow::Limit(_, warning) => format!("limit:{}", warning.limit),
        ChatRow::Error(error) => format!("error:{:x}", hash_text(&error_identity(error))),
        ChatRow::Retry { .. } => "retry".to_owned(),
        ChatRow::Working { kind } => format!("working:{kind:?}"),
    }
}

/// What tells the virtual list whether a row is the same one, and whether it
/// still reads the same. Making it reads all of the row's text, so a row that
/// didn't change keeps the one it has.
#[derive(Clone)]
pub struct RowMark {
    identity: String,
    pub fingerprint: u64,
}

impl RowMark {
    pub fn new(row: &ChatRow) -> Self {
        Self {
            identity: row_base_identity(row),
            fingerprint: row_fingerprint(row),
        }
    }
}

/// Stable per-row keys that survive prepending older messages. Duplicate
/// content gets an occurrence suffix. A reply is identified by the row before
/// it, so its key stays the same while it streams, when it finishes and when
/// older history is loaded above it.
pub fn stable_row_keys(marks: &[RowMark]) -> Vec<String> {
    const FIRST: &str = "first";
    let mut occurrences: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut previous = FIRST.to_owned();
    marks
        .iter()
        .map(|mark| {
            let base = if mark.identity == ASSISTANT_ROW {
                format!("assistant@{previous}")
            } else {
                mark.identity.clone()
            };
            let seen = occurrences.entry(base.clone()).or_insert(0);
            let key = format!("{base}#{seen}");
            *seen += 1;
            previous = key.clone();
            key
        })
        .collect()
}

/// A content fingerprint for a row, so a changed streaming or progress row is
/// remeasured without disturbing the scroll position of the rows above it.
fn row_fingerprint(row: &ChatRow) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::mem::discriminant(row).hash(&mut hasher);
    match row {
        // Their text is in their key: with other text they are other rows.
        // What was handed over never changes.
        ChatRow::Handoff(_)
        | ChatRow::User { .. }
        | ChatRow::FromChat { .. }
        | ChatRow::Earlier
        | ChatRow::Assistant {
            streaming: false, ..
        } => {}
        ChatRow::Assistant { text, .. } => text.hash(&mut hasher),
        ChatRow::Activity(group) => {
            group.key.hash(&mut hasher);
            group.thoughts.hash(&mut hasher);
            for tool in &group.tools {
                tool.key.hash(&mut hasher);
                tool.name.hash(&mut hasher);
                tool.verb.hash(&mut hasher);
                tool.about.hash(&mut hasher);
                tool.summary.hash(&mut hasher);
                tool.images.hash(&mut hasher);
                (tool.state as u8).hash(&mut hasher);
            }
        }
        ChatRow::Agents(block) => {
            for agent in &block.agents {
                agent.id.hash(&mut hasher);
                agent.title.hash(&mut hasher);
                agent.status.word().hash(&mut hasher);
                agent.detail.hash(&mut hasher);
                agent.glyph.key().hash(&mut hasher);
                agent.started_at_ms.hash(&mut hasher);
                agent.completed_at_ms.hash(&mut hasher);
            }
        }
        ChatRow::Notice(notice) => {
            notice.text.hash(&mut hasher);
            (notice.level as u8).hash(&mut hasher);
        }
        ChatRow::Compacted { state, why, .. } => {
            (*state as u8).hash(&mut hasher);
            why.hash(&mut hasher);
        }
        ChatRow::Limit(kind, warning) => {
            kind.id().hash(&mut hasher);
            warning.hash(&mut hasher);
        }
        ChatRow::Error(error) => {
            (error.category as u8).hash(&mut hasher);
            error.context.hash(&mut hasher);
            error.detail.hash(&mut hasher);
        }
        ChatRow::Retry {
            attempt,
            message,
            reason,
            link,
            resets_at,
            category,
        } => {
            attempt.hash(&mut hasher);
            message.hash(&mut hasher);
            reason.hash(&mut hasher);
            link.hash(&mut hasher);
            resets_at.map(f64::to_bits).hash(&mut hasher);
            (*category as u8).hash(&mut hasher);
        }
        ChatRow::Working { kind } => (*kind as u8).hash(&mut hasher),
    }
    hasher.finish()
}

/// Stable identity for one expandable error card.
pub fn error_key(error: &ErrorLine) -> String {
    let identity = error_identity(error);
    format!("error:{:x}", hash_text(&identity))
}

fn error_identity(error: &ErrorLine) -> String {
    format!(
        "{}:{}:{}",
        error.category as u8,
        error.context.as_deref().unwrap_or_default(),
        error.detail
    )
}
