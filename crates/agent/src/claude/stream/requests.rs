//! Requests Claude sends the client: permissions and questions.

use serde_json::Value;

use crate::claude::wire::{compact_json, text_of, truncate};
use crate::events::{AgentEvent, PermissionRequest, Question, QuestionField};

/// The universal event for a Claude CLI server-initiated control request.
pub fn map_control_request(message: &Value) -> Option<AgentEvent> {
    if text_of(message.get("type")) != Some("control_request") {
        return None;
    }
    let request_id = text_of(message.get("request_id"))?;
    let request = message.get("request")?;
    match text_of(request.get("subtype"))? {
        "can_use_tool" => {
            let tool_name = text_of(request.get("tool_name"))?;
            if tool_name == "AskUserQuestion" {
                Some(AgentEvent::QuestionAsked(question_from_ask_user_question(
                    request_id, request,
                )))
            } else {
                Some(AgentEvent::PermissionAsked(permission_from_can_use_tool(
                    request_id, request,
                )))
            }
        }
        _ => None,
    }
}

/// How much of one resource a request carries. Long enough that a command
/// is never approved with its end unseen in practice.
const RESOURCE_CHARS: usize = 4000;

pub(in crate::claude) fn permission_from_can_use_tool(
    request_id: &str,
    request: &Value,
) -> PermissionRequest {
    let tool_name = text_of(request.get("tool_name"))
        .unwrap_or("tool")
        .to_string();
    let input = request.get("input").cloned().unwrap_or(Value::Null);
    let title = text_of(request.get("title"))
        .filter(|title| !title.is_empty())
        .or_else(|| text_of(request.get("decision_reason")).filter(|text| !text.is_empty()))
        .or_else(|| text_of(request.get("display_name")).filter(|text| !text.is_empty()))
        .unwrap_or(&tool_name)
        .to_string();
    // A finished plan is what the user decides on, so it is shown whole.
    if tool_name == "ExitPlanMode" {
        return PermissionRequest {
            id: request_id.to_string(),
            action: tool_name,
            title: "Claude finished planning. Start on this plan?".to_string(),
            resources: text_of(input.get("plan"))
                .map(|plan| vec![truncate(plan, RESOURCE_CHARS)])
                .unwrap_or_default(),
        };
    }
    let mut resources = Vec::new();
    if let Some(blocked) = text_of(request.get("blocked_path")).filter(|path| !path.is_empty()) {
        resources.push(truncate(blocked, RESOURCE_CHARS));
    }
    if let Some(object) = input.as_object() {
        let command = object.contains_key("command");
        // What Claude says the command is for, set apart from the command.
        if command
            && let Some(purpose) =
                text_of(object.get("description")).filter(|text| !text.is_empty())
        {
            resources.push(truncate(&format!("# {purpose}"), RESOURCE_CHARS));
        }
        for key in [
            "command",
            "file_path",
            "path",
            "notebook_path",
            "url",
            "pattern",
            "query",
            "description",
            "prompt",
        ] {
            if command && key == "description" {
                continue;
            }
            if let Some(value) = object
                .get(key)
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                let value = truncate(value, RESOURCE_CHARS);
                if !resources.contains(&value) {
                    resources.push(value);
                }
            }
        }
        if let Some(change) = change_text(&input) {
            resources.push(truncate(&change, RESOURCE_CHARS));
        }
        if resources.is_empty() && !object.is_empty() {
            resources.push(truncate(&compact_json(&input), RESOURCE_CHARS));
        }
    }
    PermissionRequest {
        id: request_id.to_string(),
        action: tool_name,
        title,
        resources,
    }
}

/// What an edit takes out and puts in, as `-` and `+` lines: allowing a
/// change means having seen it.
fn change_text(input: &Value) -> Option<String> {
    let lines = |mark: char, text: Option<&Value>| -> Vec<String> {
        text.and_then(Value::as_str)
            .unwrap_or_default()
            .lines()
            .map(|line| format!("{mark} {line}"))
            .collect()
    };
    let edits = match input.get("edits").and_then(Value::as_array) {
        Some(edits) => edits.iter().collect(),
        None => vec![input],
    };
    let mut out = Vec::new();
    for edit in edits {
        out.extend(lines('-', edit.get("old_string")));
        out.extend(lines('+', edit.get("new_string")));
    }
    // A whole new file, or a notebook cell.
    out.extend(lines('+', input.get("content")));
    out.extend(lines('+', input.get("new_source")));
    (!out.is_empty()).then(|| out.join("\n"))
}

pub(in crate::claude) fn question_from_ask_user_question(
    request_id: &str,
    request: &Value,
) -> Question {
    let input = request.get("input").unwrap_or(&Value::Null);
    let questions = input
        .get("questions")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |items| items.to_vec());
    let mut fields = Vec::new();
    let mut card_title = None;
    for item in &questions {
        let header = text_of(item.get("header")).unwrap_or_default().to_string();
        if card_title.is_none() && !header.is_empty() {
            card_title = Some(header.clone());
        }
        let question_text = text_of(item.get("question"))
            .unwrap_or_default()
            .to_string();
        let key = if !question_text.is_empty() {
            question_text.clone()
        } else if !header.is_empty() {
            header.clone()
        } else {
            continue;
        };
        let title = if !question_text.is_empty() {
            question_text
        } else {
            key.clone()
        };
        let description = if !header.is_empty() && header != title {
            Some(header)
        } else {
            None
        };
        let options: Vec<String> =
            item.get("options")
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |options| {
                    options
                        .iter()
                        .filter_map(|option| {
                            text_of(option.get("label"))
                                .filter(|label| !label.is_empty())
                                .map(str::to_string)
                        })
                        .collect()
                });
        if options.is_empty() {
            fields.push(QuestionField::Text {
                key,
                title,
                description,
                required: true,
                number: false,
            });
        } else {
            fields.push(QuestionField::MultiChoice {
                key,
                title,
                description,
                options,
                required: true,
            });
        }
    }
    Question {
        id: request_id.to_string(),
        title: card_title.unwrap_or_else(|| "Claude needs your input".to_string()),
        fields,
    }
}
