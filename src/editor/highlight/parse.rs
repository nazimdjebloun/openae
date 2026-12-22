//! Parsing with syntect: a slice at a time within a time budget, a guess
//! ahead of the view, and one line at a time.

use std::collections::HashMap;
use std::ops::Range;
use std::time::Instant;

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

use super::styles::semantic_name;
use super::{
    Highlights, LONG_LINE_BYTES, LOOK_AHEAD_BYTES, LOOK_AHEAD_LEAD_BYTES, Resume, SYNTAXES,
};

/// Parses whole lines of `text` from `resume.offset`, until the end or the
/// `deadline`, moving `resume` past them. Returns their colors.
pub(super) fn parse_slice(
    text: &str,
    resume: &mut Resume,
    deadline: Option<Instant>,
) -> Highlights {
    let syntaxes = &*SYNTAXES;
    let mut names = HashMap::<Scope, Option<&'static str>>::new();
    let mut highlights = Highlights::new();
    let mut lines = 0usize;
    for line in LinesWithEndings::from(&text[resume.offset..]) {
        let offset = resume.offset;
        resume.offset += line.len();
        // Never styled by the editor; parsing it could take seconds. The
        // state carries on as if it weren't there.
        if line.len() <= LONG_LINE_BYTES {
            parse_line(
                syntaxes,
                line,
                offset,
                &mut resume.parser,
                &mut resume.scopes,
                &mut names,
                &mut highlights,
            );
        }
        lines += 1;
        // Checking the clock every few lines keeps it out of the profile.
        if lines.is_multiple_of(16) && deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            break;
        }
    }
    highlights
}

/// A quick parse of the text around `view`, starting from a fresh state a
/// little above it. Returns the range it covers and its colors.
pub(super) fn look_ahead(
    syntax: &SyntaxReference,
    text: &str,
    view: usize,
) -> (Range<usize>, Highlights) {
    let start = line_start_before(text, view.saturating_sub(LOOK_AHEAD_LEAD_BYTES));
    let end = (view + LOOK_AHEAD_BYTES).min(text.len());
    let mut resume = Resume {
        offset: start,
        ..Resume::start(syntax)
    };
    let syntaxes = &*SYNTAXES;
    let mut names = HashMap::new();
    let mut highlights = Highlights::new();
    for line in LinesWithEndings::from(&text[start..]) {
        if resume.offset >= end {
            break;
        }
        let offset = resume.offset;
        resume.offset += line.len();
        if line.len() <= LONG_LINE_BYTES {
            parse_line(
                syntaxes,
                line,
                offset,
                &mut resume.parser,
                &mut resume.scopes,
                &mut names,
                &mut highlights,
            );
        }
    }
    (start..resume.offset, highlights)
}

/// The start of the line holding byte `at` (on a char boundary).
pub(super) fn line_start_before(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    text[..at].rfind('\n').map_or(0, |newline| newline + 1)
}

/// Runs syntect over one line at `offset` and keeps the spans that map to a
/// highlight name.
pub(super) fn parse_line(
    syntaxes: &SyntaxSet,
    line: &str,
    offset: usize,
    parser: &mut ParseState,
    scopes: &mut ScopeStack,
    names: &mut HashMap<Scope, Option<&'static str>>,
    highlights: &mut Highlights,
) {
    let mut push = |range: Range<usize>, scopes: &ScopeStack, highlights: &mut Highlights| {
        if range.is_empty() {
            return;
        }
        // The innermost scope that names something wins, so the quotes of a
        // string color as the string rather than as punctuation.
        let name = scopes
            .scopes
            .iter()
            .rev()
            .find_map(|scope| *names.entry(*scope).or_insert_with(|| semantic_name(*scope)));
        if let Some(name) = name {
            match highlights.last_mut() {
                Some((last, last_name)) if last.end == range.start && *last_name == name => {
                    last.end = range.end;
                }
                _ => highlights.push((range, name)),
            }
        }
    };
    // A line syntect cannot parse keeps the scopes it started with; the next
    // line starts over from them rather than losing the document.
    if let Ok(operations) = parser.parse_line(line, syntaxes) {
        let mut cursor = 0;
        for (index, operation) in operations {
            push(offset + cursor..offset + index, scopes, highlights);
            let _ = scopes.apply(&operation);
            cursor = index;
        }
        push(offset + cursor..offset + line.len(), scopes, highlights);
    }
}
