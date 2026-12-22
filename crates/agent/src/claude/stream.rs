//! Claude's streamed frames, as universal agent events.

mod limits;
mod requests;
mod tasks;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde_json::Value;

use self::limits::{map_rate_limit, outcome_from_result, usage_from_result};
pub use self::requests::map_control_request;
pub(super) use self::requests::{permission_from_can_use_tool, question_from_ask_user_question};
use super::transcript::{call_summary, tool_result_summary};
use super::wire::text_of;
use crate::activity::{ActivityInfo, ActivityKind, ActivityStatus, ActivityToolCall};
use crate::events::{AgentEvent, TurnOutcome};

/// One mapper belongs to one session: it tracks open stream blocks and the
/// message currently being streamed so complete `assistant` frames update
/// tool inputs without duplicating streamed text.
#[derive(Default)]
pub struct StreamMapper {
    open_blocks: BTreeMap<u64, BlockKind>,
    last_stream_message_id: Option<String>,
    /// Subagent's parent tool use -> the message being streamed for it, so
    /// the complete frame that follows doesn't repeat its text.
    subagent_message: BTreeMap<String, String>,
    interrupted: bool,
    /// Agent tool-use id -> task id, learned from `task_started`, so
    /// subagent frames (which carry the tool-use id as their parent)
    /// resolve to the subagent's stable activity id.
    task_by_tool_use: BTreeMap<String, String>,
    /// Task id -> universal kind learned from `task_started` /
    /// `background_tasks_changed`, so later updates for a subagent do
    /// not overwrite its kind with the generic background-task default.
    task_kinds: BTreeMap<String, ActivityKind>,
}

#[derive(Clone, Copy)]
pub(super) enum BlockKind {
    Text,
    Thinking,
    Other,
}

impl StreamMapper {
    /// Creates a mapper for one session.
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the next `result` as caused by an interrupt.
    pub fn mark_interrupted(&mut self) {
        self.interrupted = true;
    }

    /// Maps one parsed Claude Code stdout message to zero or more events.
    pub fn map(&mut self, message: &Value) -> Vec<AgentEvent> {
        match text_of(message.get("type")) {
            Some("stream_event") => self.map_stream_event(
                message.get("event").unwrap_or(&Value::Null),
                text_of(message.get("parent_tool_use_id")),
            ),
            Some("assistant") => self.map_assistant(message),
            Some("user") => self.map_user_tool_results(message),
            Some("result") => self.map_result(message),
            Some("system") => self.map_system(message),
            Some("rate_limit_event") => map_rate_limit(message),
            _ => Vec::new(),
        }
    }

    /// The stable universal activity id for a subagent frame: the task
    /// id when known (from `agent_id` or the `task_started` mapping),
    /// otherwise the parent tool-use id itself.
    fn subagent_activity_id(&self, parent_tool_use_id: &str, agent_id: Option<&str>) -> String {
        let task = agent_id
            .filter(|id| !id.is_empty())
            .or_else(|| {
                self.task_by_tool_use
                    .get(parent_tool_use_id)
                    .map(String::as_str)
            })
            .unwrap_or(parent_tool_use_id);
        format!("claude:{task}")
    }

    /// The kind learned for a task, or the generic background-task
    /// default when no started/background-list frame named it yet.
    fn known_task_kind(&self, task_id: &str) -> ActivityKind {
        self.task_kinds
            .get(task_id)
            .copied()
            .unwrap_or(ActivityKind::BackgroundTask)
    }

