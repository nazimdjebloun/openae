use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use host::steps::kept;
use serde_json::Value;

use super::wire::{compact_json, parse_line, text_of, truncate};
use super::{LITE_READ_BUF_SIZE, MAX_SANITIZED_LENGTH};
use crate::events::{SessionRef, SessionSummary, TokenCounts, TranscriptEntry};

/// The directory name Claude Code uses under `<config>/projects` for
/// `directory`.
pub fn project_dir_name(directory: &Path) -> String {
    let canonical = canonical_directory(directory);
    sanitize_path_name(&canonical.to_string_lossy())
}

/// Sanitizes a path the way Claude Code names its project directories:
/// non-alphanumeric characters become `-`, and names over 200 characters
/// are truncated with a base-36 hash suffix.
pub fn sanitize_path_name(name: &str) -> String {
    let sanitized = full_sanitize(name);
    if sanitized.chars().count() <= MAX_SANITIZED_LENGTH {
        return sanitized;
    }
    let cut: String = sanitized.chars().take(MAX_SANITIZED_LENGTH).collect();
    format!("{cut}-{}", simple_hash(name))
}

pub(super) fn full_sanitize(name: &str) -> String {
    name.chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect()
}

pub(super) fn simple_hash(name: &str) -> String {
    let mut hash: i32 = 0;
    for ch in name.chars() {
        let code = ch as i32;
        hash = hash.wrapping_shl(5).wrapping_sub(hash).wrapping_add(code);
    }
    let mut value = (hash as i64).abs();
    if value == 0 {
        return "0".to_string();
    }
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while value > 0 {
        out.push(digits[(value % 36) as usize] as char);
        value /= 36;
    }
    out.iter().rev().collect()
}

pub(super) fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = host::user_env::var_os("CLAUDE_CONFIG_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    home_dir().map(|home| home.join(".claude"))
}

pub(super) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
}

pub(super) fn projects_dir() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("projects"))
}

pub(super) fn canonical_directory(directory: &Path) -> PathBuf {
    let canonical = fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    strip_verbatim_prefix(canonical)
}

#[cfg(windows)]
pub(super) fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

#[cfg(not(windows))]
pub(super) fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    path
}

/// Reads the sessions of `directory` stored under `projects_root`, newest
/// first.
pub fn session_summaries_in(projects_root: &Path, directory: &Path) -> Vec<SessionSummary> {
    let canonical = canonical_directory(directory);
    let canonical_text = canonical.to_string_lossy().to_string();
    let directory_name = sanitize_path_name(&canonical_text);
    let full_sanitized = full_sanitize(&canonical_text);
    let Some(project_dir) = find_project_dir(projects_root, &directory_name, &full_sanitized)
    else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&project_dir) else {
        return Vec::new();
    };
    let mut summaries = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(OsStr::to_str) != Some("jsonl") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(OsStr::to_str) else {
            continue;
        };
        if !is_uuid(stem) {
            continue;
        }
        let Some(lite) = read_session_lite(&path) else {
            continue;
        };
        if let Some(summary) = session_summary_from_lite(stem, &lite) {
            summaries.push(summary);
        }
    }
    summaries.sort_by(|left, right| {
        right
            .updated_unix
            .unwrap_or(0.0)
            .total_cmp(&left.updated_unix.unwrap_or(0.0))
    });
    summaries
}

pub(super) struct LiteSession {
    head: String,
    tail: String,
    updated_unix: f64,
}

pub(super) fn read_session_lite(path: &Path) -> Option<LiteSession> {
    let metadata = fs::metadata(path).ok()?;
    let length = metadata.len();
    if length == 0 {
        return None;
    }
    let updated_unix = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0);
    let mut file = File::open(path).ok()?;
    let head_len = usize::try_from(length.min(LITE_READ_BUF_SIZE as u64)).ok()?;
    let mut head_buf = vec![0u8; head_len];
    file.read_exact(&mut head_buf).ok()?;
    let head = String::from_utf8_lossy(&head_buf).into_owned();
    let tail = if length <= LITE_READ_BUF_SIZE as u64 {
        head.clone()
    } else {
        let tail_start = length.saturating_sub(LITE_READ_BUF_SIZE as u64);
        file.seek(SeekFrom::Start(tail_start)).ok()?;
        let mut tail_buf = vec![0u8; LITE_READ_BUF_SIZE];
        file.read_exact(&mut tail_buf).ok()?;
        String::from_utf8_lossy(&tail_buf).into_owned()
    };
    Some(LiteSession {
        head,
        tail,
        updated_unix,
    })
}

