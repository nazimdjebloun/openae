//! Reads Codex thread, turn and model payloads into openAE's universal rows.

use serde_json::Value;

use super::events::{subagent_end, tool_identity, tool_result_summary};
use super::wire::text_of;
use crate::events::{
    ModelEfforts, ModelRef, SessionRef, SessionSummary, TokenCounts, TranscriptEntry,
};

/// Reads a `thread/list` response into [`SessionSummary`] rows.
pub fn session_summaries(response: &Value) -> Vec<SessionSummary> {
    response
        .get("data")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |threads| {
            threads.iter().filter_map(thread_summary).collect()
        })
}

fn thread_summary(thread: &Value) -> Option<SessionSummary> {
    let id = text_of(thread.get("id"))?.to_string();
    let name = text_of(thread.get("name"))
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let preview = text_of(thread.get("preview"))
        .map(str::trim)
        .filter(|preview| !preview.is_empty());
    let title = match name {
        Some(name) => crate::titles::short(name),
        None => match preview {
            Some(preview) => {
                let first_line = preview
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or(preview);
                crate::titles::short(first_line)
            }
            None => "Untitled".to_string(),
        },
    };
    let model = text_of(thread.get("model"))
        .filter(|model| !model.is_empty())
        .map(|model| ModelRef {
            provider_id: text_of(thread.get("modelProvider"))
                .filter(|provider| !provider.is_empty())
                .unwrap_or("openai")
                .to_string(),
            model_id: model.to_string(),
            name: model.to_string(),
        });
    let updated_unix = thread
        .get("updatedAt")
        .and_then(Value::as_f64)
        .or_else(|| thread.get("createdAt").and_then(Value::as_f64));
    Some(SessionSummary {
        session: SessionRef {
            provider_session_id: id,
        },
        title,
        named: name.is_some(),
        agent: None,
        model,
        cost_usd: None,
        tokens: TokenCounts::default(),
        updated_unix,
    })
}

/// Reads `thread/items/list`, `thread/turns/list` or `thread/read` output
/// into transcript entries, oldest first.
pub fn transcript_entries(response: &Value) -> Vec<TranscriptEntry> {
    let mut entries = Vec::new();
    if let Some(turns) = response.pointer("/thread/turns").and_then(Value::as_array) {
        for turn in turns {
            if let Some(items) = turn.get("items").and_then(Value::as_array) {
                for item in items {
                    entries.extend(item_transcript_entries(item));
                }
            }
        }
        return entries;
    }
    if let Some(data) = response.get("data").and_then(Value::as_array) {
        for entry in data {
            if let Some(item) = entry.get("item") {
                entries.extend(item_transcript_entries(item));
            } else if let Some(items) = entry.get("items").and_then(Value::as_array) {
                for item in items {
                    entries.extend(item_transcript_entries(item));
                }
            } else {
                entries.extend(item_transcript_entries(entry));
            }
        }
    }
    entries
}

fn item_transcript_entries(item: &Value) -> Vec<TranscriptEntry> {
    let Some(kind) = text_of(item.get("type")) else {
        return Vec::new();
    };
    match kind {
        "userMessage" => {
            let text = user_message_text(item);
            if text.trim().is_empty() {
                Vec::new()
            } else {
                vec![TranscriptEntry::User { text }]
            }
        }
        "agentMessage" | "plan" => {
            let text = text_of(item.get("text")).unwrap_or_default().to_string();
            if text.is_empty() {
                Vec::new()
            } else {
                vec![TranscriptEntry::AssistantText { text }]
            }
        }
        "reasoning" => {
            let text = reasoning_text(item);
            if text.is_empty() {
                Vec::new()
            } else {
                vec![TranscriptEntry::Reasoning { text }]
            }
        }
        "exitedReviewMode" => text_of(item.get("review"))
            .filter(|text| !text.is_empty())
            .map_or_else(Vec::new, |text| {
                vec![TranscriptEntry::AssistantText {
                    text: text.to_string(),
                }]
            }),
        "enteredReviewMode" | "contextCompaction" | "hookPrompt" => Vec::new(),
        "subAgentActivity" if subagent_end(item).is_some() => Vec::new(),
        _ => tool_identity(item).map_or_else(Vec::new, |(id, name, _)| {
            vec![TranscriptEntry::Tool {
                id,
                name,
                ok: tool_transcript_ok(item),
                summary: tool_result_summary(item),
            }]
        }),
    }
}

