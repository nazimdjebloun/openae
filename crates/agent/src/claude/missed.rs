//! What a session did while openAE wasn't there.
//!
//! openAE ends `claude` when it closes. When it can't, because it crashed or
//! was killed, `claude` goes on: background work runs to its end and is
//! answered. Nobody hears of it then, but `claude` writes it all down in the
//! session's file.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;

use super::stream::exit_code_in;
use super::transcript::{
    build_conversation_chain, config_dir, is_conversation_entry, is_visible_transcript_entry,
    map_transcript_entry, tool_result_summary,
};
use super::wire::{parse_line, text_of};
use crate::activity::ActivityStatus;
use crate::events::{Missed, StepWork, TranscriptEntry, TranscriptItem, WorkEnd};

/// How much of the end of a session's file is read. The file can be over a
/// hundred megabytes; what happened last is all that can be missing.
const TAIL: u64 = 8 * 1024 * 1024;

/// How much later than the last message `claude` still writes about a turn
/// that openAE saw end.
const SETTLING_MS: i64 = 1000;

/// What the session's `file` tells about the time since `since_ms`, or `None`
/// when nothing was written since.
pub(super) fn missed(file: &Path, session_id: &str, since_ms: i64) -> Option<Missed> {
    let working_since_ms = working_since(session_id);
    let written = fs::metadata(file)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|time| i64::try_from(time.as_millis()).ok())?;
    if working_since_ms.is_none() && written <= since_ms + SETTLING_MS {
        return None;
    }
    let items = items(&tail(file)?);
    Some(Missed {
        items,
        working_since_ms,
    })
}

/// The last whole lines of a file.
fn tail(file: &Path) -> Option<String> {
    let mut file = File::open(file).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    if start == 0 {
        return Some(text.into_owned());
    }
    text.split_once('\n').map(|(_, whole)| whole.to_owned())
}

/// The conversation in a piece of a session's file, with when each part was
/// said and what became of the work it started.
fn items(content: &str) -> Vec<TranscriptItem> {
    let lines: Vec<Value> = content.lines().filter_map(parse_line).collect();
    let mut ends = HashMap::new();
    for line in &lines {
        learn_end(line, &mut ends);
    }
    let entries: Vec<Value> = lines.into_iter().filter(is_conversation_entry).collect();
    // The result of a call made beside others can be off the chain.
    let mut works = HashMap::new();
    for entry in &entries {
        learn_work(entry, &ends, &mut works);
    }
    let mut said = Vec::new();
    let mut times = Vec::new();
    for entry in build_conversation_chain(&entries) {
        // What `claude` itself says, such as about a failed request, is no
        // reply.
        if !is_visible_transcript_entry(entry)
            || text_of(entry.pointer("/message/model")) == Some("<synthetic>")
        {
            continue;
        }
        map_transcript_entry(entry, &mut said);
        times.resize(said.len(), written_at(entry));
    }
    said.into_iter()
        .zip(times)
        .map(|(mut entry, said_at_ms)| {
            let (work, complete) = match &mut entry {
                TranscriptEntry::Tool { id, ok, .. } => {
                    let work = works.remove(id);
                    if let Some(work) = &work
                        && ok.is_none()
                    {
                        let failed = |end: WorkEnd| end.status == ActivityStatus::Failed;
                        *ok = Some(work.goes_on || !work.ended.is_some_and(failed));
                    }
                    (work, ok.is_some())
                }
                _ => (None, true),
            };
            TranscriptItem {
                key: None,
                entry,
                complete,
                said_at_ms,
                work,
            }
        })
        .collect()
}

/// Learns from one line how background work ended. `claude` tells itself in a
/// message, which it writes down when it comes in and again when it is read.
fn learn_end(line: &Value, ends: &mut HashMap<String, WorkEnd>) {
    let told = match text_of(line.get("type")) {
        Some("user") => text_of(line.pointer("/message/content")),
        Some("queue-operation") => text_of(line.get("content")),
        Some("attachment") => text_of(line.pointer("/attachment/prompt")),
        _ => None,
    };
    let Some(told) = told.filter(|told| told.trim_start().starts_with("<task-notification>"))
    else {
        return;
    };
    let field = |name: &str| {
        let (_, rest) = told.split_once(&format!("<{name}>"))?;
        rest.split_once(&format!("</{name}>")).map(|(text, _)| text)
    };
    let (Some(step), Some(word)) = (field("tool-use-id"), field("status")) else {
        return;
    };
    let status = ActivityStatus::from_provider(word, ActivityStatus::Running);
    if status.is_active() {
        return;
    }
    ends.entry(step.to_owned()).or_insert(WorkEnd {
        status,
        at_ms: written_at(line),
        exit_code: field("summary").and_then(exit_code_in),
    });
}

/// Learns from a message with the results of calls what these started.
fn learn_work(
    entry: &Value,
    ends: &HashMap<String, WorkEnd>,
    works: &mut HashMap<String, StepWork>,
) {
    let results = entry
        .pointer("/message/content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| text_of(block.get("type")) == Some("tool_result"));
    for result in results {
        let Some(step) = text_of(result.get("tool_use_id")) else {
            continue;
        };
        let about = entry.get("toolUseResult").unwrap_or(&Value::Null);
        let shell = text_of(about.get("backgroundTaskId"));
        let agent = text_of(about.get("agentId"));
        let later = shell.is_some() || about.get("isAsync").and_then(Value::as_bool) == Some(true);
        let failed = result.get("is_error").and_then(Value::as_bool) == Some(true);
        let ended = ends.get(step).copied().or_else(|| {
            (!later).then(|| WorkEnd {
                status: if failed {
                    ActivityStatus::Failed
                } else {
                    ActivityStatus::Completed
                },
                at_ms: written_at(entry),
                exit_code: exit_code_in(&tool_result_summary(
                    result.get("content").unwrap_or(&Value::Null),
                ))
                .filter(|_| failed),
            })
        });
        works.insert(
            step.to_owned(),
            StepWork {
                native_id: shell.or(agent).map(str::to_owned),
                goes_on: later || agent.is_some(),
                ended,
                ..StepWork::default()
            },
        );
    }
}

/// Since when a `claude` that openAE no longer talks to works on a session,
/// Unix milliseconds. Every `claude` keeps a note of what it runs.
fn working_since(session_id: &str) -> Option<i64> {
    let notes = fs::read_dir(config_dir()?.join("sessions")).ok()?;
    notes
        .flatten()
        .map(|note| note.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "json"))
        .filter_map(|path| parse_line(&fs::read_to_string(path).ok()?))
        .filter(|note| text_of(note.get("sessionId")) == Some(session_id))
        // One that was killed leaves its note behind.
        .filter(|note| {
            note.get("pid")
                .and_then(Value::as_u64)
                .is_some_and(host::process::is_running)
        })
        .find_map(|note| note.get("startedAt").and_then(Value::as_i64))
}

/// When a line was written, Unix milliseconds.
fn written_at(line: &Value) -> Option<i64> {
    unix_ms(text_of(line.get("timestamp"))?)
}

/// Reads a time such as `2026-12-23T12:46:04.796Z`.
fn unix_ms(text: &str) -> Option<i64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let (clock, millis) = time.split_once('.').unwrap_or((time, "0"));
    let mut clock = clock.splitn(3, ':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    let millis: i64 = format!("{millis:0<3}").get(..3)?.parse().ok()?;
    // Days since 1970 of a date, counting years from March so that the leap
    // day comes last.
    let year = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = 365 * year + year / 4 - year / 100 + year / 400 + of_year - 719_468;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000 + millis)
}