pub(super) fn session_summary_from_lite(
    session_id: &str,
    lite: &LiteSession,
) -> Option<SessionSummary> {
    let first_line = lite.head.split('\n').next().unwrap_or_default();
    if first_line.contains("\"isSidechain\":true") || first_line.contains("\"isSidechain\": true") {
        return None;
    }
    let custom_title = json_string_field(&lite.tail, "customTitle", true)
        .or_else(|| json_string_field(&lite.head, "customTitle", true))
        .or_else(|| json_string_field(&lite.tail, "aiTitle", true))
        .or_else(|| json_string_field(&lite.head, "aiTitle", true));
    let named = custom_title.is_some();
    let first_prompt = first_prompt_from_head(&lite.head);
    let summary = custom_title
        .or_else(|| json_string_field(&lite.tail, "lastPrompt", true))
        .or_else(|| json_string_field(&lite.tail, "summary", true))
        .or(first_prompt)?;
    let title = crate::titles::short(&summary);
    if title.is_empty() {
        return None;
    }
    Some(SessionSummary {
        session: SessionRef {
            provider_session_id: session_id.to_string(),
        },
        title,
        named,
        agent: None,
        model: None,
        cost_usd: None,
        tokens: TokenCounts::default(),
        updated_unix: Some(lite.updated_unix),
    })
}

pub(super) fn find_project_dir(
    projects_root: &Path,
    directory_name: &str,
    full_sanitized: &str,
) -> Option<PathBuf> {
    let exact = projects_root.join(directory_name);
    if exact.is_dir() {
        return Some(exact);
    }
    if directory_name.chars().count() <= MAX_SANITIZED_LENGTH {
        return None;
    }
    let prefix: String = directory_name
        .chars()
        .take(MAX_SANITIZED_LENGTH + 1)
        .collect();
    let entries = fs::read_dir(projects_root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) && project_dir_matches(&path, full_sanitized) {
            return Some(path);
        }
    }
    None
}

pub(super) fn project_dir_matches(directory: &Path, wanted: &str) -> bool {
    let Ok(entries) = fs::read_dir(directory) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(OsStr::to_str) != Some("jsonl") {
            continue;
        }
        let Some(head) = read_file_head(&path) else {
            continue;
        };
        if let Some(cwd) = json_string_field(&head, "cwd", false)
            && full_sanitize(&cwd).eq_ignore_ascii_case(wanted)
        {
            return true;
        }
    }
    false
}

