//! Provider-independent conversation compaction and handoff delivery.
//!
//! The summary is a selection, not a rewrite: what the user first asked for,
//! the files the agents changed, and the newest messages word for word, as
//! many as the destination provider's character budget holds. It says how
//! much it left out. It reads only canonical, visible conversation data (user
//! messages, assistant replies and tool outcomes) and never reasoning, and
//! the same history always gives the same summary.
//!
//! A completed summary is not sent immediately. When the user sends their
//! next message, [`build_handoff_package`] combines the summary, any recent
//! canonical messages the summary did not cover, relevant tool outcomes and
//! the new user message into one provider prompt. The user's message is
//! still stored as its own canonical message.

use crate::model::{CanonicalMessage, MessageKind};

/// Hard upper bounds, in characters, for a prepared summary per destination.
const CLAUDE_SUMMARY_BUDGET: usize = 16_000;
const CODEX_SUMMARY_BUDGET: usize = 12_000;
const OPENCODE_SUMMARY_BUDGET: usize = 14_000;
const DEFAULT_SUMMARY_BUDGET: usize = 12_000;

/// The summary character budget for a destination provider.
pub fn summary_budget_for_provider(provider: &str) -> usize {
    match provider {
        "claude" => CLAUDE_SUMMARY_BUDGET,
        "codex" => CODEX_SUMMARY_BUDGET,
        "opencode" => OPENCODE_SUMMARY_BUDGET,
        _ => DEFAULT_SUMMARY_BUDGET,
    }
}

/// Everything compaction needs to know about one handoff.
#[derive(Clone, Debug)]
pub struct CompactionInput {
    /// Conversation title.
    pub title: String,
    /// Project folder.
    pub project_root: String,
    /// Provider being left.
    pub from_provider: String,
    /// Destination provider.
    pub to_provider: String,
    /// Providers used before the current one, oldest first.
    pub prior_providers: Vec<String>,
    /// Canonical history up to the handoff snapshot, oldest first.
    pub messages: Vec<CanonicalMessage>,
    /// Maximum summary length in characters.
    pub budget_chars: usize,
}

/// The least room worth filling with part of a message.
const MIN_PART: usize = 160;

/// The most of a tool call that is kept. Their stored text is a short line.
const TOOL_CHARS: usize = 300;

/// Compacts canonical history into a bounded handoff summary.
pub fn compact_conversation(input: &CompactionInput) -> String {
    let budget = input.budget_chars.max(400);
    let about = section("About this conversation", &about(input));
    let files = section("Files changed", &changed_files(input, budget / 6));
    let messages = &input.messages;
    let room = budget.saturating_sub(char_count(&about) + char_count(&files) + 160);

    // Everything, when it fits. Otherwise the first request and, when a long
    // turn has pushed it out, the latest one are kept beside the newest
    // messages.
    let mut newest = Newest::that_fit(messages, room);
    let mut pinned = String::new();
    if !newest.is_everything() {
        let mut requests = messages
            .iter()
            .enumerate()
            .filter(|(_, message)| message.kind == MessageKind::User);
        let first = requests.next();
        let latest = requests.next_back();
        for (title, request) in [("First request", first), ("Latest request", latest)] {
            let Some((_, message)) = request.filter(|(index, _)| *index < newest.start) else {
                continue;
            };
            let text = section(title, &cut_middle(message.text.trim(), budget / 6));
            let left = room.saturating_sub(char_count(&pinned) + char_count(&text));
            pinned.push_str(&text);
            newest = Newest::that_fit(messages, left);
        }
    }

    let mut out = String::from("# Conversation handoff summary\n\n");
    out.push_str(&about);
    out.push_str(&pinned);
    out.push_str(&files);
    out.push_str(&section("Newest messages", &newest.text(messages.len())));
    cut_middle(out.trim_end(), budget)
}

/// One titled part of the summary.
fn section(title: &str, body: &str) -> String {
    format!("## {title}\n{body}\n\n")
}

/// The conversation's name and folder, and the providers it ran on.
fn about(input: &CompactionInput) -> String {
    let mut path = input.prior_providers.clone();
    if path.last() != Some(&input.from_provider) {
        path.push(input.from_provider.clone());
    }
    path.push(input.to_provider.clone());
    format!(
        "Title: {}\nProject folder: `{}`\nProviders: {}\nPrivate reasoning is not included.",
        one_line(&input.title, 120),
        input.project_root,
        path.join(" → ")
    )
}

