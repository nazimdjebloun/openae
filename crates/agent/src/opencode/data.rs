//! Reads OpenCode's session, transcript and usage payloads into openAE's
//! universal rows.

use std::collections::HashMap;

use host::steps::kept;
use serde_json::{Value, json};

use super::wire::{array_of, num_of, text_field, text_of, truncate};
use crate::activity::ActivityStatus;
use crate::edits;
use crate::events::{
    AgentKindRef, ModeAccess, ModelEfforts, ModelRef, ModelWindow, SessionRef, SessionSummary,
    StepWork, TokenCounts, TranscriptEntry, TranscriptItem, Usage, WorkEnd,
};

/// Reads a session-list response into [`SessionSummary`] rows.
pub fn session_summaries(response: &Value) -> Vec<SessionSummary> {
    array_of(response, "data")
        .map(|items| {
            items
                .iter()
                .filter_map(|session| {
                    let id = text_of(session.get("id"))?;
                    let model = session.get("model").map(|model| ModelRef {
                        provider_id: text_of(model.get("providerID"))
                            .unwrap_or_default()
                            .to_string(),
                        model_id: text_of(model.get("id")).unwrap_or_default().to_string(),
                        name: text_of(model.get("id")).unwrap_or_default().to_string(),
                    });
                    let usage = usage(Some(session));
                    Some(SessionSummary {
                        session: SessionRef {
                            provider_session_id: id.to_string(),
                        },
                        title: text_of(session.get("title"))
                            .filter(|title| !title.is_empty())
                            .unwrap_or("Untitled")
                            .to_string(),
                        named: true,
                        agent: text_of(session.get("agent")).map(str::to_string),
                        model: model.filter(|model| {
                            !model.provider_id.is_empty() && !model.model_id.is_empty()
                        }),
                        cost_usd: usage.cost_usd,
                        tokens: usage.tokens,
                        updated_unix: session
                            .get("time")
                            .and_then(|time| time.get("updated"))
                            .and_then(Value::as_f64),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Reads a transcript response into [`TranscriptEntry`] rows, in response
/// order.
pub fn transcript_entries(response: &Value) -> Vec<TranscriptEntry> {
    transcript_items(response)
        .into_iter()
        .map(|item| item.entry)
        .collect()
}

/// Reads a transcript response into keyed entries. Each entry carries the
/// provider message id and part index as its stable key when present.
pub fn transcript_items(response: &Value) -> Vec<TranscriptItem> {
    array_of(response, "data")
        .map(|items| items.iter().flat_map(transcript_items_of_message).collect())
        .unwrap_or_default()
}

fn message_id_of(message: &Value) -> Option<&str> {
    text_of(message.get("id")).filter(|id| !id.is_empty())
}

fn message_key(id: Option<&str>, part: &str) -> Option<String> {
    id.map(|id| format!("{id}:{part}"))
}

/// One message of the transcript. openAE keeps the user text, the
/// assistant's text and reasoning, and the tool calls; provider bookkeeping
/// messages (compaction, agent switches, ...) are not conversation.
/// An assistant message carries several parts, so it maps to several
/// entries.
fn transcript_items_of_message(message: &Value) -> Vec<TranscriptItem> {
    let id = message_id_of(message);
    match text_of(message.get("type")) {
        Some("user") => vec![TranscriptItem {
            key: message_key(id, "user"),
            entry: TranscriptEntry::User {
                text: text_of(message.get("text")).unwrap_or_default().to_string(),
            },
            complete: true,
            said_at_ms: ms_of(message, "/time/created"),
            work: None,
        }],
        Some("assistant") => assistant_items(message, id),
        _ => Vec::new(),
    }
}

/// The parts of an assistant transcript message.
fn assistant_items(message: &Value, id: Option<&str>) -> Vec<TranscriptItem> {
    let complete = message.pointer("/time/completed").is_some()
        || message
            .get("finish")
            .is_some_and(|finish| !finish.is_null())
        || message.get("error").is_some_and(|error| !error.is_null());
    message
        .get("content")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |parts| {
            let mut out = Vec::new();
            for (index, part) in parts.iter().enumerate() {
                let entry = match text_of(part.get("type")) {
                    Some("text") => Some(TranscriptEntry::AssistantText {
                        text: text_of(part.get("text")).unwrap_or_default().to_string(),
                    }),
                    Some("reasoning") => Some(TranscriptEntry::Reasoning {
                        text: text_of(part.get("text")).unwrap_or_default().to_string(),
                    }),
                    Some("tool") => tool_entry(part),
                    _ => None,
                };
                if let Some(entry) = entry {
                    out.push(TranscriptItem {
                        key: message_key(id, &format!("part:{index}")),
                        entry,
                        complete,
                        said_at_ms: ms_of(message, "/time/created"),
                        work: step_work(part),
                    });
                }
            }
            out
        })
}

fn ms_of(value: &Value, pointer: &str) -> Option<i64> {
    value.pointer(pointer)?.as_f64().map(|ms| ms as i64)
}

/// What a tool part ran: a command or a subagent. A command that ended with
/// its call is only told by its text and the time it took.
fn step_work(part: &Value) -> Option<StepWork> {
    let metadata = part.pointer("/state/metadata");
    let started = work_of(metadata);
    let command = text_of(part.pointer("/state/input/command"));
    if started.is_none() && command.is_none() {
        return None;
    }
    let ended = text_of(part.pointer("/state/status")) == Some("completed");
    Some(StepWork {
        native_id: started.map(str::to_string),
        command: command.map(str::to_string),
        ran_ms: ms_of(part, "/time/ran").zip(ms_of(part, "/time/completed")),
        goes_on: is_subagent(metadata) || (ended && left_running(metadata)),
        ended: call_end(part),
    })
}

/// How a call ended that took what it ran with it. `None` while it runs, and
/// when what it started went on without it.
fn call_end(part: &Value) -> Option<WorkEnd> {
    let metadata = part.pointer("/state/metadata");
    let interrupted = || metadata?.get("interrupted")?.as_bool();
    let status = match text_of(part.pointer("/state/status"))? {
        "completed" if left_running(metadata) => return None,
        "completed" => ActivityStatus::Completed,
        "error" if interrupted() == Some(true) => ActivityStatus::Cancelled,
        "error" => ActivityStatus::Failed,
        _ => return None,
    };
    Some(WorkEnd {
        status,
        at_ms: ms_of(part, "/time/completed"),
        exit_code: exit_of(metadata),
    })
}

fn exit_of(metadata: Option<&Value>) -> Option<i64> {
    metadata?.get("exit")?.as_i64()
}

/// How work ended that went on after its call. OpenCode writes that into the
/// session as a message of its own, on a later page as often as not.
#[derive(Default)]
pub(super) struct Ends(HashMap<String, WorkEnd>);

impl Ends {
    /// Reads one page of the history. Pages come oldest first.
    pub(super) fn learn(&mut self, response: &Value) {
        for message in array_of(response, "data").into_iter().flatten() {
            if text_of(message.get("type")) == Some("synthetic") {
                self.learn_end(message);
                continue;
            }
            // A subagent that was sent on runs again.
            for part in array_of(message, "content").into_iter().flatten() {
                let metadata = part.pointer("/state/metadata");
                if let Some(id) = work_of(metadata).filter(|_| left_running(metadata)) {
                    self.0.remove(id);
                }
            }
        }
    }

    fn learn_end(&mut self, message: &Value) {
        let metadata = message.get("metadata");
        let id = text_field(metadata, "shellID").or_else(|| text_field(metadata, "childID"));
        let (Some(id), Some(state)) = (id, text_field(metadata, "state")) else {
            return;
        };
        let status = ActivityStatus::from_provider(state, ActivityStatus::Running);
        if status.is_active() {
            return;
        }
        let end = WorkEnd {
            status,
            at_ms: ms_of(message, "/time/created"),
            exit_code: exit_of(metadata),
        };
        self.0.insert(id.to_string(), end);
    }

    /// Adds the ends to the calls that started the work.
    pub(super) fn tell(&self, items: &mut [TranscriptItem]) {
        for work in items.iter_mut().filter_map(|item| item.work.as_mut()) {
            if work.ended.is_none()
                && let Some(id) = &work.native_id
            {
                work.ended = self.0.get(id).copied();
            }
        }
    }
}

/// The id of the job a tool call says it started: a shell's, or the session
/// of a subagent.
pub(super) fn work_of(metadata: Option<&Value>) -> Option<&str> {
    text_field(metadata, "shellID").or_else(|| text_field(metadata, "sessionID"))
}

pub(super) fn is_subagent(metadata: Option<&Value>) -> bool {
    text_field(metadata, "sessionID").is_some()
}

/// Whether a tool call that ended says that what it started still runs.
pub(super) fn left_running(metadata: Option<&Value>) -> bool {
    text_field(metadata, "status") == Some("running")
}

/// The tool a piece of code called, and what with. OpenCode's agents call the
/// tools of other servers, openAE among them, from code. A piece that made
/// several calls is shown as the one that tells the most, and one that only
/// looked for tools as that.
pub(super) fn own_call(metadata: Option<&Value>) -> Option<(String, String)> {
    let calls = metadata?.get("toolCalls")?.as_array()?;
    let mut told: Option<(u8, String, Option<&Value>)> = None;
    let mut searched = false;
    for call in calls {
        let tool = text_of(call.get("tool"))?;
        searched |= tool == "search";
        // `openae.browser_open`, or `browser.tabs.open`.
        let Some((server, tool)) = tool.split_once('.') else {
            continue;
        };
        let name = format!("mcp__{server}__{}", tool.replace('.', "_"));
        let like = crate::tools::own_tool(&name).or_else(|| crate::tools::browser_twin(&name));
        let weight = crate::asked::weight(like.unwrap_or(tool));
        if told.as_ref().is_none_or(|(most, ..)| weight >= *most) {
            told = Some((weight, name, call.get("input")));
        }
    }
    let Some((_, name, input)) = told else {
        return searched.then(|| (TOOL_SEARCH.to_owned(), String::new()));
    };
    let asked = crate::asked::asked(&name, input.unwrap_or(&Value::Null));
    Some((name, asked.unwrap_or_default()))
}

/// The same from the code itself, before it runs: which tool it will call,
/// or that it only looks for tools.
pub(super) fn code_call(input: Option<&Value>) -> Option<(String, String)> {
    let code = text_of(input?.get("code"))?;
    let calls = code.split("tools.").skip(1).map(|call| {
        let name = call.split(|ch: char| !(ch.is_alphanumeric() || "_.".contains(ch)));
        name.into_iter().next().unwrap_or_default()
    });
    let calls: Vec<Value> = calls.map(|tool| json!({ "tool": tool })).collect();
    if calls.is_empty() {
        return code
            .contains("search(")
            .then(|| (TOOL_SEARCH.to_owned(), String::new()));
    }
    own_call(Some(&json!({ "toolCalls": calls })))
}

/// What a piece of code that only looks for tools is called.
const TOOL_SEARCH: &str = "tool_search";

/// One tool part of an assistant transcript message.
fn tool_entry(part: &Value) -> Option<TranscriptEntry> {
    let id = text_of(part.get("id"))?.to_string();
    let name = text_of(part.get("name")).unwrap_or_default().to_string();
    let state = part.get("state");
    let status = state
        .and_then(|state| text_of(state.get("status")))
        .unwrap_or_default();
    let ok = match status {
        "completed" => Some(true),
        "error" => Some(false),
        _ => None,
    };
    let (name, asked) = own_call(state.and_then(|state| state.get("metadata")))
        .or_else(|| own_call(part.get("metadata")))
        .or_else(|| code_call(state.and_then(|state| state.get("input"))))
        .unwrap_or_else(|| {
            let input = state.and_then(|state| state.get("input"));
            (name, input.map_or_else(String::new, input_summary))
        });
    let result = step_result(
        state.and_then(|state| state.get("metadata")),
        state.and_then(|state| state.get("input")),
        state.and_then(|state| state.get("content")),
        ok != Some(false),
    );
    let summary = if ok.is_none() && result.is_empty() {
        asked
    } else {
        crate::images::merge_result(&asked, result)
    };
    Some(TranscriptEntry::Tool {
        id,
        name,
        ok,
        summary,
    })
}

/// Reads a `session.usage.updated` event's or a session summary's usage
/// (`cost` and `tokens`, the `TokenUsage.Info` shape).
pub(super) fn usage(data: Option<&Value>) -> Usage {
    let data = data.unwrap_or(&Value::Null);
    let tokens = data.get("tokens");
    let cache = tokens.and_then(|tokens| tokens.get("cache"));
    let cache_read = num_of(cache.and_then(|cache| cache.get("read")));
    let cache_write = num_of(cache.and_then(|cache| cache.get("write")));
    // OpenCode counts the cached ones apart.
    let input = num_of(tokens.and_then(|tokens| tokens.get("input")))
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    Usage {
        cost_usd: data.get("cost").and_then(Value::as_f64),
        tokens: TokenCounts {
            input,
            output: num_of(tokens.and_then(|tokens| tokens.get("output"))),
            cache_read,
            cache_write,
            reasoning: num_of(tokens.and_then(|tokens| tokens.get("reasoning"))),
        },
        tokens_of_turn: false,
    }
}

/// A short human line for a tool call's input: the interesting string
/// field when there is one, else the compact JSON, truncated.
pub(super) fn input_summary(input: &Value) -> String {
    input_words(input).unwrap_or_else(|| match serde_json::to_string(input) {
        Ok(text) => truncate(&text, 160),
        Err(_) => String::new(),
    })
}

/// The interesting field of a tool call's input, or of what it says while it
/// runs, if there is one.
pub(super) fn input_words(input: &Value) -> Option<String> {
    let interesting = [
        "command",
        "cmd",
        "description",
        "path",
        "filePath",
        "file_path",
        "query",
        "pattern",
        "url",
        "code",
    ];
    for key in interesting {
        if let Some(value) = input.get(key).and_then(Value::as_str) {
            let max = if key.to_ascii_lowercase().ends_with("path") {
                crate::images::PATH_LEN
            } else if matches!(key, "command" | "cmd") {
                crate::asked::COMMAND_LEN
            } else {
                160
            };
            return Some(truncate(value, max));
        }
    }
    None
}

/// A short human line for a tool call's result: its text pieces joined, with
/// a mark for every picture among them.
pub(super) fn content_summary(content: &Value) -> String {
    let mut summary = String::new();
    if let Some(items) = content.as_array() {
        for item in items {
            if let Some(piece) = item.get("text").and_then(Value::as_str) {
                if !summary.is_empty() {
                    summary.push(' ');
                }
                summary.push_str(piece);
            }
        }
    }
    crate::images::with_marks(&kept(&summary), &crate::images::saved_from(content))
}

/// What came of a step: what an edit changed, when it says so, or its text.
pub(super) fn step_result(
    metadata: Option<&Value>,
    input: Option<&Value>,
    content: Option<&Value>,
    went_well: bool,
) -> String {
    changed(metadata, input)
        .filter(|_| went_well)
        .map(|change| kept(&change))
        .unwrap_or_else(|| content.map_or_else(String::new, content_summary))
}

/// The change an edit's metadata tells, or, without one there, its input.
fn changed(metadata: Option<&Value>, input: Option<&Value>) -> Option<String> {
    let files = metadata
        .and_then(|metadata| metadata.get("files"))
        .and_then(Value::as_array);
    let files = files.into_iter().flatten().filter_map(|file| {
        let patch = text_field(Some(file), "patch").or_else(|| text_field(Some(file), "diff"))?;
        let path = text_field(Some(file), "file").or_else(|| text_field(Some(file), "filePath"))?;
        Some((path.to_string(), edits::of_patch(patch)?))
    });
    edits::of_files(files.collect())
        .or_else(|| edits::of_patch(text_field(metadata, "diff")?))
        .or_else(|| {
            let (old, new) = (
                text_field(input, "oldString")?,
                text_field(input, "newString")?,
            );
            edits::replaced(old, new)
        })
}

/// OpenCode's client-side permission choices. `autoaccept` answers requests
/// that a rule marked `ask` with Allow once, while explicit deny rules still
/// block the action before any request is made.
pub fn permission_catalog() -> Vec<AgentKindRef> {
    vec![
        AgentKindRef {
            id: "prompt".to_string(),
            name: "Ask".to_string(),
            description: "Asks when one of your permission rules says ask.".to_string(),
            access: Some(ModeAccess::Ask),
        },
        AgentKindRef {
            id: "autoaccept".to_string(),
            name: "Auto-accept".to_string(),
            description: "Approves permission requests unless your rules deny them. Deny rules \
                still apply."
                .to_string(),
            access: Some(ModeAccess::Full),
        },
    ]
}

/// Reads an `/api/agent` response into the agents a session can run as.
pub fn agent_catalog(response: &Value) -> Vec<AgentKindRef> {
    let Some(agents) = array_of(response, "data") else {
        return Vec::new();
    };
    agents
        .iter()
        // Subagents are not user-selectable modes.
        .filter(|agent| {
            matches!(text_of(agent.get("mode")), Some("primary" | "all"))
                && agent.get("hidden").and_then(Value::as_bool) != Some(true)
        })
        .filter_map(|agent| {
            let id = text_of(agent.get("id")).filter(|id| !id.is_empty())?;
            Some(AgentKindRef {
                id: id.to_string(),
                name: text_of(agent.get("name"))
                    .filter(|name| !name.is_empty())
                    .unwrap_or(id)
                    .to_string(),
                description: text_of(agent.get("description"))
                    .unwrap_or_default()
                    .to_string(),
                access: access_of(id, agent),
            })
        })
        .collect()
}

/// How much an agent may do, from the rules OpenCode reports for it. The user
/// can configure each of them, so `None` when they add up to none of the
/// kinds openAE has words for.
fn access_of(id: &str, agent: &Value) -> Option<ModeAccess> {
    let Some(rules) = array_of(agent, "permissions") else {
        // OpenCode's own plan agent never edits.
        return (id == "plan").then_some(ModeAccess::ReadOnly);
    };
    // The last rule for everything an action can be about decides. `None`
    // when some of it is treated otherwise after that.
    let effect = |action: &str| {
        let mut general = None;
        let mut even = true;
        for rule in rules {
            if !matches!(text_of(rule.get("action")), Some(on) if on == "*" || on == action) {
                continue;
            }
            let says = text_of(rule.get("effect"));
            if text_of(rule.get("resource")) == Some("*") {
                general = says;
                even = true;
            } else if says != general {
                even = false;
            }
        }
        (general, even)
    };
    match (
        effect("edit"),
        effect("shell"),
        effect("external_directory"),
    ) {
        // It may still write its plan down.
        ((Some("deny"), _), ..) => Some(ModeAccess::ReadOnly),
        ((Some("ask"), _), ..) => Some(ModeAccess::Ask),
        ((Some("allow"), true), (Some("allow"), true), (Some("allow"), true)) => {
            Some(ModeAccess::Full)
        }
        ((Some("allow"), true), (Some("ask"), _), _) => Some(ModeAccess::Edits),
        _ => None,
    }
}

/// Reads an `/api/model` response into the models a session can use.
pub fn model_catalog(response: &Value) -> Vec<ModelRef> {
    let Some(models) = array_of(response, "data") else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|model| {
            let (provider_id, model_id) = model_ids(model)?;
            Some(ModelRef {
                provider_id: provider_id.to_string(),
                model_id: model_id.to_string(),
                name: text_of(model.get("name"))
                    .filter(|name| !name.is_empty())
                    .unwrap_or(model_id)
                    .to_string(),
            })
        })
        .collect()
}

/// Reads the reasoning variants of the same response's models.
pub fn effort_catalog(response: &Value) -> Vec<ModelEfforts> {
    let Some(models) = array_of(response, "data") else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|model| {
            let (provider_id, model_id) = model_ids(model)?;
            let levels: Vec<String> = array_of(model, "variants")?
                .iter()
                .filter_map(|variant| text_of(variant.get("id")))
                .map(str::to_string)
                .collect();
            (!levels.is_empty()).then(|| ModelEfforts {
                provider_id: provider_id.to_string(),
                model_id: model_id.to_string(),
                levels,
                default: text_of(model.pointer("/experimental/defaultVariant")).map(str::to_string),
            })
        })
        .collect()
}

/// Reads how much the same response's models hold.
pub(super) fn window_catalog(response: &Value) -> Vec<ModelWindow> {
    let models = array_of(response, "data").into_iter().flatten();
    models
        .filter_map(|model| {
            let (provider_id, model_id) = model_ids(model)?;
            let tokens = model.pointer("/limit/context")?.as_u64()?;
            (tokens > 0).then(|| ModelWindow {
                provider_id: provider_id.to_string(),
                model_id: model_id.to_string(),
                tokens,
            })
        })
        .collect()
}

fn model_ids(model: &Value) -> Option<(&str, &str)> {
    let provider = text_of(model.get("providerID")).filter(|id| !id.is_empty())?;
    let id = text_of(model.get("modelID"))
        .or_else(|| text_of(model.get("id")))
        .filter(|id| !id.is_empty())?;
    Some((provider, id))
}