pub(super) fn read_file_head(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let length = usize::try_from(metadata.len().min(LITE_READ_BUF_SIZE as u64)).ok()?;
    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; length];
    file.read_exact(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

pub(super) fn first_prompt_from_head(head: &str) -> Option<String> {
    let skip_prefixes = [
        "<local-command-stdout>",
        "<session-start-hook>",
        "<tick>",
        "<goal>",
        "[Request interrupted by user",
    ];
    for line in head.lines() {
        let Some(entry) = parse_line(line) else {
            continue;
        };
        if text_of(entry.get("type")) != Some("user") {
            continue;
        }
        if entry.get("isMeta").and_then(Value::as_bool) == Some(true)
            || entry.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        let text = match entry.pointer("/message/content") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(blocks)) => {
                if blocks
                    .iter()
                    .any(|block| text_of(block.get("type")) == Some("tool_result"))
                {
                    continue;
                }
                blocks
                    .iter()
                    .filter_map(|block| match text_of(block.get("type")) {
                        Some("text") => text_of(block.get("text")),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            _ => continue,
        };
        let trimmed = text.trim();
        if trimmed.is_empty()
            || skip_prefixes
                .iter()
                .any(|prefix| trimmed.starts_with(prefix))
        {
            continue;
        }
        if (trimmed.starts_with("<ide_opened_file>") && trimmed.ends_with("</ide_opened_file>"))
            || (trimmed.starts_with("<ide_selection>") && trimmed.ends_with("</ide_selection>"))
        {
            continue;
        }
        return Some(truncate(trimmed, 200));
    }
    None
}

pub(super) fn json_string_field(text: &str, key: &str, want_last: bool) -> Option<String> {
    let patterns = [format!("\"{key}\":\""), format!("\"{key}\": \"")];
    let bytes = text.as_bytes();
    let mut found = None;
    for pattern in patterns {
        let mut from = 0;
        while from < text.len() {
            let Some(relative) = text[from..].find(&pattern) else {
                break;
            };
            let value_start = from + relative + pattern.len();
            let mut index = value_start;
            let mut closed = None;
            while index < bytes.len() {
                if bytes[index] == b'\\' {
                    index += 2;
                    continue;
                }
                if bytes[index] == b'"' {
                    closed = Some(index);
                    break;
                }
                index += 1;
            }
            let Some(end) = closed else {
                break;
            };
            let raw = &text[value_start..end];
            let unescaped = serde_json::from_str::<String>(&format!("\"{raw}\""))
                .unwrap_or_else(|_| raw.to_string());
            if !want_last {
                return Some(unescaped);
            }
            found = Some(unescaped);
            from = end + 1;
        }
    }
    found
}

pub(super) fn directory_from_transcript(session_id: &str) -> Option<PathBuf> {
    let projects = projects_dir()?;
    let file_name = format!("{session_id}.jsonl");
    let entries = fs::read_dir(&projects).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join(&file_name);
        if !candidate.is_file() {
            continue;
        }
        let head = read_file_head(&candidate)?;
        if let Some(cwd) = json_string_field(&head, "cwd", false) {
            return Some(PathBuf::from(cwd));
        }
    }
    None
}

pub(super) fn is_uuid(text: &str) -> bool {
    if text.len() != 36 {
        return false;
    }
    text.chars().enumerate().all(|(index, ch)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            ch == '-'
        } else {
            ch.is_ascii_hexdigit()
        }
    })
}

/// Replays a Claude Code session transcript JSONL file into universal
/// transcript entries, following the `parentUuid` conversation chain.
pub fn transcript_entries(content: &str) -> Vec<TranscriptEntry> {
    let entries: Vec<Value> = content
        .lines()
        .filter_map(parse_line)
        .filter(is_conversation_entry)
        .collect();
    let chain = build_conversation_chain(&entries);
    let mut out = Vec::new();
    for entry in chain {
        if !is_visible_transcript_entry(entry) {
            continue;
        }
        map_transcript_entry(entry, &mut out);
    }
    out
}

/// Whether a line of a session's file is a link of the conversation.
pub(super) fn is_conversation_entry(entry: &Value) -> bool {
    text_of(entry.get("type")).is_some_and(|entry_type| {
        matches!(
            entry_type,
            "user" | "assistant" | "progress" | "system" | "attachment"
        )
    }) && entry.get("uuid").and_then(Value::as_str).is_some()
}