/// The files successful edits touched, latest first, in at most about `max`
/// characters.
fn changed_files(input: &CompactionInput, max: usize) -> String {
    let mut files: Vec<String> = Vec::new();
    let edits = input.messages.iter().rev().filter(|message| {
        message.kind == MessageKind::Tool
            && message.tool_ok == Some(true)
            && is_edit_tool(tool_name(message))
    });
    for edit in edits {
        for path in path_tokens(&edit.text) {
            let path = inside(&path, &input.project_root);
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    if files.is_empty() {
        return "No edits were recorded; commands may still have changed files.".to_owned();
    }
    let mut out = String::new();
    for (index, file) in files.iter().enumerate() {
        let line = format!("- `{file}`\n");
        if char_count(&out) + char_count(&line) > max {
            out.push_str(&format!("- and {} more\n", files.len() - index));
            break;
        }
        out.push_str(&line);
    }
    out.trim_end().to_owned()
}

/// `path` as seen from the project folder, when it lies inside it.
fn inside(path: &str, root: &str) -> String {
    let path = path.replace('\\', "/");
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    match path.get(..root.len()) {
        Some(start) if !root.is_empty() && start.eq_ignore_ascii_case(root) => path[root.len()..]
            .strip_prefix('/')
            .map_or_else(|| path.clone(), str::to_owned),
        _ => path,
    }
}

/// The end of a conversation, as much of it as fits.
struct Newest {
    /// The oldest message in it.
    start: usize,
    /// Whether only part of that message fits.
    cut: bool,
    /// The messages, oldest first.
    messages: Vec<String>,
}

impl Newest {
    /// Takes messages from the newest back until `room` characters are used.
    /// The one that no longer fits is cut rather than dropped.
    fn that_fit(messages: &[CanonicalMessage], room: usize) -> Self {
        let mut newest = Self {
            start: messages.len(),
            cut: false,
            messages: Vec::new(),
        };
        let mut left = room;
        for (index, message) in messages.iter().enumerate().rev() {
            let text = message_text(message);
            let length = char_count(&text) + 2;
            if length > left {
                if left >= MIN_PART {
                    newest.start = index;
                    newest.cut = true;
                    newest.messages.push(cut_middle(&text, left - 2));
                }
                break;
            }
            left -= length;
            newest.start = index;
            newest.messages.push(text);
        }
        newest.messages.reverse();
        newest
    }

    fn is_everything(&self) -> bool {
        self.start == 0 && !self.cut
    }

    fn text(&self, total: usize) -> String {
        if total == 0 {
            return "Nothing was said before this handoff.".to_owned();
        }
        let mut out = if self.is_everything() {
            format!("The whole conversation, {total} messages, word for word.\n\n")
        } else {
            format!(
                "The last {} of {total} messages, word for word; the earlier ones are left out.\n\n",
                self.messages.len()
            )
        };
        out.push_str(&self.messages.join("\n\n"));
        out
    }
}

/// One message as the destination provider reads it.
fn message_text(message: &CanonicalMessage) -> String {
    match message.kind {
        MessageKind::User => format!("User: {}", message.text.trim()),
        MessageKind::Assistant => format!("Assistant: {}", message.text.trim()),
        MessageKind::Tool => {
            let state = match message.tool_ok {
                Some(true) => "succeeded",
                Some(false) => "failed",
                None => "incomplete",
            };
            format!(
                "Tool {} ({state}): {}",
                tool_name(message),
                one_line(&message.text, TOOL_CHARS)
            )
        }
    }
}

/// Builds the provider prompt delivered with the user's next message after a
/// completed handoff. The new user message is repeated as its own final block
/// and is stored separately as a canonical user message by the caller.
pub fn build_handoff_package(
    summary: &str,
    recent: &[CanonicalMessage],
    new_user_message: &str,
    destination_provider: &str,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "You are continuing an openAE conversation on {destination_provider}. \
         The conversation previously ran on another provider. Use the prepared \
         handoff summary and the recent canonical messages below as context, \
         then answer the user's new message. Do not repeat the summary unless it helps.\n\n"
    ));
    out.push_str("## Prepared handoff summary\n\n");
    out.push_str(summary.trim());
    out.push_str("\n\n## Recent messages not covered by the summary\n\n");
    if recent.is_empty() {
        out.push_str("(none)\n");
    } else {
        for message in recent {
            out.push_str(&message_text(message));
            out.push('\n');
        }
    }
    out.push_str("\n## New user message\n\n");
    out.push_str(new_user_message.trim());
    out
}

