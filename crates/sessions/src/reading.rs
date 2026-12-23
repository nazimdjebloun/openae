//! Reading a conversation back, for the agent that works in it.
//!
//! An agent that took over from another one, or whose own context was
//! compacted, has only part of what was said. It asks for the rest a page at
//! a time, by the numbers the messages carry in a handoff
//! ([`crate::compact`]).

use crate::compact::{char_count, with_number};
use crate::model::CanonicalMessage;

/// What the tool is called that reads for an agent.
pub const TOOL: &str = "conversation_read";

/// The most characters one page has.
const PAGE: usize = 16_000;

/// The most messages one search shows, and how much of each.
const FOUND: usize = 30;
const AROUND: usize = 160;

/// What an agent wants to read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Passage {
    /// The first message, by its number.
    pub from: Option<i64>,
    /// The last one.
    pub to: Option<i64>,
    /// How many characters of the first one to skip.
    pub offset: usize,
    /// Only where these words are, whatever their case.
    pub search: Option<String>,
}

/// The passage of `messages`, oldest first, and where to go on after it.
pub fn read_passage(messages: &[CanonicalMessage], passage: &Passage) -> String {
    let (Some(first), Some(last)) = (messages.first(), messages.last()) else {
        return "Nothing was said in this conversation yet.".to_owned();
    };
    let (from, to) = (
        passage.from.unwrap_or(first.seq),
        passage.to.unwrap_or(last.seq),
    );
    let wanted = messages
        .iter()
        .filter(|message| (from..=to).contains(&message.seq));
    let words = passage.search.as_deref().map(str::trim).unwrap_or_default();
    let read = if words.is_empty() {
        page(wanted, from, passage.offset)
    } else {
        search(wanted, words)
    };
    if read.is_empty() {
        let what = if words.is_empty() {
            "No messages there."
        } else {
            "Not found."
        };
        return format!(
            "{what} This conversation has messages {} to {}.",
            first.seq, last.seq
        );
    }
    read
}

fn page<'a>(
    messages: impl Iterator<Item = &'a CanonicalMessage>,
    from: i64,
    offset: usize,
) -> String {
    let mut out = String::new();
    let mut left = PAGE;
    for message in messages {
        let skipped = if message.seq == from { offset } else { 0 };
        let text: String = message.text.trim().chars().skip(skipped).collect();
        let length = char_count(&text);
        if length > left {
            // One that fits on the next page is not torn for this one.
            let taken = if length > PAGE || out.is_empty() {
                left
            } else {
                0
            };
            if taken > 0 {
                let start: String = text.chars().take(taken).collect();
                out.push_str(&with_number(message, &start));
                out.push_str("\n\n");
            }
            out.push_str(&format!("There is more: go on with from={}", message.seq));
            if skipped + taken > 0 {
                out.push_str(&format!(" and offset={}", skipped + taken));
            }
            out.push('.');
            return out;
        }
        left -= length;
        out.push_str(&with_number(message, &text));
        out.push_str("\n\n");
    }
    out.trim_end().to_owned()
}

/// The newest messages with `words` in them, oldest first.
fn search<'a>(messages: impl Iterator<Item = &'a CanonicalMessage>, words: &str) -> String {
    let wanted: Vec<char> = words.chars().flat_map(char::to_lowercase).collect();
    let mut found: Vec<String> = messages
        .filter_map(|message| Some(with_number(message, &around(&message.text, &wanted)?)))
        .collect();
    let total = found.len();
    let mut out = String::new();
    if total > FOUND {
        found.drain(..total - FOUND);
        out.push_str(&format!(
            "The newest {FOUND} of {total} messages with it:\n\n"
        ));
    }
    out.push_str(&found.join("\n\n"));
    out
}

/// The first place `wanted`, in lower case, is in `text`, with what is around
/// it.
fn around(text: &str, wanted: &[char]) -> Option<String> {
    let letters: Vec<char> = text.chars().collect();
    let same = |letter: &char, wanted: &char| {
        letter == wanted || letter.to_lowercase().eq(std::iter::once(*wanted))
    };
    let at = letters.windows(wanted.len().max(1)).position(|window| {
        window
            .iter()
            .zip(wanted)
            .all(|(letter, wanted)| same(letter, wanted))
    })?;
    let start = at.saturating_sub(AROUND);
    let end = (at + wanted.len() + AROUND).min(letters.len());
    let words: String = letters[start..end].iter().collect();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let (before, after) = (
        if start > 0 { "…" } else { "" },
        if end < letters.len() { "…" } else { "" },
    );
    Some(format!("{before}{words}{after}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MessageKind;

    fn said(seq: i64, text: &str) -> CanonicalMessage {
        CanonicalMessage {
            id: seq,
            conversation_id: "conv".to_owned(),
            seq,
            kind: MessageKind::User,
            text: text.to_owned(),
            tool_name: None,
            tool_ok: None,
            tool_ref: None,
            provider_id: None,
            provider_key: None,
            execution_id: None,
            handoff_id: None,
            created_at: seq,
        }
    }

    #[test]
    fn pages_follow_each_other_without_a_gap() {
        let long = "é".repeat(PAGE + 10);
        let messages = [said(1, "One."), said(2, &long), said(3, "Three.")];
        let read = |from, offset| {
            read_passage(
                &messages,
                &Passage {
                    from: Some(from),
                    offset,
                    ..Passage::default()
                },
            )
        };
        let first = read(1, 0);
        assert!(first.starts_with("#1 User: One."));
        let rest = PAGE - 4;
        assert!(first.ends_with(&format!("go on with from=2 and offset={rest}.")));
        let second = read(2, rest);
        assert_eq!(
            second,
            format!("#2 User: {}\n\n#3 User: Three.", "é".repeat(14))
        );
        assert!(read(9, 0).contains("messages 1 to 3"));
    }

    #[test]
    fn a_message_that_fits_the_next_page_stays_whole() {
        let half = "a".repeat(PAGE / 2 + 1);
        let messages = [said(1, &half), said(2, &half)];
        let read = read_passage(&messages, &Passage::default());
        assert!(read.ends_with("There is more: go on with from=2."));
    }

    #[test]
    fn a_search_shows_where_the_words_are() {
        let text = format!(
            "{} We keep SQLite for now. {}",
            "x ".repeat(200),
            "y ".repeat(200)
        );
        let messages = [said(1, "Hello."), said(2, &text)];
        let search = |words: &str| {
            read_passage(
                &messages,
                &Passage {
                    search: Some(words.to_owned()),
                    ..Passage::default()
                },
            )
        };
        let found = search("sqlite FOR");
        assert!(found.starts_with("#2 User: …"));
        assert!(found.contains("We keep SQLite for now."));
        assert!(!found.contains("Hello"));
        assert!(search("postgres").starts_with("Not found."));
    }
}