pub(super) fn build_conversation_chain(entries: &[Value]) -> Vec<&Value> {
    if entries.is_empty() {
        return Vec::new();
    }
    let mut by_uuid: HashMap<&str, usize> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        if let Some(uuid) = text_of(entry.get("uuid")) {
            by_uuid.insert(uuid, index);
        }
    }
    let mut parent_uuids: HashSet<&str> = HashSet::new();
    for entry in entries {
        if let Some(parent) = text_of(entry.get("parentUuid"))
            && !parent.is_empty()
        {
            parent_uuids.insert(parent);
        }
    }
    let mut leaves: Vec<usize> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(uuid) = text_of(entry.get("uuid")) else {
            continue;
        };
        if parent_uuids.contains(uuid) {
            continue;
        }
        let mut current = Some(index);
        let mut seen = HashSet::new();
        while let Some(current_index) = current {
            let current_entry = &entries[current_index];
            let Some(current_uuid) = text_of(current_entry.get("uuid")) else {
                break;
            };
            if !seen.insert(current_uuid) {
                break;
            }
            let entry_type = text_of(current_entry.get("type"));
            if matches!(entry_type, Some("user" | "assistant")) {
                leaves.push(current_index);
                break;
            }
            current = text_of(current_entry.get("parentUuid"))
                .and_then(|parent| by_uuid.get(parent).copied());
        }
    }
    if leaves.is_empty() {
        return entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                matches!(text_of(entry.get("type")), Some("user" | "assistant")).then_some(index)
            })
            .map(|index| &entries[index])
            .collect();
    }
    let pick = |candidates: &[usize]| -> Option<usize> { candidates.iter().copied().max() };
    let main_leaves: Vec<usize> = leaves
        .iter()
        .copied()
        .filter(|index| {
            let entry = &entries[*index];
            entry.get("isSidechain").and_then(Value::as_bool) != Some(true)
                && text_of(entry.get("teamName")).is_none_or(str::is_empty)
                && entry.get("isMeta").and_then(Value::as_bool) != Some(true)
        })
        .collect();
    let leaf = pick(&main_leaves).or_else(|| pick(&leaves));
    let Some(leaf) = leaf else {
        return Vec::new();
    };
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut current = Some(leaf);
    while let Some(index) = current {
        let entry = &entries[index];
        let Some(uuid) = text_of(entry.get("uuid")) else {
            break;
        };
        if !seen.insert(uuid) {
            break;
        }
        chain.push(entry);
        current = text_of(entry.get("parentUuid")).and_then(|parent| by_uuid.get(parent).copied());
    }
    chain.reverse();
    chain
}

pub(super) fn is_visible_transcript_entry(entry: &Value) -> bool {
    let entry_type = text_of(entry.get("type"));
    if !matches!(entry_type, Some("user" | "assistant")) {
        return false;
    }
    if entry.get("isMeta").and_then(Value::as_bool) == Some(true)
        || entry.get("isSidechain").and_then(Value::as_bool) == Some(true)
    {
        return false;
    }
    text_of(entry.get("teamName")).is_none_or(str::is_empty) && !is_from_claude_itself(entry)
}

/// Whether a user message is one `claude` wrote: that background work ended,
/// that the user stopped it, what a command of its own printed or the summary
/// it goes on with.
fn is_from_claude_itself(entry: &Value) -> bool {
    if text_of(entry.get("type")) != Some("user") {
        return false;
    }
    if entry.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
        || text_of(entry.pointer("/origin/kind")).is_some_and(|kind| kind != "human")
    {
        return true;
    }
    let content = entry.pointer("/message/content");
    let text = text_of(content).or_else(|| text_of(content?.pointer("/0/text")));
    text.is_some_and(|text| {
        [
            "<task-notification>",
            "<local-command-",
            "<command-name>",
            "[Request interrupted by user",
        ]
        .iter()
        .any(|start| text.trim_start().starts_with(start))
    })
}

