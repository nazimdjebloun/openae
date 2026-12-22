//! The activity model behind the transcript's compact tool-call sections.
//!
//! Consecutive tool calls and reasoning steps are folded into one
//! [`ActivityGroup`]: a short, human summary plus the individual tool rows.
//! Reasoning text is never carried into this model; only the count of
//! reasoning steps is kept, so the transcript can say that the agent thought
//! without exposing private chain-of-thought content.

use std::path::{Path, PathBuf};

use agent::images::split_marks;

use crate::ui::glyph::Glyph;

/// How a tool call ended, as the row renders it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolState {
    Running,
    Done,
    Failed,
    Stopped,
}

impl ToolState {
    pub fn word(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Done => "Done",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
        }
    }

    pub fn is_running(self) -> bool {
        self == Self::Running
    }
}

/// The broad kind of work a tool call does, used for the group summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolCategory {
    Read,
    Edit,
    Run,
    Search,
    Fetch,
    Inspect,
    Other,
}

/// What a tool call reads as while it runs: its glyph, and a line such as
/// "Editing sidebar.rs".
pub fn doing(name: &str, summary: &str) -> (Glyph, String) {
    let (category, _) = classify_tool(name);
    let (summary, _) = split_marks(summary);
    let line = one_line(summary);
    let kind = glyph_of(name, category, &line);
    let verb = match category {
        ToolCategory::Read => "Reading",
        ToolCategory::Edit if kind == Glyph::Diff => "Patching",
        ToolCategory::Edit => "Editing",
        ToolCategory::Run if kind == Glyph::Test => "Testing",
        ToolCategory::Run => "Running",
        ToolCategory::Search => "Searching",
        ToolCategory::Fetch => "Fetching",
        ToolCategory::Inspect => "Looking through",
        ToolCategory::Other => "Using",
    };
    let about = match category {
        // A path is known by its file; the rest of it only pushes the name
        // out of the row.
        ToolCategory::Read | ToolCategory::Edit | ToolCategory::Inspect => line
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_owned(),
        ToolCategory::Other => humanize_tool(name),
        _ => line,
    };
    let words = if about.is_empty() {
        verb.to_owned()
    } else {
        format!("{verb} {about}")
    };
    (kind, words)
}

/// The glyph for a kind of work. A command that runs tests has its own, and
/// so does an edit that arrives as a patch.
pub fn glyph_of(name: &str, category: ToolCategory, summary: &str) -> Glyph {
    match category {
        ToolCategory::Read => Glyph::Read,
        ToolCategory::Edit if is_patch(name) => Glyph::Diff,
        ToolCategory::Edit => Glyph::Edit,
        ToolCategory::Run if runs_tests(summary) => Glyph::Test,
        ToolCategory::Run => Glyph::Run,
        ToolCategory::Search | ToolCategory::Inspect | ToolCategory::Fetch => Glyph::Search,
        ToolCategory::Other => Glyph::Think,
    }
}

/// Whether an edit tool applies a patch: OpenCode's `apply_patch`, and every
/// file change of Codex.
fn is_patch(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("patch") || name.replace('_', "").starts_with("filechange")
}

/// Whether a command line starts a test run. Only its first words count: a
/// finished command's summary is its output.
fn runs_tests(command: &str) -> bool {
    command
        .split(|ch: char| !ch.is_alphanumeric())
        .take(8)
        .any(|word| {
            matches!(
                word.to_ascii_lowercase().as_str(),
                "test" | "tests" | "pytest" | "nextest" | "jest" | "vitest" | "playwright"
            )
        })
}

/// One tool call in an activity group.
#[derive(Clone, Debug)]
pub struct ActivityTool {
    /// Stable key for this call's expand/collapse state.
    pub key: String,
    /// The provider's original tool name, kept for the expanded details.
    pub name: String,
    /// A short human verb for the compact row ("Read", "Ran", ...).
    pub verb: String,
    /// The summary line the provider reported (input, progress or output).
    pub summary: String,
    /// The pictures in its result, as openAE kept them.
    pub images: Vec<PathBuf>,
    pub state: ToolState,
    pub category: ToolCategory,
}

impl ActivityTool {
    pub fn new(
        key: String,
        name: String,
        summary: String,
        ok: Option<bool>,
        turn_active: bool,
    ) -> Self {
        let (category, verb) = classify_tool(&name);
        let (words, images) = split_marks(&summary);
        let summary = words.to_owned();
        let state = match ok {
            Some(true) => ToolState::Done,
            Some(false) => ToolState::Failed,
            None if turn_active => ToolState::Running,
            None => ToolState::Stopped,
        };
        Self {
            key,
            name,
            verb,
            summary,
            images,
            state,
            category,
        }
    }

