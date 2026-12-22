//! Small JSON and query helpers shared by the OpenCode wire mapping.

use serde_json::Value;

use crate::harness::HarnessError;

pub(super) fn text_field<'a>(data: Option<&'a Value>, key: &str) -> Option<&'a str> {
    text_of(data.and_then(|data| data.get(key)))
}

pub(super) fn text_of(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

pub(super) fn num_of(value: Option<&Value>) -> u64 {
    value
        .and_then(Value::as_f64)
        .map_or(0, |number| number.max(0.0) as u64)
}

/// The response shape most list routes use: `{ location?, data: [...] }`.
pub(super) fn array_of<'a>(response: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    response.get(key).and_then(Value::as_array)
}

pub(super) fn parse_json(text: &str) -> Result<Value, HarnessError> {
    serde_json::from_str(text).map_err(|error| HarnessError::BadResponse(error.to_string()))
}

pub(super) fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    format!("{cut}...")
}

/// Percent-encodes a query value, unreserved bytes plus `/` and `:`
/// kept as-is so paths stay readable in logs.
pub(super) fn encode_query(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
