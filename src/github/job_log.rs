//! A CI job's log, read for showing: each line's time and kind (a group's
//! title, an error, a command, ...), ANSI colors stripped, and which step
//! each line belongs to.
//!
//! GitHub sends a job's log as one text, each line stamped with its time
//! (`2024-05-01T12:30:00.1234567Z ...`). Steps carry their start and end
//! times, to the second, so lines are dealt out to steps by time.

use std::collections::HashMap;
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use forge::{JobStep, RunConclusion, parse_time};

/// How a line reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineKind {
    Plain,
    /// `##[group]`: a section's title.
    Group,
    Error,
    Warning,
    Notice,
    /// `[command]`: what the runner ran.
    Command,
    Debug,
}

#[derive(Debug, Clone)]
pub(crate) struct LogLine {
    /// Seconds since the epoch; continuation lines take the last stamp.
    pub at: Option<u64>,
    pub kind: LineKind,
    pub text: String,
}

#[derive(Debug, Default)]
pub(crate) struct JobLog {
    pub lines: Vec<LogLine>,
    /// Each step's lines, by step number.
    by_step: HashMap<u64, Range<usize>>,
}

impl JobLog {
    /// Reads `text`, dealing its lines out to `steps`.
    pub(crate) fn parse(text: &str, steps: &[JobStep]) -> Self {
        let mut lines = Vec::new();
        let mut last = None;
        for raw in text.lines() {
            let raw = raw.trim_start_matches('\u{feff}');
            let (at, rest) = match stamp(raw) {
                Some((at, rest)) => (Some(at), rest),
                None => (last, raw),
            };
            last = at.or(last);
            let rest = strip_ansi(rest);
            let (kind, text) = classify(&rest);
            if kind == LineKind::Plain && text.starts_with("##[endgroup]") {
                continue;
            }
            lines.push(LogLine {
                at: last,
                kind,
                text,
            });
        }
        let by_step = deal(&lines, steps);
        Self { lines, by_step }
    }

    /// Step `number`'s lines.
    pub(crate) fn step(&self, number: u64) -> &[LogLine] {
        self.by_step
            .get(&number)
            .map_or(&[][..], |range| &self.lines[range.clone()])
    }
}

/// The time stamp at the start of a line, and the rest.
fn stamp(line: &str) -> Option<(u64, &str)> {
    let (stamp, rest) = line.split_once(' ').unwrap_or((line, ""));
    let bytes = stamp.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[10] != b'T' || !stamp.ends_with('Z') {
        return None;
    }
    let at = parse_time(stamp)?;
    Some((seconds(at), rest))
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Drops ANSI escape sequences (`ESC [ ... letter`).
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn classify(text: &str) -> (LineKind, String) {
    for (marker, kind) in [
        ("##[group]", LineKind::Group),
        ("##[error]", LineKind::Error),
        ("##[warning]", LineKind::Warning),
        ("##[notice]", LineKind::Notice),
        ("##[debug]", LineKind::Debug),
        ("[command]", LineKind::Command),
    ] {
        if let Some(rest) = text.strip_prefix(marker) {
            return (kind, rest.to_owned());
        }
    }
    (LineKind::Plain, text.to_owned())
}

/// Each step's run of lines. Lines come in time order; a line goes to the
/// step on at its time. Steps are timed to the second, so at a second two
/// steps share, the line stays with the step still running.
fn deal(lines: &[LogLine], steps: &[JobStep]) -> HashMap<u64, Range<usize>> {
    let timed: Vec<(u64, u64, u64, &str)> = steps
        .iter()
        .filter(|step| step.conclusion != Some(RunConclusion::Skipped))
        .filter_map(|step| {
            let start = seconds(step.started_at?);
            let end = step.completed_at.map_or(u64::MAX, seconds);
            Some((step.number, start, end, step.name.as_str()))
        })
        .collect();
    let mut by_step: HashMap<u64, Range<usize>> = HashMap::new();
    if timed.is_empty() {
        return by_step;
    }
    let mut current = 0;
    for (ix, line) in lines.iter().enumerate() {
        if let Some(at) = line.at {
            while current + 1 < timed.len() {
                let (_, start, end, _) = timed[current];
                let (_, next_start, _, next_name) = timed[current + 1];
                let past_end = at > end;
                let next_began = at >= next_start && next_start > start;
                // Within a shared second, the next step's first line says
                // it began.
                let next_opens = at >= next_start && opens(next_name, line);
                if past_end || next_began || next_opens {
                    current += 1;
                } else {
                    break;
                }
            }
        }
        let number = timed[current].0;
        by_step
            .entry(number)
            .and_modify(|range| range.end = ix + 1)
            .or_insert(ix..ix + 1);
    }
    by_step
}

/// Whether `line` is how the runner starts the step named `step`: its
/// `Run ...` group, a post step's cleanup, or the job's wrap-up.
fn opens(step: &str, line: &LogLine) -> bool {
    match line.kind {
        LineKind::Group => line.text.trim() == step.trim(),
        LineKind::Plain => {
            (step.starts_with("Post ") && line.text.starts_with("Post job cleanup"))
                || (step == "Complete job" && line.text.starts_with("Cleaning up orphan processes"))
        }
        _ => false,
    }
}
