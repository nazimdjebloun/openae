//! Reading a conflicted file's markers, for the three-way merge editor, and
//! the writes that settle a conflict git can't show as markers.
//!
//! Git writes each conflict into the working file as
//!
//! ```text
//! <<<<<<< ours
//! our lines
//! ||||||| base      (only in the diff3 style)
//! the lines both started from
//! =======
//! their lines
//! >>>>>>> theirs
//! ```
//!
//! [`parse_conflicts`] splits a file into the lines outside conflicts and
//! the conflicts themselves, each keeping its exact text (line endings
//! included) so a file written back with some conflicts left alone keeps
//! them byte for byte.

use std::path::Path;

use crate::GitError;
use crate::cli::{run_git, run_git_on_paths};

/// One conflict in a file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConflictHunk {
    /// The lines on our side (the branch checked out), endings kept.
    pub ours: String,
    /// The lines both sides started from, when git wrote them (diff3).
    pub base: Option<String>,
    /// The lines on their side (what is being merged in).
    pub theirs: String,
    /// What git wrote after `<<<<<<<`, such as `HEAD`.
    pub ours_label: String,
    /// What git wrote after `>>>>>>>`, such as the branch merged in.
    pub theirs_label: String,
    /// The hunk as it stands in the file, markers and all.
    pub raw: String,
    /// The line (0-based) its `<<<<<<<` is on.
    pub line: usize,
}

/// A piece of a conflicted file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    /// Lines outside any conflict.
    Same(String),
    /// A conflict, both sides and its markers.
    Conflict(ConflictHunk),
}

/// A conflicted file, split at its markers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConflictFile {
    /// The file's pieces, in order.
    pub chunks: Vec<Chunk>,
}

impl ConflictFile {
    /// The conflicts, in file order.
    pub fn conflicts(&self) -> impl Iterator<Item = &ConflictHunk> {
        self.chunks.iter().filter_map(|chunk| match chunk {
            Chunk::Conflict(hunk) => Some(hunk),
            Chunk::Same(_) => None,
        })
    }

    /// How many conflicts there are.
    pub fn conflict_count(&self) -> usize {
        self.conflicts().count()
    }

    /// Whether any conflict shows the base (diff3 style).
    pub fn has_base(&self) -> bool {
        self.conflicts().any(|hunk| hunk.base.is_some())
    }
}

/// Where in a hunk the parser is.
enum Part {
    Ours,
    Base,
    Theirs,
}

/// Splits `text` at git's conflict markers. A marker run left open at the
/// end (a damaged file) is kept as plain lines.
pub fn parse_conflicts(text: &str) -> ConflictFile {
    let mut chunks = Vec::new();
    let mut same = String::new();
    let mut hunk: Option<(ConflictHunk, Part)> = None;
    for (number, line) in text.split_inclusive('\n').enumerate() {
        let bare = line.trim_end_matches(['\n', '\r']);
        let Some((open, part)) = &mut hunk else {
            if let Some(label) = marker(bare, '<') {
                if !same.is_empty() {
                    chunks.push(Chunk::Same(std::mem::take(&mut same)));
                }
                let open = ConflictHunk {
                    ours_label: label.to_owned(),
                    raw: line.to_owned(),
                    line: number,
                    ..ConflictHunk::default()
                };
                hunk = Some((open, Part::Ours));
            } else {
                same.push_str(line);
            }
            continue;
        };
        open.raw.push_str(line);
        let closes = matches!(part, Part::Theirs) && marker(bare, '>').is_some();
        if closes {
            open.theirs_label = marker(bare, '>').unwrap_or_default().to_owned();
        } else if marker(bare, '|').is_some() && matches!(part, Part::Ours) {
            open.base = Some(String::new());
            *part = Part::Base;
        } else if bare == "=======" && !matches!(part, Part::Theirs) {
            *part = Part::Theirs;
        } else {
            match part {
                Part::Ours => open.ours.push_str(line),
                Part::Base => open.base.get_or_insert_default().push_str(line),
                Part::Theirs => open.theirs.push_str(line),
            }
        }
        if closes && let Some((done, _)) = hunk.take() {
            chunks.push(Chunk::Conflict(done));
        }
    }
    if let Some((open, _)) = hunk {
        same.push_str(&open.raw);
    }
    if !same.is_empty() {
        chunks.push(Chunk::Same(same));
    }
    ConflictFile { chunks }
}

/// The label after a seven-character marker of `mark`, or `None` when
/// `line` isn't one.
fn marker(line: &str, mark: char) -> Option<&str> {
    let rest = line.strip_prefix(&mark.to_string().repeat(7))?;
    if rest.starts_with(mark) {
        return None;
    }
    match rest.strip_prefix(' ') {
        Some(label) => Some(label),
        None if rest.is_empty() => Some(""),
        None => None,
    }
}

/// Writes `path`'s conflict markers back into the working file, throwing
/// away edits to it: with the base shown (`diff3`) or not.
///
/// # Errors
///
/// Git's words, such as a file that isn't conflicted.
pub fn restore_conflict(workdir: &Path, path: &str, with_base: bool) -> Result<(), GitError> {
    let style = if with_base {
        "--conflict=diff3"
    } else {
        "--conflict=merge"
    };
    run_git_on_paths(workdir, &["checkout", style], &[path.to_owned()]).map(drop)
}

/// Settles a conflict where one side deleted the file: keeping the file as
/// it is in the working tree, or deleting it.
///
/// # Errors
///
/// Git's words.
pub fn resolve_by_file(workdir: &Path, path: &str, keep: bool) -> Result<(), GitError> {
    if keep {
        run_git_on_paths(workdir, &["add"], &[path.to_owned()]).map(drop)
    } else {
        run_git(workdir, &["rm", "--quiet", "--", path], None).map(drop)
    }
}