    /// What the compact row shows after the verb: a single line of the
    /// summary, or the humanized tool name when the provider gave no summary
    /// and the verb differs from the raw name.
    pub fn row_detail(&self) -> String {
        let summary = one_line(&self.summary);
        if !summary.is_empty() {
            return summary;
        }
        if !self.verb.eq_ignore_ascii_case(&self.name) {
            one_line(&humanize_tool(&self.name))
        } else {
            String::new()
        }
    }
}

/// A run of consecutive tool calls and reasoning steps.
#[derive(Clone, Debug)]
pub struct ActivityGroup {
    /// Stable key for the group's collapse state.
    pub key: String,
    pub tools: Vec<ActivityTool>,
    /// Number of reasoning blocks folded into this group.
    pub thoughts: usize,
}

impl ActivityGroup {
    pub fn new(key: String) -> Self {
        Self {
            key,
            tools: Vec::new(),
            thoughts: 0,
        }
    }

    pub fn push_tool(&mut self, tool: ActivityTool) {
        self.tools.push(tool);
    }

    pub fn push_thought(&mut self) {
        self.thoughts += 1;
    }

    pub fn is_running(&self) -> bool {
        self.tools.iter().any(|tool| tool.state.is_running())
    }

    pub fn failed_count(&self) -> usize {
        self.tools
            .iter()
            .filter(|tool| tool.state == ToolState::Failed)
            .count()
    }