fn user_message_text(item: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(content) = item.get("content").and_then(Value::as_array) {
        for input in content {
            match text_of(input.get("type")) {
                Some("text") => {
                    if let Some(text) = text_of(input.get("text")).filter(|text| !text.is_empty()) {
                        parts.push(text.to_string());
                    }
                }
                Some("localImage") => {
                    if let Some(path) = text_of(input.get("path")) {
                        parts.push(format!("[image: {path}]"));
                    }
                }
                Some("image") => {
                    if let Some(url) = text_of(input.get("url")) {
                        parts.push(format!("[image: {url}]"));
                    }
                }
                _ => {}
            }
        }
    }
    parts.join("\n")
}

fn reasoning_text(item: &Value) -> String {
    let collect = |key: &str| {
        item.get(key)
            .and_then(Value::as_array)
            .map_or_else(String::new, |items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
    };
    let summary = collect("summary");
    if summary.trim().is_empty() {
        collect("content")
    } else {
        summary
    }
}

fn tool_transcript_ok(item: &Value) -> Option<bool> {
    match text_of(item.get("status")) {
        Some("completed") => Some(true),
        Some("failed" | "declined" | "interrupted") => Some(false),
        Some("inProgress") => None,
        None => Some(true),
        Some(_) => None,
    }
}

fn model_id_of(model: &Value) -> Option<&str> {
    text_of(model.get("model"))
        .filter(|id| !id.is_empty())
        .or_else(|| text_of(model.get("id")).filter(|id| !id.is_empty()))
}

/// Reads a `model/list` response into picker models.
pub fn model_catalog(response: &Value) -> Vec<ModelRef> {
    response
        .get("data")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |models| {
            models
                .iter()
                .filter(|model| model.get("hidden").and_then(Value::as_bool) != Some(true))
                .filter_map(|model| {
                    let model_id = model_id_of(model)?.to_string();
                    let name = text_of(model.get("displayName"))
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&model_id)
                        .to_string();
                    Some(ModelRef {
                        provider_id: "openai".to_string(),
                        model_id,
                        name,
                    })
                })
                .collect()
        })
}

/// The reasoning efforts a `model/list` response lists for each model.
pub fn effort_catalog(response: &Value) -> Vec<ModelEfforts> {
    let Some(models) = response.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|model| {
            let levels: Vec<String> = model
                .get("supportedReasoningEfforts")?
                .as_array()?
                .iter()
                .filter_map(|level| text_of(level.get("reasoningEffort")))
                .map(str::to_string)
                .collect();
            (!levels.is_empty()).then_some(())?;
            Some(ModelEfforts {
                provider_id: "openai".to_string(),
                model_id: model_id_of(model)?.to_string(),
                levels,
                default: text_of(model.get("defaultReasoningEffort")).map(str::to_string),
            })
        })
        .collect()
}

/// The model the app-server marks as its default on this page of
/// `model/list`, if any.
pub fn default_model(response: &Value) -> Option<String> {
    response
        .get("data")
        .and_then(Value::as_array)
        .and_then(|models| {
            models
                .iter()
                .filter(|model| model.get("hidden").and_then(Value::as_bool) != Some(true))
                .find(|model| model.get("isDefault").and_then(Value::as_bool) == Some(true))
        })
        .and_then(model_id_of)
        .map(str::to_string)
}