pub(super) fn map_transcript_entry(entry: &Value, out: &mut Vec<TranscriptEntry>) {
    let Some(content) = entry.pointer("/message/content") else {
        return;
    };
    if text_of(entry.get("type")) == Some("user") {
        match content {
            Value::String(text) => {
                if !text.trim().is_empty() {
                    out.push(TranscriptEntry::User { text: text.clone() });
                }
            }
            Value::Array(blocks) => {
                let mut text_parts = Vec::new();
                for block in blocks {
                    match text_of(block.get("type")) {
                        Some("text") => {
                            if let Some(text) = text_of(block.get("text"))
                                && !text.is_empty()
                            {
                                text_parts.push(text.to_string());
                            }
                        }
                        Some("tool_result") => {
                            if let Some(tool_id) = text_of(block.get("tool_use_id")) {
                                let ok =
                                    block.get("is_error").and_then(Value::as_bool) != Some(true);
                                let summary =
                                    step_result(block, blocks, entry.get("toolUseResult"));
                                if let Some(existing) = out.iter_mut().find_map(|entry| match entry
                                {
                                    TranscriptEntry::Tool {
                                        id,
                                        ok: tool_ok,
                                        summary: tool_summary,
                                        ..
                                    } if id == tool_id => Some((tool_ok, tool_summary)),
                                    _ => None,
                                }) {
                                    let (tool_ok, tool_summary) = existing;
                                    *tool_ok = Some(ok);
                                    *tool_summary =
                                        crate::images::merge_result(tool_summary, summary);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                let text = text_parts.join("\n");
                if !text.trim().is_empty() {
                    out.push(TranscriptEntry::User { text });
                }
            }
            _ => {}
        }
        return;
    }
    let Value::Array(blocks) = content else {
        return;
    };
    for block in blocks {
        match text_of(block.get("type")) {
            Some("text") => {
                if let Some(text) = text_of(block.get("text")).filter(|text| !text.is_empty()) {
                    out.push(TranscriptEntry::AssistantText {
                        text: text.to_string(),
                    });
                }
            }
            Some("thinking") => {
                if let Some(thinking) =
                    text_of(block.get("thinking")).filter(|text| !text.is_empty())
                {
                    out.push(TranscriptEntry::Reasoning {
                        text: thinking.to_string(),
                    });
                }
            }
            Some("tool_use") => {
                let Some(id) = text_of(block.get("id")) else {
                    continue;
                };
                let name = text_of(block.get("name")).unwrap_or("tool");
                let summary = call_summary(name, block.get("input"));
                out.push(TranscriptEntry::Tool {
                    id: id.to_string(),
                    name: name.to_string(),
                    ok: None,
                    summary,
                });
            }
            _ => {}
        }
    }
}

/// A short human line for a tool's result, with a mark for every picture in
/// it.
pub(super) fn tool_result_summary(content: &Value) -> String {
    let raw = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| match text_of(block.get("type")) {
                Some("text") => text_of(block.get("text")),
                _ => text_of(block.get("text")),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Value::Null => String::new(),
        other => truncate(&compact_json(other), 160),
    };
    // Some versions put a note to the agent behind what a file says.
    let raw = match raw.rfind("<system-reminder>") {
        Some(note) if raw.trim_end().ends_with("</system-reminder>") => &raw[..note],
        _ => &raw,
    };
    crate::images::with_marks(&kept(raw), &crate::images::saved_from(content))
}

/// What came of a step: what an edit changed, when `details` tell it, or
/// what the result says. `blocks` is the message the result came in, as the
/// details belong to one result only.
pub(super) fn step_result(block: &Value, blocks: &[Value], details: Option<&Value>) -> String {
    let is_result = |block: &&Value| text_of(block.get("type")) == Some("tool_result");
    let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
    details
        .filter(|_| !failed && blocks.iter().filter(is_result).count() == 1)
        .and_then(crate::edits::of_claude)
        .map(|change| kept(&change))
        .unwrap_or_else(|| tool_result_summary(block.get("content").unwrap_or(&Value::Null)))
}

/// What a call of the tool `name` is about.
pub(super) fn call_summary(name: &str, input: Option<&Value>) -> String {
    let own = crate::asked::asked(name, input.unwrap_or(&Value::Null));
    own.or_else(|| input.map(input_summary)).unwrap_or_default()
}

fn input_summary(input: &Value) -> String {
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
        if let Some(value) = text_of(input.get(key)).filter(|value| !value.is_empty()) {
            let max = if key.ends_with("path") {
                crate::images::PATH_LEN
            } else if key == "command" {
                crate::asked::COMMAND_LEN
            } else {
                160
            };
            return truncate(value, max);
        }
    }
    match serde_json::to_string(input) {
        Ok(text) => truncate(&text, 160),
        Err(_) => String::new(),
    }
}
