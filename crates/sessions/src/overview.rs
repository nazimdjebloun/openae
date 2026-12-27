//! A chat as the agent of another one first sees it: what it is, how it
//! stands and what it is about, in a few lines. The messages themselves it
//! reads as it needs them ([`crate::reading`]).

use std::fmt::Write as _;

use crate::compact::{changed_files, cut_middle, one_line};
use crate::model::{CanonicalMessage, ConversationRecord, MessageKind};

/// How much of a request, of the last answer, and of a message that was
/// pointed at is quoted.
const REQUEST: usize = 700;
const ANSWER: usize = 2_000;
const POINTED: usize = 8_000;
/// How much room the changed files get.
const FILES: usize = 1_200;

/// What is known about a chat.
pub struct Overview<'a> {
    /// The conversation as it is stored.
    pub record: &'a ConversationRecord,
    /// What its agent runs with: its name, model, effort and mode.
    pub runs_with: String,
    /// The project's folder is the reader's own too.
    pub same_project: bool,
    /// The Git branch its project's folder is on.
    pub branch: Option<String>,
    /// What it does right now.
    pub now: String,
    /// What it has running outside its turn.
    pub background: Vec<String>,
    /// How long ago something was last said, in words.
    pub last_active: String,
    /// All of its messages, oldest first.
    pub messages: &'a [CanonicalMessage],
    /// The row of the message the user points at.
    pub pointed_at: Option<i64>,
}

/// `chat` in words.
pub fn overview(chat: &Overview) -> String {
    let record = chat.record;
    let mut out = format!("Agent: {}\n", chat.runs_with);
    let whose = if chat.same_project {
        "the project you are in"
    } else {
        "another project than yours"
    };
    let _ = writeln!(out, "Project folder: `{}` ({whose})", record.project_root);
    if let Some(branch) = &chat.branch {
        let _ = writeln!(out, "Git branch of that folder now: {branch}");
    }
    let _ = writeln!(out, "Now: {}", chat.now);
    if !chat.background.is_empty() {
        let _ = writeln!(out, "In the background: {}", chat.background.join("; "));
    }
    let _ = writeln!(out, "Last active: {}", chat.last_active);

    let (Some(first), Some(last)) = (chat.messages.first(), chat.messages.last()) else {
        out.push_str("Nothing was said in it yet.");
        return out;
    };
    let _ = writeln!(
        out,
        "Messages: {}, numbered from #{} to #{} with numbers left out in between",
        chat.messages.len(),
        first.seq,
        last.seq
    );
    let files = changed_files(chat.messages, &record.project_root, FILES);
    let _ = writeln!(out, "\nFiles it changed:\n{files}");

    let mut quote = |title: &str, message: &CanonicalMessage, most: usize| {
        let words = cut_middle(message.text.trim(), most);
        let _ = writeln!(out, "\n{title} (#{}):\n{words}", message.seq);
    };
    let pointed = chat
        .pointed_at
        .and_then(|id| chat.messages.iter().find(|message| message.id == id));
    if let Some(message) = pointed {
        quote("The message the user points you to", message, POINTED);
    }
    let of = |kind: MessageKind| {
        chat.messages
            .iter()
            .filter(move |message| message.kind == kind)
    };
    let first = of(MessageKind::User).next();
    let latest = of(MessageKind::User)
        .next_back()
        .filter(|latest| first.is_none_or(|first| first.seq != latest.seq));
    let answer = of(MessageKind::Assistant).next_back();
    for (title, message, most) in [
        ("First request", first, REQUEST),
        ("Latest request", latest, REQUEST),
        ("Latest answer", answer, ANSWER),
    ] {
        if let Some(message) =
            message.filter(|message| pointed.is_none_or(|pointed| pointed.seq != message.seq))
        {
            quote(title, message, most);
        }
    }
    out.trim_end().to_owned()
}

/// A chat's name on one line, short enough to go in a sentence.
pub fn short_title(title: &str) -> String {
    one_line(&title.replace(['"', '\u{201c}', '\u{201d}'], "'"), 80)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NewConversation, NewMessage};
    use crate::store::SessionStore;

    #[test]
    fn a_long_chat_is_told_in_few_words() {
        let db = SessionStore::open_in_memory().expect("open");
        let mut registry = projects::Registry::default();
        let id = registry.add(std::path::Path::new("/work/app"), 1, || 1);
        let project = registry.get(&id).expect("project").clone();
        db.save_projects(&[(0, project.clone())]).expect("project");
        let record = db
            .create_conversation(NewConversation {
                id: "conv-1".to_owned(),
                project_id: project.id.0.clone(),
                checkout_id: None,
                title: "Port the parser".to_owned(),
                active_provider: "claude".to_owned(),
                active_native_session_id: None,
                agent: None,
                permission: None,
                model: None,
                adopted: false,
                created_at: 1,
            })
            .expect("made");
        let say = |message| db.append_message("conv-1", message).expect("stored");
        say(NewMessage::user("Port the parser to Rust.", None, 1));
        for _ in 0..200 {
            say(NewMessage::assistant("Working on it. ".repeat(40), None, 2));
        }
        let decision = say(NewMessage::assistant("We keep SQLite.", None, 3));
        say(NewMessage::user("And the lexer?", None, 4));
        say(NewMessage::assistant("Done.", None, 5));
        let messages = db.messages("conv-1", None).expect("read");
        let words = overview(&Overview {
            record: &record,
            runs_with: "Claude".to_owned(),
            same_project: false,
            branch: Some("main".to_owned()),
            now: "idle".to_owned(),
            background: Vec::new(),
            last_active: "2 min ago".to_owned(),
            messages: &messages,
            pointed_at: Some(decision.id),
        });
        assert!(words.len() < 2_000, "{} is too long", words.len());
        assert!(words.contains("another project"));
        assert!(words.contains("Messages: 204, numbered"));
        assert!(words.contains(&format!(
            "points you to (#{}):\nWe keep SQLite.",
            decision.seq
        )));
        assert!(words.contains("):\nAnd the lexer?"));
        assert!(words.contains("):\nDone."));
    }
}