    /// Maps one streamed subagent frame onto its activity. Text deltas
    /// become output, tool blocks become activity tools, and thinking
    /// deltas are dropped: private reasoning is never shown.
    fn map_subagent_stream_event(&mut self, event: &Value, parent: &str) -> Vec<AgentEvent> {
        let activity_id = self.subagent_activity_id(parent, None);
        match text_of(event.get("type")) {
            Some("message_start") => {
                if let Some(id) = text_of(event.pointer("/message/id")) {
                    self.subagent_message
                        .insert(parent.to_string(), id.to_string());
                }
                Vec::new()
            }
            Some("content_block_start") => {
                let block = event.get("content_block").unwrap_or(&Value::Null);
                if text_of(block.get("type")) == Some("tool_use")
                    && let Some(id) = text_of(block.get("id"))
                {
                    let name = text_of(block.get("name")).unwrap_or("tool").to_string();
                    return vec![AgentEvent::ActivityTool {
                        activity_id,
                        tool: ActivityToolCall {
                            id: id.to_string(),
                            name,
                            summary: String::new(),
                            status: ActivityStatus::Running,
                        },
                    }];
                }
                Vec::new()
            }
            Some("content_block_delta") => {
                let delta = event.get("delta").unwrap_or(&Value::Null);
                if text_of(delta.get("type")) == Some("text_delta")
                    && let Some(text) = text_of(delta.get("text"))
                    && !text.is_empty()
                {
                    return vec![AgentEvent::ActivityOutput {
                        id: activity_id,
                        text: text.to_string(),
                    }];
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn map_stream_event(
        &mut self,
        event: &Value,
        parent_tool_use_id: Option<&str>,
    ) -> Vec<AgentEvent> {
        // Subagent frames stream beside the main reply: their text is
        // the subagent's output and their thinking is never surfaced.
        if let Some(parent) = parent_tool_use_id.filter(|id| !id.is_empty()) {
            return self.map_subagent_stream_event(event, parent);
        }
        match text_of(event.get("type")) {
            Some("message_start") => {
                if let Some(id) = text_of(event.pointer("/message/id")) {
                    self.last_stream_message_id = Some(id.to_string());
                }
                Vec::new()
            }
            Some("content_block_start") => {
                let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
                let block = event.get("content_block").unwrap_or(&Value::Null);
                match text_of(block.get("type")) {
                    Some("text") => {
                        self.open_blocks.insert(index, BlockKind::Text);
                        vec![AgentEvent::TextStarted]
                    }
                    Some("thinking" | "redacted_thinking") => {
                        self.open_blocks.insert(index, BlockKind::Thinking);
                        vec![AgentEvent::ThinkingStarted]
                    }
                    Some("tool_use") => {
                        self.open_blocks.insert(index, BlockKind::Other);
                        let Some(id) = text_of(block.get("id")) else {
                            return Vec::new();
                        };
                        let name = text_of(block.get("name")).unwrap_or("tool");
                        vec![AgentEvent::ToolStarted {
                            id: id.to_string(),
                            title: Some(name.to_string()),
                            summary: String::new(),
                        }]
                    }
                    _ => {
                        self.open_blocks.insert(index, BlockKind::Other);
                        Vec::new()
                    }
                }
            }
            Some("content_block_delta") => {
                let delta = event.get("delta").unwrap_or(&Value::Null);
                match text_of(delta.get("type")) {
                    Some("text_delta") => text_of(delta.get("text"))
                        .map(|text| {
                            vec![AgentEvent::TextDelta {
                                delta: text.to_string(),
                            }]
                        })
                        .unwrap_or_default(),
                    Some("thinking_delta") => text_of(delta.get("thinking"))
                        .map(|thinking| {
                            vec![AgentEvent::ThinkingDelta {
                                delta: thinking.to_string(),
                            }]
                        })
                        .unwrap_or_default(),
                    _ => Vec::new(),
                }
            }
            Some("content_block_stop") => {
                let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
                match self.open_blocks.remove(&index) {
                    Some(BlockKind::Text) => vec![AgentEvent::TextEnded],
                    Some(BlockKind::Thinking) => vec![AgentEvent::ThinkingEnded],
                    _ => Vec::new(),
                }
            }
            Some("message_stop") => self.close_open_blocks(),
            _ => Vec::new(),
        }
    }

    pub(super) fn close_open_blocks(&mut self) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        for (_, kind) in std::mem::take(&mut self.open_blocks) {
            match kind {
                BlockKind::Text => events.push(AgentEvent::TextEnded),
                BlockKind::Thinking => events.push(AgentEvent::ThinkingEnded),
                BlockKind::Other => {}
            }
        }
        events
    }

    pub(super) fn map_assistant(&self, message: &Value) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        let parent = text_of(message.get("parent_tool_use_id")).filter(|id| !id.is_empty());
        let message_id = text_of(message.pointer("/message/id"));
        let streamed = message_id.is_some() && message_id == self.last_stream_message_id.as_deref();
        let Some(blocks) = message
            .pointer("/message/content")
            .and_then(Value::as_array)
        else {
            return events;
        };
        // A subagent frame keeps the main transcript clean: its tools
        // and text go to its activity, its thinking nowhere.
        if let Some(parent) = parent {
            let agent_id = text_of(message.get("agent_id"));
            let activity_id = self.subagent_activity_id(parent, agent_id);
            let mut stub = ActivityInfo::new(
                activity_id.clone(),
                "claude",
                ActivityKind::Subagent,
                text_of(message.get("task_description"))
                    .or_else(|| text_of(message.get("subagent_type")))
                    .unwrap_or("Subagent"),
            );
            stub.native_id = agent_id.map(str::to_string);
            stub.parent_id = Some(parent.to_string());
            stub.agent_type = text_of(message.get("subagent_type")).map(str::to_string);
            stub.description = text_of(message.get("task_description")).map(str::to_string);
            if let Some(model) = text_of(message.pointer("/message/model"))
                .filter(|model| *model != "<synthetic>" && !model.is_empty())
            {
                stub.model = Some(model.to_string());
                stub.model_reported = true;
            }
            let mut meaningful = false;
            let streamed = message_id.is_some()
                && message_id == self.subagent_message.get(parent).map(String::as_str);
            for block in blocks {
                match text_of(block.get("type")) {
                    Some("tool_use") => {
                        let Some(id) = text_of(block.get("id")) else {
                            continue;
                        };
                        meaningful = true;
                        let name = text_of(block.get("name")).unwrap_or("tool");
                        events.push(AgentEvent::ActivityTool {
                            activity_id: activity_id.clone(),
                            tool: ActivityToolCall {
                                id: id.to_string(),
                                name: name.to_string(),
                                summary: call_summary(name, block.get("input")),
                                status: ActivityStatus::Running,
                            },
                        });
                    }
                    Some("text") if !streamed => {
                        if let Some(text) =
                            text_of(block.get("text")).filter(|text| !text.is_empty())
                        {
                            meaningful = true;
                            events.push(AgentEvent::ActivityOutput {
                                id: activity_id.clone(),
                                text: text.to_string(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            if meaningful {
                events.insert(0, AgentEvent::ActivityUpdated(stub));
            }
            return events;
        }
        for block in blocks {
            match text_of(block.get("type")) {
                Some("tool_use") => {
                    let Some(id) = text_of(block.get("id")) else {
                        continue;
                    };
                    let name = text_of(block.get("name")).unwrap_or("tool");
                    let summary = call_summary(name, block.get("input"));
                    events.push(AgentEvent::ToolStarted {
                        id: id.to_string(),
                        title: Some(name.to_string()),
                        summary,
                    });
                }
                Some("text") if !streamed => {
                    if let Some(text) = text_of(block.get("text")).filter(|text| !text.is_empty()) {
                        events.push(AgentEvent::TextStarted);
                        events.push(AgentEvent::TextDelta {
                            delta: text.to_string(),
                        });
                        events.push(AgentEvent::TextEnded);
                    }
                }
                Some("thinking") if !streamed => {
                    if let Some(thinking) =
                        text_of(block.get("thinking")).filter(|thinking| !thinking.is_empty())
                    {
                        events.push(AgentEvent::ThinkingStarted);
                        events.push(AgentEvent::ThinkingDelta {
                            delta: thinking.to_string(),
                        });
                        events.push(AgentEvent::ThinkingEnded);
                    }
                }
                _ => {}
            }
        }
        events
    }

    pub(super) fn map_result(&mut self, message: &Value) -> Vec<AgentEvent> {
        let mut events = self.close_open_blocks();
        events.push(AgentEvent::UsageUpdated(usage_from_result(message)));
        let outcome = if self.interrupted {
            TurnOutcome::Interrupted
        } else {
            outcome_from_result(message)
        };
        self.interrupted = false;
        self.last_stream_message_id = None;
        self.subagent_message.clear();
        events.push(AgentEvent::TurnCompleted(outcome));
        events
    }
}

impl StreamMapper {
    fn map_user_tool_results(&self, message: &Value) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        let Some(content) = message
            .pointer("/message/content")
            .and_then(Value::as_array)
        else {
            return events;
        };
        // A tool result with a subagent parent belongs to that subagent.
        let parent = text_of(message.get("parent_tool_use_id")).filter(|id| !id.is_empty());
        let activity_id = parent
            .map(|parent| self.subagent_activity_id(parent, text_of(message.get("agent_id"))));
        for block in content {
            if text_of(block.get("type")) != Some("tool_result") {
                continue;
            }
            let Some(id) = text_of(block.get("tool_use_id")) else {
                continue;
            };
            let ok = block.get("is_error").and_then(Value::as_bool) != Some(true);
            let summary = tool_result_summary(block.get("content").unwrap_or(&Value::Null));
            match &activity_id {
                Some(activity_id) => events.push(AgentEvent::ActivityTool {
                    activity_id: activity_id.clone(),
                    tool: ActivityToolCall {
                        id: id.to_string(),
                        name: String::new(),
                        summary: crate::images::words_only(summary),
                        status: if ok {
                            ActivityStatus::Completed
                        } else {
                            ActivityStatus::Failed
                        },
                    },
                }),
                None => events.push(AgentEvent::ToolCompleted {
                    id: id.to_string(),
                    ok,
                    summary,
                }),
            }
        }
        events
    }
}
