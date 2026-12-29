//! Rebuilds a conversation transcript from Antigravity's replayed ACP updates.

use serde_json::Value;

use crate::events::TranscriptEntry;

use super::wire::{content_text, tool_id, tool_input_summary, tool_output_summary, tool_title};

pub(super) fn transcript_from_updates(updates: &[Value]) -> Vec<TranscriptEntry> {
    let mut entries: Vec<TranscriptEntry> = Vec::new();
    let mut text = String::new();
    let mut thinking = String::new();
    let mut text_open = false;
    let mut thinking_open = false;

    let flush_text = |entries: &mut Vec<TranscriptEntry>, text: &mut String, open: &mut bool| {
        if *open && !text.trim().is_empty() {
            entries.push(TranscriptEntry::AssistantText {
                text: std::mem::take(text),
            });
        } else {
            text.clear();
        }
        *open = false;
    };
    let flush_thinking =
        |entries: &mut Vec<TranscriptEntry>, thinking: &mut String, open: &mut bool| {
            if *open && !thinking.trim().is_empty() {
                entries.push(TranscriptEntry::Reasoning {
                    text: std::mem::take(thinking),
                });
            } else {
                thinking.clear();
            }
            *open = false;
        };

    for update in updates {
        let kind = update
            .get("sessionUpdate")
            .or_else(|| update.get("session_update"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match kind {
            "user_message_chunk" => {
                flush_text(&mut entries, &mut text, &mut text_open);
                flush_thinking(&mut entries, &mut thinking, &mut thinking_open);
                let piece = content_text(update);
                if let Some(TranscriptEntry::User { text }) = entries.last_mut()
                    && !piece.is_empty()
                {
                    text.push_str(&piece);
                } else if !piece.is_empty() {
                    entries.push(TranscriptEntry::User { text: piece });
                }
            }
            "agent_message_chunk" => {
                flush_thinking(&mut entries, &mut thinking, &mut thinking_open);
                text_open = true;
                text.push_str(&content_text(update));
            }
            "agent_thought_chunk" => {
                flush_text(&mut entries, &mut text, &mut text_open);
                thinking_open = true;
                thinking.push_str(&content_text(update));
            }
            "tool_call" => {
                flush_text(&mut entries, &mut text, &mut text_open);
                flush_thinking(&mut entries, &mut thinking, &mut thinking_open);
                if let Some(id) = tool_id(update) {
                    entries.push(TranscriptEntry::Tool {
                        id,
                        name: tool_title(update),
                        ok: None,
                        summary: tool_input_summary(update.get("rawInput")),
                    });
                }
            }
            "tool_call_update" => {
                if let Some(id) = tool_id(update)
                    && let Some(TranscriptEntry::Tool { ok, summary, .. }) =
                        entries.iter_mut().rev().find(|entry| {
                            matches!(entry, TranscriptEntry::Tool { id: entry_id, .. } if *entry_id == id)
                        })
                {
                    if let Some(status) = update.get("status").and_then(Value::as_str) {
                        match status {
                            "completed" => *ok = Some(true),
                            "failed" => *ok = Some(false),
                            _ => {}
                        }
                    }
                    let output = tool_output_summary(update);
                    if !output.is_empty() {
                        *summary = output;
                    }
                }
            }
            _ => {}
        }
    }
    flush_text(&mut entries, &mut text, &mut text_open);
    flush_thinking(&mut entries, &mut thinking, &mut thinking_open);
    entries
}