fn one_line(text: &str, max_chars: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&normalized, max_chars)
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if char_count(text) <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// `text` in at most `max` characters, leaving out its middle: what a message
/// is about is mostly at its start, and what came of it at its end.
fn cut_middle(text: &str, max: usize) -> String {
    const LEFT_OUT: &str = " […] ";
    let count = char_count(text);
    if count <= max {
        return text.to_owned();
    }
    let keep = max.saturating_sub(char_count(LEFT_OUT));
    let end = keep / 2;
    let mut out: String = text.chars().take(keep - end).collect();
    out.push_str(LEFT_OUT);
    out.extend(text.chars().skip(count - end));
    out
}

fn tool_name(message: &CanonicalMessage) -> &str {
    message.tool_name.as_deref().unwrap_or("tool")
}

/// Whether a tool of any provider changes files: `Edit`, `MultiEdit`,
/// `NotebookEdit` and `Write`, `fileChange`, `edit`, `write` and `patch`.
fn is_edit_tool(name: &str) -> bool {
    matches!(
        name.to_lowercase().replace(['_', '-'], "").as_str(),
        "edit"
            | "editfile"
            | "multiedit"
            | "notebookedit"
            | "write"
            | "writefile"
            | "filechange"
            | "patch"
            | "applypatch"
    )
}

