//! Small JSON and tool-summary helpers shared by the Antigravity adapter.

use serde_json::Value;

pub(super) fn parse_line(line: &str) -> Option<Value> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    serde_json::from_str(line).ok()
}

pub(super) fn field<'a>(value: &'a Value, camel: &str, snake: &str) -> Option<&'a Value> {
    value.get(camel).or_else(|| value.get(snake))
}

pub(super) fn field_str<'a>(value: &'a Value, camel: &str, snake: &str) -> Option<&'a str> {
    field(value, camel, snake).and_then(Value::as_str)
}

pub(super) fn content_text(update: &Value) -> String {
    update
        .pointer("/content/text")
        .or_else(|| update.pointer("/content/content/text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub(super) fn tool_id(update: &Value) -> Option<String> {
    update
        .get("toolCallId")
        .or_else(|| update.get("tool_call_id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

pub(super) fn tool_title(update: &Value) -> String {
    update
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty())
        .or_else(|| update.get("kind").and_then(Value::as_str))
        .unwrap_or("tool")
        .to_string()
}

pub(super) fn tool_input_summary(input: Option<&Value>) -> String {
    let Some(input) = input else {
        return String::new();
    };
    if let Some(text) = input.as_str() {
        return truncate(text, 160);
    }
    if let Some(object) = input.as_object() {
        for key in [
            "command",
            "cmd",
            "path",
            "file_path",
            "filePath",
            "pattern",
            "query",
            "url",
            "description",
        ] {
            if let Some(value) = object.get(key) {
                let text = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| compact(value));
                if !text.is_empty() {
                    return truncate(&text, 160);
                }
            }
        }
    }
    let compacted = compact(input);
    if compacted == "null" || compacted == "{}" {
        String::new()
    } else {
        truncate(&compacted, 160)
    }
}

pub(super) fn tool_output_summary(update: &Value) -> String {
    if let Some(output) = update.get("rawOutput") {
        let text = match output.as_str() {
            Some(text) => text.to_string(),
            None => compact(output),
        };
        if !text.is_empty() && text != "null" && text != "{}" {
            return truncate(&text, 200);
        }
    }
    if let Some(content) = update.get("content").and_then(Value::as_array) {
        for block in content {
            if let Some(text) = block.pointer("/content/text").and_then(Value::as_str) {
                return truncate(text, 200);
            }
            if let Some(text) = block.get("text").and_then(Value::as_str) {
                return truncate(text, 200);
            }
            if let Some(path) = block.pointer("/path").and_then(Value::as_str) {
                return truncate(path, 200);
            }
        }
    }
    String::new()
}

pub(super) fn tool_progress_summary(update: &Value) -> Option<String> {
    update
        .get("rawOutput")
        .map(|output| match output.as_str() {
            Some(text) => truncate(text, 160),
            None => truncate(&compact(output), 160),
        })
        .filter(|text| !text.is_empty() && text != "null")
}

pub(super) fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub(super) fn truncate(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}
