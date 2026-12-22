//! From what a piece of code is to how it is drawn, and the brace folds.

use std::ops::Range;

use gpui_kit::component::input::FoldRange;
use gpui_kit::{FontStyle, FontWeight, HighlightStyle};
use settings::SyntaxRole;

use super::LONG_LINE_BYTES;
use super::rules::Paint;
use crate::ui::runtime::{self, SyntaxPalette};

/// The theme's code colors at one moment.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Inks(SyntaxPalette);

impl Inks {
    pub(super) fn now() -> Self {
        Self(runtime::with(|runtime| runtime.palette.syntax))
    }

    pub(super) fn style(&self, paint: Paint) -> HighlightStyle {
        let color = |role| Some(self.0.get(role).into());
        match paint {
            Paint::Text => HighlightStyle::default(),
            Paint::Role(role) => HighlightStyle {
                color: color(role),
                font_style: (role == SyntaxRole::Comment).then_some(FontStyle::Italic),
                ..HighlightStyle::default()
            },
            Paint::Strong => HighlightStyle {
                color: color(SyntaxRole::Variable),
                font_weight: Some(FontWeight::BOLD),
                ..HighlightStyle::default()
            },
            Paint::Emphasis => HighlightStyle {
                color: color(SyntaxRole::Number),
                font_style: Some(FontStyle::Italic),
                ..HighlightStyle::default()
            },
        }
    }
}

/// Turns the highlights overlapping `range` into gap-free style runs.
/// `highlights` is ordered and non-overlapping, so the first candidate is
/// found by binary search rather than a scan of the whole document.
pub(super) fn resolve_styles(
    highlights: &[(Range<usize>, Paint)],
    range: &Range<usize>,
    inks: &Inks,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let first = highlights.partition_point(|(highlight, _)| highlight.end <= range.start);
    let mut runs = Vec::new();
    let mut cursor = range.start;
    for (highlight, paint) in &highlights[first..] {
        if highlight.start >= range.end {
            break;
        }
        let start = highlight.start.max(range.start);
        let end = highlight.end.min(range.end);
        if start >= end || end <= cursor {
            continue;
        }
        let start = start.max(cursor);
        if cursor < start {
            runs.push((cursor..start, HighlightStyle::default()));
        }
        runs.push((start..end, inks.style(*paint)));
        cursor = end;
    }
    if cursor < range.end {
        runs.push((cursor..range.end, HighlightStyle::default()));
    }
    runs
}

/// Fold candidates from matching braces outside strings and line comments,
/// as gpui-component's syntect highlighter finds them.
pub(super) fn brace_fold_ranges(text: &str) -> Vec<FoldRange> {
    let mut starts = Vec::new();
    let mut ranges = Vec::new();
    for (line_number, line) in text.lines().enumerate() {
        if line.len() > LONG_LINE_BYTES {
            continue;
        }
        let mut chars = line.chars().peekable();
        let mut quote = None;
        let mut escaped = false;
        while let Some(character) = chars.next() {
            match quote {
                Some(open) => {
                    if escaped {
                        escaped = false;
                    } else if character == '\\' {
                        escaped = true;
                    } else if character == open {
                        quote = None;
                    }
                }
                None => match character {
                    '/' if chars.peek() == Some(&'/') => break,
                    '#' => break,
                    '"' | '\'' | '`' => quote = Some(character),
                    '{' => starts.push(line_number),
                    '}' => {
                        if let Some(start) = starts.pop()
                            && line_number.saturating_sub(start) >= 2
                        {
                            ranges.push(FoldRange::new(start, line_number));
                        }
                    }
                    _ => {}
                },
            }
        }
    }
    ranges.sort_by_key(|range| range.start_line);
    ranges.dedup_by_key(|range| range.start_line);
    ranges
}