fn path_tokens(text: &str) -> Vec<String> {
    let extensions = [
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".json", ".toml", ".md", ".css", ".html", ".sql",
        ".py", ".yml", ".yaml", ".txt", ".sh", ".ps1",
    ];
    let mut paths = Vec::new();
    for raw in text.split_whitespace() {
        let token = raw.trim_matches(|ch: char| {
            matches!(
                ch,
                '(' | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '"'
                    | '\''
                    | '`'
                    | ','
                    | ';'
                    | ':'
                    | '.'
                    | '!'
                    | '?'
            )
        });
        if token.len() < 3 || token.starts_with("http://") || token.starts_with("https://") {
            continue;
        }
        let lower = token.to_lowercase();
        let looks_like_path = (token.contains('/') || token.contains('\\'))
            && token.chars().any(|ch| ch.is_ascii_alphanumeric())
            || extensions.iter().any(|ext| lower.ends_with(ext));
        if looks_like_path && !paths.iter().any(|seen| seen == token) {
            paths.push(token.to_owned());
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(seq: i64, kind: MessageKind, text: &str) -> CanonicalMessage {
        CanonicalMessage {
            id: seq,
            conversation_id: "conv".to_owned(),
            seq,
            kind,
            text: text.to_owned(),
            tool_name: None,
            tool_ok: None,
            tool_ref: None,
            provider_id: Some("claude".to_owned()),
            execution_id: None,
            handoff_id: None,
            created_at: seq,
            provider_key: None,
        }
    }

    fn sample_input(budget_chars: usize) -> CompactionInput {
        let mut messages = vec![
            message(
                1,
                MessageKind::User,
                "Build a SQLite session store. We decided to use a separate app-sessions crate. Keep migrations non-destructive; never delete provider native sessions.",
            ),
            message(
                2,
                MessageKind::Assistant,
                "I designed the schema around conversations and provider participations. The architecture uses a canonical message table and versioned handoff rows. I implemented src/chat/store.rs and updated docs/plan.md.",
            ),
            {
                let mut tool = message(3, MessageKind::Tool, "src/chat/store.rs");
                tool.tool_name = Some("edit_file".to_owned());
                tool.tool_ok = Some(true);
                tool
            },
            {
                let mut tool = message(
                    4,
                    MessageKind::Tool,
                    "permission denied while writing sessions.db",
                );
                tool.tool_name = Some("write_file".to_owned());
                tool.tool_ok = Some(false);
                tool
            },
            message(
                5,
                MessageKind::User,
                "Fix the failing migration test, then add handoff tests. TODO: verify Windows paths.",
            ),
            message(
                6,
                MessageKind::Assistant,
                "Fixed the migration test and added handoff tests. Still need to verify Windows paths.",
            ),
        ];
        messages[1].provider_id = Some("claude".to_owned());
        CompactionInput {
            title: "Session store".to_owned(),
            project_root: "D:/work/openae".to_owned(),
            from_provider: "claude".to_owned(),
            to_provider: "codex".to_owned(),
            prior_providers: vec!["opencode".to_owned(), "claude".to_owned()],
            messages,
            budget_chars,
        }
    }

    #[test]
    fn a_short_conversation_is_kept_word_for_word() {
        let input = sample_input(16_000);
        let summary = compact_conversation(&input);
        for message in &input.messages {
            assert!(summary.contains(&message.text), "missing {}", message.text);
        }
        assert!(summary.contains("The whole conversation, 6 messages"));
        assert!(!summary.contains("## First request"));
        assert!(summary.contains("opencode → claude → codex"));
        // Only edits that worked changed a file.
        assert!(summary.contains("## Files changed\n- `src/chat/store.rs`\n\n"));
    }

    #[test]
    fn a_long_conversation_keeps_its_requests_and_its_newest_messages() {
        let mut messages = vec![message(1, MessageKind::User, "Port the parser to Rust.")];
        for seq in 2..200 {
            messages.push(message(
                seq,
                MessageKind::Assistant,
                &format!("Step {seq} of the port. {}", "Detail. ".repeat(20)),
            ));
        }
        messages.push(message(200, MessageKind::User, "Now the lexer."));
        for seq in 201..400 {
            let mut tool = message(
                seq,
                MessageKind::Tool,
                &"D:/work/openae/src/lexer.rs ".repeat(6),
            );
            tool.tool_name = Some("Edit".to_owned());
            tool.tool_ok = Some(true);
            messages.push(tool);
        }
        messages.push(message(400, MessageKind::Assistant, "The lexer is ported."));
        let input = CompactionInput {
            messages,
            ..sample_input(4_000)
        };
        let summary = compact_conversation(&input);
        assert_eq!(summary, compact_conversation(&input));
        let length = char_count(&summary);
        assert!((3_600..=4_000).contains(&length), "{length} chars");
        assert!(summary.contains("## First request\nPort the parser to Rust."));
        assert!(summary.contains("## Latest request\nNow the lexer."));
        assert!(summary.contains("- `src/lexer.rs`"));
        assert!(summary.ends_with("Assistant: The lexer is ported."));
        assert!(!summary.contains("Step 2 of the port"));
    }

    #[test]
    fn a_message_larger_than_the_budget_keeps_both_ends() {
        let text = format!("Start. {} The end.", "é".repeat(10_000));
        let input = CompactionInput {
            messages: vec![message(1, MessageKind::User, &text)],
            ..sample_input(1_500)
        };
        let summary = compact_conversation(&input);
        assert!(char_count(&summary) <= 1_500);
        assert!(summary.contains("User: Start."));
        assert!(summary.ends_with("The end."));
    }

    #[test]
    fn handoff_package_combines_summary_recent_messages_and_new_user_message() {
        let summary = compact_conversation(&sample_input(16_000));
        let recent = vec![
            message(
                7,
                MessageKind::Assistant,
                "Added a helper for handoff tests.",
            ),
            {
                let mut tool = message(8, MessageKind::Tool, "cargo test passed");
                tool.tool_name = Some("shell".to_owned());
                tool.tool_ok = Some(true);
                tool
            },
        ];
        let package = build_handoff_package(&summary, &recent, "Now wire the sidebar.", "codex");
        assert!(package.contains("## Prepared handoff summary"));
        assert!(package.contains("app-sessions"));
        assert!(package.contains("## Recent messages not covered by the summary"));
        assert!(package.contains("Added a helper for handoff tests."));
        assert!(package.contains("Tool shell (succeeded): cargo test passed"));
        assert!(package.contains("## New user message\n\nNow wire the sidebar."));
        assert!(package.trim_end().ends_with("Now wire the sidebar."));
    }

    #[test]
    fn budgets_are_provider_specific() {
        assert!(summary_budget_for_provider("codex") < summary_budget_for_provider("claude"));
        assert!(summary_budget_for_provider("unknown") > 0);
    }
}
