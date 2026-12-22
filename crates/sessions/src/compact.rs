//! Provider-independent conversation compaction and handoff delivery.
//!
//! The compaction is deterministic and extractive: it reads only canonical,
//! visible conversation data (user messages, assistant replies and tool
//! outcomes) and never reasoning. Every required handoff section is present
//! in the output, and the whole summary is bounded by the destination
//! provider's character budget.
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

/// Compacts canonical history into a bounded, structured handoff summary.
pub fn compact_conversation(input: &CompactionInput) -> String {
    let budget = input.budget_chars.max(400);
    let user_messages: Vec<&CanonicalMessage> = input
        .messages
        .iter()
        .filter(|message| message.kind == MessageKind::User)
        .collect();
    let assistant_messages: Vec<&CanonicalMessage> = input
        .messages
        .iter()
        .filter(|message| message.kind == MessageKind::Assistant)
        .collect();
    let tool_messages: Vec<&CanonicalMessage> = input
        .messages
        .iter()
        .filter(|message| message.kind == MessageKind::Tool)
        .collect();

    let mut sections: Vec<(String, String)> = Vec::new();

    // Objective -------------------------------------------------------------
    let objective = if user_messages.is_empty() {
        "No user message was recorded before this handoff.".to_owned()
    } else {
        let mut lines = Vec::new();
        for message in user_messages.iter().take(2) {
            let cleaned = one_line(&message.text, 360);
            if !cleaned.is_empty() && !lines.contains(&cleaned) {
                lines.push(cleaned);
            }
        }
        if lines.is_empty() {
            "No user message was recorded before this handoff.".to_owned()
        } else {
            lines
                .into_iter()
                .enumerate()
                .map(|(index, line)| format!("{}. {line}", index + 1))
                .collect::<Vec<_>>()
                .join("\n")
        }
    };
    sections.push(("Objective".to_owned(), objective));

    // Decisions -------------------------------------------------------------
    let decision_lines = matching_lines(
        &user_messages,
        &assistant_messages,
        &[
            "decided",
            "decision",
            "we will",
            "we'll",
            "agreed",
            "instead",
            "chose",
            "choose ",
            "will use",
            "should use",
            "let's use",
            "switched to",
            "keep ",
        ],
        6,
        220,
    );
    sections.push((
        "Decisions".to_owned(),
        bullets_or(
            &decision_lines,
            "No explicit decisions were recorded in the canonical history.",
        ),
    ));

    // Current task / progress ----------------------------------------------
    let mut progress = Vec::new();
    if let Some(last_user) = user_messages.last() {
        progress.push(format!(
            "Latest request: {}",
            one_line(&last_user.text, 320)
        ));
    }
    if let Some(last_assistant) = assistant_messages.last() {
        let tail = last_non_empty_line(&last_assistant.text, 320);
        if !tail.is_empty() {
            progress.push(format!("Latest assistant update: {tail}"));
        }
    }
    if let Some(active_tool) = tool_messages
        .iter()
        .rev()
        .find(|tool| tool.tool_ok.is_none())
    {
        progress.push(format!(
            "Tool still in progress: {} — {}",
            tool_name(active_tool),
            one_line(&active_tool.text, 180)
        ));
    }
    if progress.is_empty() {
        progress.push("No task progress was recorded before the handoff.".to_owned());
    }
    sections.push(("Current Task and Progress".to_owned(), progress.join("\n")));

    // Completed work --------------------------------------------------------
    let mut completed = Vec::new();
    let mut tool_counts: Vec<(String, usize)> = Vec::new();
    for tool in &tool_messages {
        if tool.tool_ok == Some(true) {
            let name = tool_name(tool).to_owned();
            if let Some((_, count)) = tool_counts.iter_mut().find(|(seen, _)| *seen == name) {
                *count += 1;
            } else {
                tool_counts.push((name, 1));
            }
        }
    }
    if !tool_counts.is_empty() {
        completed.push(format!(
            "Successful tools: {}",
            tool_counts
                .iter()
                .map(|(name, count)| format!("{name} ×{count}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for line in matching_lines(
        &[],
        &assistant_messages,
        &[
            "completed",
            "finished",
            "implemented",
            "added",
            "fixed",
            "updated",
            "created",
            "done",
            "verified",
            "passes",
        ],
        5,
        200,
    ) {
        completed.push(line);
    }
    sections.push((
        "Completed Work".to_owned(),
        bullets_or(
            &completed,
            "No completed work was explicitly recorded in the canonical history.",
        ),
    ));

    // Outstanding work ------------------------------------------------------
    let outstanding = matching_lines(
        &user_messages,
        &assistant_messages,
        &[
            "todo",
            "remaining",
            "next step",
            "follow-up",
            "follow up",
            "pending",
            "still need",
            "not yet",
            "open question",
            "unfinished",
            "to do",
        ],
        6,
        220,
    );
    sections.push((
        "Outstanding Work".to_owned(),
        bullets_or(
            &outstanding,
            "No explicit outstanding items were recorded. Continue from the latest request.",
        ),
    ));

    // Architecture decisions ------------------------------------------------
    let architecture = matching_lines(
        &user_messages,
        &assistant_messages,
        &[
            "architecture",
            "module",
            "crate",
            "schema",
            "database",
            "sqlite",
            "table",
            "trait",
            "interface",
            "api",
            "pattern",
            "layer",
            "boundary",
            "token",
            "design",
            "component",
            "provider-independent",
            "canonical",
        ],
        6,
        220,
    );
    sections.push((
        "Architecture Decisions".to_owned(),
        bullets_or(
            &architecture,
            "No explicit architecture decisions were recorded; use the technical choices under Decisions.",
        ),
    ));

    // Files -----------------------------------------------------------------
    let mut files: Vec<String> = Vec::new();
    for message in &input.messages {
        for token in path_tokens(&message.text) {
            if !files.contains(&token) {
                files.push(token);
            }
            if files.len() >= 14 {
                break;
            }
        }
        if files.len() >= 14 {
            break;
        }
    }
    sections.push((
        "Files and Paths".to_owned(),
        bullets_or(
            &files
                .iter()
                .map(|path| format!("`{path}`"))
                .collect::<Vec<_>>(),
            "No file paths were mentioned in the canonical history.",
        ),
    ));

    // Code changes ----------------------------------------------------------
    let mut changes = Vec::new();
    for tool in &tool_messages {
        if is_edit_tool(tool_name(tool)) {
            let state = match tool.tool_ok {
                Some(true) => "succeeded",
                Some(false) => "failed",
                None => "incomplete",
            };
            changes.push(format!(
                "{} ({state}): {}",
                tool_name(tool),
                one_line(&tool.text, 180)
            ));
            if changes.len() >= 8 {
                break;
            }
        }
    }
    sections.push((
        "Code Changes".to_owned(),
        bullets_or(
            &changes,
            "No file edits were recorded in the canonical history.",
        ),
    ));

    // Tool results ----------------------------------------------------------
    let mut tools = Vec::new();
    for tool in tool_messages
        .iter()
        .rev()
        .take(10)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let state = match tool.tool_ok {
            Some(true) => "succeeded",
            Some(false) => "failed",
            None => "incomplete",
        };
        tools.push(format!(
            "{} ({state}): {}",
            tool_name(tool),
            one_line(&tool.text, 180)
        ));
    }
    sections.push((
        "Tool Results".to_owned(),
        bullets_or(
            &tools,
            "No tool calls were recorded in the canonical history.",
        ),
    ));

    // Errors and resolution -------------------------------------------------
    let mut errors: Vec<String> = Vec::new();
    for tool in &tool_messages {
        if tool.tool_ok == Some(false) {
            let line = format!(
                "Tool {} failed: {}",
                tool_name(tool),
                one_line(&tool.text, 180)
            );
            if !errors.contains(&line) {
                errors.push(line);
            }
        }
    }
    for line in matching_lines(
        &user_messages,
        &assistant_messages,
        &[
            "error",
            "failed",
            "failure",
            "fix",
            "fixed",
            "resolved",
            "workaround",
            "bug",
            "failing",
            "panic",
        ],
        6,
        220,
    ) {
        if !errors.contains(&line) {
            errors.push(line);
        }
    }
    errors.truncate(8);
    sections.push((
        "Errors and Resolution".to_owned(),
        bullets_or(&errors, "No errors or resolutions were recorded."),
    ));

    // Project state ---------------------------------------------------------
    let ok_tools = tool_messages
        .iter()
        .filter(|tool| tool.tool_ok == Some(true))
        .count();
    let failed_tools = tool_messages
        .iter()
        .filter(|tool| tool.tool_ok == Some(false))
        .count();
    let open_tools = tool_messages
        .iter()
        .filter(|tool| tool.tool_ok.is_none())
        .count();
    sections.push((
        "Project State".to_owned(),
        format!(
            "Project root: `{}`\nCanonical messages: {} ({} user, {} assistant, {} tool: {ok_tools} succeeded, {failed_tools} failed, {open_tools} incomplete).",
            input.project_root,
            input.messages.len(),
            user_messages.len(),
            assistant_messages.len(),
            tool_messages.len()
        ),
    ));

    // Constraints -----------------------------------------------------------
    let constraints = matching_lines(
        &user_messages,
        &[],
        &[
            "must",
            "never",
            "do not",
            "don't",
            "constraint",
            "keep ",
            "preserve",
            "only ",
            "avoid",
            "required",
            "should not",
        ],
        6,
        220,
    );
    sections.push((
        "Constraints".to_owned(),
        bullets_or(&constraints, "No explicit user constraints were recorded."),
    ));

    // Prior provider information -------------------------------------------
    let mut history = input.prior_providers.clone();
    if history.last().map(String::as_str) != Some(input.from_provider.as_str()) {
        history.push(input.from_provider.clone());
    }
    history.push(input.to_provider.clone());
    sections.push((
        "Prior Provider Information".to_owned(),
        format!(
            "Conversation \"{}\" is moving from {} to {}. Provider path: {}.\nProvider-native session ids do not transfer between providers. Continue from this summary and the canonical conversation history; private reasoning and chain-of-thought are intentionally excluded.",
            input.title,
            input.from_provider,
            input.to_provider,
            history.join(" → ")
        ),
    ));

    render_bounded(&sections, budget)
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
            match message.kind {
                MessageKind::User => {
                    out.push_str("User: ");
                    out.push_str(message.text.trim());
                    out.push('\n');
                }
                MessageKind::Assistant => {
                    out.push_str("Assistant: ");
                    out.push_str(message.text.trim());
                    out.push('\n');
                }
                MessageKind::Tool => {
                    out.push_str(&format_tool_line(message));
                    out.push('\n');
                }
            }
        }
    }
    out.push_str("\n## New user message\n\n");
    out.push_str(new_user_message.trim());
    out
}

fn render_bounded(sections: &[(String, String)], budget: usize) -> String {
    let mut bodies: Vec<String> = sections
        .iter()
        .map(|(_, body)| body.trim().to_owned())
        .collect();
    let render = |bodies: &[String]| -> String {
        let mut out = String::from("# Conversation handoff summary\n\n");
        for ((title, _), body) in sections.iter().zip(bodies) {
            out.push_str("## ");
            out.push_str(title);
            out.push('\n');
            out.push_str(body);
            out.push_str("\n\n");
        }
        out.trim_end().to_owned()
    };

    loop {
        let rendered = render(&bodies);
        if rendered.chars().count() <= budget {
            return rendered;
        }
        let Some(index) = bodies
            .iter()
            .enumerate()
            .filter(|(_, body)| body.chars().count() > 48)
            .max_by_key(|(index, body)| (body.chars().count(), std::cmp::Reverse(*index)))
            .map(|(index, _)| index)
        else {
            break;
        };
        let total = rendered.chars().count();
        let excess = total - budget;
        let current = bodies[index].chars().count();
        let target = current.saturating_sub(excess.max(1)).max(48);
        bodies[index] = truncate_chars(&bodies[index], target);
    }

    let rendered = render(&bodies);
    truncate_chars(&rendered, budget)
}

fn bullets_or(lines: &[String], fallback: &str) -> String {
    if lines.is_empty() {
        fallback.to_owned()
    } else {
        lines
            .iter()
            .map(|line| format!("- {line}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn matching_lines(
    user: &[&CanonicalMessage],
    assistant: &[&CanonicalMessage],
    cues: &[&str],
    limit: usize,
    max_chars: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    for message in user.iter().chain(assistant.iter()) {
        for line in message.text.lines() {
            let normalized = one_line(line, max_chars);
            if normalized.is_empty() {
                continue;
            }
            let lower = normalized.to_lowercase();
            if cues.iter().any(|cue| lower.contains(cue)) && !out.contains(&normalized) {
                out.push(normalized);
                if out.len() >= limit {
                    return out;
                }
            }
        }
    }
    out
}

fn one_line(text: &str, max_chars: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&normalized, max_chars)
}

fn last_non_empty_line(text: &str, max_chars: usize) -> String {
    text.lines()
        .rev()
        .map(|line| one_line(line, max_chars))
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    if max_chars == 0 {
        return String::new();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn tool_name(message: &CanonicalMessage) -> &str {
    message.tool_name.as_deref().unwrap_or("tool")
}

fn is_edit_tool(name: &str) -> bool {
    let lower = name.to_lowercase();
    [
        "edit", "write", "patch", "apply", "create", "replace", "delete", "rename",
    ]
    .iter()
    .any(|cue| lower.contains(cue))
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

fn format_tool_line(message: &CanonicalMessage) -> String {
    let state = match message.tool_ok {
        Some(true) => "succeeded",
        Some(false) => "failed",
        None => "incomplete",
    };
    format!(
        "Tool {} ({state}): {}",
        tool_name(message),
        message.text.trim()
    )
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
    fn summary_contains_every_handoff_section_and_provider_information() {
        let summary = compact_conversation(&sample_input(16_000));
        for heading in [
            "## Objective",
            "## Decisions",
            "## Current Task and Progress",
            "## Completed Work",
            "## Outstanding Work",
            "## Architecture Decisions",
            "## Files and Paths",
            "## Code Changes",
            "## Tool Results",
            "## Errors and Resolution",
            "## Project State",
            "## Constraints",
            "## Prior Provider Information",
        ] {
            assert!(
                summary.contains(heading),
                "missing {heading} in:\n{summary}"
            );
        }
        assert!(summary.contains("app-sessions"));
        assert!(summary.contains("src/chat/store.rs"));
        assert!(summary.contains("write_file"));
        assert!(summary.contains("never delete provider native sessions"));
        assert!(summary.contains("opencode → claude → codex"));
        assert!(summary.contains("chain-of-thought are intentionally excluded"));
    }

    #[test]
    fn summary_is_deterministic_and_respects_the_destination_budget() {
        let input = sample_input(1_500);
        let first = compact_conversation(&input);
        let second = compact_conversation(&input);
        assert_eq!(first, second);
        assert!(
            first.chars().count() <= 1_500,
            "summary was {} chars",
            first.chars().count()
        );
        assert!(first.contains("## Prior Provider Information"));
        assert!(first.contains("## Objective"));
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