    /// A concise, non-reasoning description of the whole group.
    pub fn summary(&self) -> String {
        let mut reads = 0usize;
        let mut edits = 0usize;
        let mut runs = 0usize;
        let mut searches = 0usize;
        let mut fetches = 0usize;
        let mut inspects = 0usize;
        let mut others = 0usize;
        for tool in &self.tools {
            match tool.category {
                ToolCategory::Read => reads += 1,
                ToolCategory::Edit => edits += 1,
                ToolCategory::Run => runs += 1,
                ToolCategory::Search => searches += 1,
                ToolCategory::Fetch => fetches += 1,
                ToolCategory::Inspect => inspects += 1,
                ToolCategory::Other => others += 1,
            }
        }

        let mut parts = Vec::new();
        if self.thoughts > 0 {
            parts.push(match self.thoughts {
                1 => "Thought for a moment".to_owned(),
                count => format!("Thought {count} times"),
            });
        }
        if reads > 0 {
            parts.push(format!("read {reads} file{}", plural(reads)));
        }
        if edits > 0 {
            parts.push(format!("edited {edits} file{}", plural(edits)));
        }
        if runs > 0 {
            parts.push(format!("ran {runs} command{}", plural(runs)));
        }
        if searches > 0 {
            parts.push("searched the codebase".to_owned());
        }
        if inspects > 0 {
            parts.push(format!(
                "inspected {inspects} director{}",
                if inspects == 1 { "y" } else { "ies" }
            ));
        }
        if fetches > 0 {
            parts.push(format!("fetched {fetches} link{}", plural(fetches)));
        }
        if others > 0 {
            parts.push(format!("called {others} tool{}", plural(others)));
        }
        if parts.is_empty() {
            return "Activity".to_owned();
        }
        let mut summary = parts.join(" · ");
        capitalize_first(&mut summary);
        summary
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

fn capitalize_first(text: &mut str) {
    if let Some(first) = text.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
}

/// Collapses whitespace to one line, for the compact tool row.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How many words of a tool's text are checked against the disk. A command's
/// output can run to megabytes; the file it is about comes early.
const MENTION_WORDS: usize = 200;

/// Finds a real file listed in a tool's summary text, relative to the
/// workspace `root`. Returns the resolved path and an optional 1-based line
/// when the mention carried a `:line`, `:line:column` or `#Lline` suffix.
pub fn listed_file(root: &Path, text: &str) -> Option<(PathBuf, Option<u32>)> {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return None;
    }
    let trimmed = cleaned.trim_matches(|ch: char| {
        matches!(
            ch,
            '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';'
        )
    });
    if let Some(found) = resolve_mention(root, trimmed) {
        return Some(found);
    }
    for token in cleaned.split_whitespace().take(MENTION_WORDS) {
        let token = token.trim_matches(|ch: char| {
            matches!(
                ch,
                '`' | '"'
                    | '\''
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '<'
                    | '>'
                    | ','
                    | ';'
                    | '!'
                    | '?'
            )
        });
        if token.is_empty() {
            continue;
        }
        if let Some(found) = resolve_mention(root, token) {
            return Some(found);
        }
    }
    None
}

fn resolve_mention(root: &Path, token: &str) -> Option<(PathBuf, Option<u32>)> {
    let token = token.trim_end_matches(['.', ',', ';', ':']);
    if token.is_empty() {
        return None;
    }
    // Try the token as written first (plain paths, including Windows paths
    // with a drive-letter colon).
    if let Some(path) = resolve_path(root, token) {
        return Some((path, None));
    }
    // `path#L12` or `path#L12-L20`.
    if let Some((path_part, anchor)) = token.split_once("#L") {
        let line = parse_line(anchor)?;
        if let Some(path) = resolve_path(root, path_part) {
            return Some((path, Some(line)));
        }
    }
    // `path:12`, `path:12:4`, `path:12-20`: scan colons after any drive
    // prefix so Windows absolute paths still work.
    let start = if token.as_bytes().get(1) == Some(&b':') {
        2
    } else {
        0
    };
    for (offset, ch) in token.char_indices().skip(start) {
        if ch != ':' {
            continue;
        }
        let path_part = &token[..offset];
        let suffix = &token[offset + 1..];
        let Some(line) = parse_line(suffix) else {
            continue;
        };
        if let Some(path) = resolve_path(root, path_part) {
            return Some((path, Some(line)));
        }
    }
    None
}

fn parse_line(suffix: &str) -> Option<u32> {
    let digits: String = suffix
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    digits.parse().ok().filter(|line| *line > 0)
}

fn resolve_path(root: &Path, candidate: &str) -> Option<PathBuf> {
    if candidate.is_empty() || candidate.starts_with('-') {
        return None;
    }
    let path = Path::new(candidate);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    absolute.is_file().then_some(absolute)
}

/// Replaces separators with spaces and capitalizes the first word, for tools
/// with no provider-supplied human name.
pub fn humanize_tool(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch == '_' || ch == '-' || ch == '.' {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let mut words = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.is_empty() {
        return "Tool".to_owned();
    }
    capitalize_first(&mut words);
    words
}

/// What one of openAE's own tools did. Claude Code puts the server's name in
/// front of a tool's, and Codex doesn't.
fn own_tool_words(name: &str) -> Option<&'static str> {
    Some(match agent::tools::own_tool(name).unwrap_or(name) {
        "terminal_list" => "Listed terminals",
        "terminal_open" => "Opened a terminal",
        "terminal_read" => "Read a terminal",
        "terminal_write" => "Typed in a terminal",
        "terminal_wait" => "Waited for a terminal",
        "terminal_close" => "Closed a terminal",
        "browser_list" => "Listed browser pages",
        "browser_open" => "Opened a page",
        "browser_navigate" => "Went to a page",
        "browser_read" => "Read a page",
        "browser_click" => "Clicked on a page",
        "browser_fill" => "Filled in a page",
        "browser_upload" => "Gave a page files",
        "browser_press" => "Pressed a key on a page",
        "browser_hover" => "Pointed at a page",
        "browser_scroll" => "Scrolled a page",
        "browser_wait" => "Waited for a page",
        "browser_screenshot" => "Looked at a page",
        "browser_console" => "Read a page's console",
        "browser_network" => "Read a page's requests",
        "browser_run" => "Ran a script on a page",
        "browser_dialog" => "Answered a page",
        "browser_resize" => "Resized a page",
        "browser_close" => "Closed a page",
        _ => return None,
    })
}

/// Maps a provider tool name to its summary category and compact row verb.
fn classify_tool(name: &str) -> (ToolCategory, String) {
    let lower = name.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    let starts = |prefix: &str| compact.starts_with(prefix);
    let exact = |word: &str| compact == word;

    if let Some(words) = own_tool_words(&lower) {
        return (ToolCategory::Other, words.to_owned());
    }
    // Reasoning/todo helpers are called as tools; keep them as generic tools
    // with a quiet verb rather than misclassifying "todoread" as a file read.
    if starts("skill") || starts("task") || starts("todo") || starts("plan") {
        return (ToolCategory::Other, "Used".to_owned());
    }
    if starts("read")
        || starts("view")
        || starts("openfile")
        || starts("getfile")
        || starts("filecontent")
        || exact("imageview")
        || exact("cat")
        || exact("show")
    {
        return (ToolCategory::Read, "Read".to_owned());
    }
    if starts("edit")
        || starts("write")
        || starts("create")
        || starts("replace")
        || starts("patch")
        || starts("applypatch")
        || starts("multiedit")
        || starts("filechange")
        || compact.contains("strreplace")
    {
        let verb = if starts("write") || starts("create") {
            "Wrote"
        } else {
            "Edited"
        };
        return (ToolCategory::Edit, verb.to_owned());
    }
    if starts("grep")
        || starts("glob")
        || starts("search")
        || starts("find")
        || starts("ripgrep")
        || starts("codesearch")
        || compact.contains("websearch")
    {
        return (ToolCategory::Search, "Searched".to_owned());
    }
    if starts("bash")
        || starts("shell")
        || starts("powershell")
        || starts("terminal")
        || starts("exec")
        || starts("command")
        || starts("run")
        || exact("cmd")
    {
        return (ToolCategory::Run, "Ran".to_owned());
    }
    if starts("list") || starts("ls") || starts("dir") || starts("tree") || starts("inspect") {
        return (ToolCategory::Inspect, "Inspected".to_owned());
    }
    if starts("webfetch")
        || starts("fetch")
        || starts("http")
        || starts("curl")
        || compact.contains("url")
        || starts("browser")
    {
        return (ToolCategory::Fetch, "Fetched".to_owned());
    }

    (ToolCategory::Other, humanize_tool(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::prelude::*;

    #[test]
    fn summary_counts_work_without_reasoning_text() {
        let mut group = ActivityGroup::new("g".to_owned());
        group.push_thought();
        group.push_thought();
        group.push_tool(ActivityTool::new(
            "a".to_owned(),
            "read_file".to_owned(),
            "README.md".to_owned(),
            Some(true),
            false,
        ));
        group.push_tool(ActivityTool::new(
            "b".to_owned(),
            "grep".to_owned(),
            "fn main".to_owned(),
            Some(true),
            false,
        ));
        group.push_tool(ActivityTool::new(
            "c".to_owned(),
            "powershell".to_owned(),
            "cargo test".to_owned(),
            None,
            true,
        ));
        assert_eq!(
            group.summary(),
            "Thought 2 times · read 1 file · ran 1 command · searched the codebase"
        );
        assert!(group.is_running());
        assert_eq!(group.tools[2].verb, "Ran");
        assert_eq!(group.tools[2].state, ToolState::Running);
        assert_eq!(group.tools[2].row_detail(), "cargo test");
    }

    #[test]
    fn stopped_tools_are_not_shown_as_running() {
        let tool = ActivityTool::new(
            "a".to_owned(),
            "bash".to_owned(),
            "cargo run".to_owned(),
            None,
            false,
        );
        assert_eq!(tool.state, ToolState::Stopped);
        assert_eq!(tool.state.word(), "Stopped");
    }

    #[test]
    fn one_line_collapses_output_for_rows() {
        assert_eq!(one_line("line one\n\n  line two\t"), "line one line two");
        assert_eq!(humanize_tool("mcp_fetch_url"), "Mcp fetch url");
    }

    #[test]
    fn listed_file_resolves_real_workspace_files_and_line_numbers() {
        let dir = assert_fs::TempDir::new().expect("temp dir");
        dir.child("src")
            .child("chat")
            .create_dir_all()
            .expect("dirs");
        let file = dir.child("src").child("chat").child("panel.rs");
        file.write_str("fn main() {}\n").expect("file");
        let root = dir.path();

        let (path, line) = listed_file(root, "src/chat/panel.rs").expect("plain path");
        assert_eq!(path, root.join("src/chat/panel.rs"));
        assert_eq!(line, None);

        let (path, line) =
            listed_file(root, "Edited `src/chat/panel.rs:42:7` successfully").expect("path:line");
        assert_eq!(path, root.join("src/chat/panel.rs"));
        assert_eq!(line, Some(42));

        let (path, line) = listed_file(root, "src/chat/panel.rs#L12-L20").expect("anchor line");
        assert_eq!(path, root.join("src/chat/panel.rs"));
        assert_eq!(line, Some(12));

        let absolute = root.join("src/chat/panel.rs");
        let (path, line) =
            listed_file(root, &format!("Read {}", absolute.display())).expect("absolute");
        assert_eq!(path, absolute);
        assert_eq!(line, None);

        assert!(listed_file(root, "cargo test --workspace").is_none());
        assert!(listed_file(root, "src/chat/missing.rs").is_none());
    }
}
