//! The pull request tab's review work: comments on diff lines (with
//! suggested changes). The diff itself draws with the working tree's diff
//! widget (see [`super::view`]); this carries what a picked line means.

mod actions;
mod lines;
mod threads;

use gpui_kit::component::diff::{DiffLineRange, DiffSide};

/// A diff line (or lines) picked for a comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LineDraft {
    /// The file's path in the pull request.
    pub(super) path: String,
    /// `LEFT` (old) or `RIGHT` (new).
    pub(super) side: &'static str,
    /// The last line.
    pub(super) line: u64,
    /// The first line, when more than one.
    pub(super) start: Option<u64>,
}

impl LineDraft {
    /// What the diff widget's add button named: the selected range, or the
    /// one line alone.
    pub(super) fn from_range(range: &DiffLineRange) -> Self {
        let side = if range.side() == DiffSide::Original {
            "LEFT"
        } else {
            "RIGHT"
        };
        let line = range.end() as u64;
        let start = (range.side() == range.end_side() && range.start() < range.end())
            .then_some(range.start() as u64);
        Self {
            path: range.path().to_string(),
            side,
            line,
            start,
        }
    }

    /// The same lines as the widget's selection, to highlight them.
    pub(super) fn range(&self, path: impl Into<gpui_kit::SharedString>) -> DiffLineRange {
        let side = if self.side == "LEFT" {
            DiffSide::Original
        } else {
            DiffSide::Modified
        };
        let start = self.start.unwrap_or(self.line) as usize;
        DiffLineRange::new(path, side, start, self.line as usize)
    }

    fn words(&self) -> String {
        let side = if self.side == "LEFT" { "old" } else { "new" };
        match self.start {
            Some(start) => format!("{}, lines {start}–{} ({side})", self.path, self.line),
            None => format!("{}, line {} ({side})", self.path, self.line),
        }
    }
}

/// The text of the first ```` ```suggestion ```` block in a comment.
pub(super) fn suggestion(body: &str) -> Option<String> {
    let mut lines = body.lines();
    lines
        .by_ref()
        .find(|line| line.trim_start().starts_with("```suggestion"))?;
    let mut taken = Vec::new();
    for line in lines {
        if line.trim_start().starts_with("```") {
            return Some(taken.join("\n"));
        }
        taken.push(line);
    }
    None
}

/// `text` with lines `start..=end` (1-based) replaced by `with`, keeping
/// its line endings and final newline; `None` when the lines aren't there.
fn replace_lines(text: &str, start: u64, end: u64, with: &str) -> Option<String> {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<&str> = text.lines().collect();
    let (start, end) = (usize::try_from(start).ok()?, usize::try_from(end).ok()?);
    if start == 0 || end < start || end > lines.len() {
        return None;
    }
    lines.splice(start - 1..end, with.lines());
    let mut out = lines.join(newline);
    if text.ends_with('\n') {
        out.push_str(newline);
    }
    Some(out)
}
