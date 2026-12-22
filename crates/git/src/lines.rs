//! Staging, unstaging and discarding part of a file: some of its changed
//! lines, or whole hunks (a hunk is just all of its lines).
//!
//! The caller names lines by their number in the version they belong to: a
//! removed line by its number in the old version, an added line by its
//! number in the new one. Those numbers don't depend on how a diff was
//! drawn, so the app's diff view and git's own diff agree on them.
//!
//! Each call asks git for the file's diff (`git diff`, or `--cached` when
//! unstaging), keeps only the chosen changes, and hands the result to
//! `git apply --recount`. The bytes come from git and go back to it
//! untouched, so line endings and encodings survive.
//!
//! - Staging applies the chosen changes to the index. An unchosen removal
//!   stays as context; an unchosen addition is left out.
//! - Unstaging and discarding take the chosen changes back out of the index
//!   or the working file (`--reverse`). The patch has to match what is
//!   there now, so it's built the other way round: an unchosen addition
//!   stays as context, an unchosen removal is left out.
//!
//! A file that is new or deleted on one side has no lines to pick from:
//! stage or unstage it whole.

use std::collections::HashSet;
use std::path::Path;

use crate::GitError;
use crate::cli::{run_git, run_git_bytes};

/// A changed line, by its 1-based number in the version it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LineRef {
    /// A line the old version has and the new one doesn't.
    Removed(usize),
    /// A line the new version has and the old one doesn't.
    Added(usize),
}

/// What to do with the chosen lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinesAction {
    /// From the working file into the index (lines of the unstaged diff).
    Stage,
    /// Out of the index, back to `HEAD` (lines of the staged diff).
    Unstage,
    /// Out of the working file, back to the index (lines of the unstaged
    /// diff). They are gone for good.
    Discard,
}

/// Does `action` to `lines` of `path` (repo-relative, `/`-separated).
pub fn apply_lines(
    workdir: &Path,
    path: &str,
    lines: &[LineRef],
    action: LinesAction,
) -> Result<(), GitError> {
    let mut diff = vec![
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-renames",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];
    if action == LinesAction::Unstage {
        diff.push("--cached");
    }
    diff.extend(["--", path]);
    let full = run_git_bytes(workdir, &diff, None)?;
    let chosen: HashSet<LineRef> = lines.iter().copied().collect();
    let forward = action == LinesAction::Stage;
    let patch = select(&full, &chosen, forward).map_err(|message| GitError::Command {
        command: "git apply".into(),
        message: message.into(),
    })?;
    let apply: &[&str] = match action {
        LinesAction::Stage => &["apply", "--cached", "--recount", "--whitespace=nowarn", "-"],
        LinesAction::Unstage => &[
            "apply",
            "--cached",
            "--reverse",
            "--recount",
            "--whitespace=nowarn",
            "-",
        ],
        LinesAction::Discard => &[
            "apply",
            "--reverse",
            "--recount",
            "--whitespace=nowarn",
            "-",
        ],
    };
    run_git(workdir, apply, Some(&patch)).map(drop)
}

/// The part of `diff` (one file's) that makes only the `chosen` changes;
/// `forward` builds it to apply as is, otherwise to apply in reverse.
fn select(diff: &[u8], chosen: &HashSet<LineRef>, forward: bool) -> Result<Vec<u8>, &'static str> {
    let lines: Vec<&[u8]> = diff.split_inclusive(|&byte| byte == b'\n').collect();
    let first_hunk = lines
        .iter()
        .position(|line| line.starts_with(b"@@"))
        .ok_or("There are no changes in this file to pick from")?;
    let header = &lines[..first_hunk];
    let whole_file_only = header.iter().any(|line| {
        line.starts_with(b"new file mode")
            || line.starts_with(b"deleted file mode")
            || line.starts_with(b"Binary files")
            || line.starts_with(b"GIT binary patch")
    });
    if whole_file_only {
        return Err("This file is new or deleted here: stage or unstage it whole");
    }
    let mut patch: Vec<u8> = header.concat();
    let mut any = false;
    let mut rest = &lines[first_hunk..];
    while let Some((hunk_header, body)) = rest.split_first() {
        let end = body
            .iter()
            .position(|line| line.starts_with(b"@@"))
            .unwrap_or(body.len());
        let (hunk, next) = body.split_at(end);
        rest = next;
        let (mut old, mut new) = hunk_starts(hunk_header).ok_or("Git's diff couldn't be read")?;
        let mut out: Vec<Vec<u8>> = Vec::new();
        let mut changed = false;
        // Whether the line a `\ No newline` note belongs to was kept.
        let mut kept = false;
        for line in hunk {
            match line.first() {
                Some(b'-') => {
                    let picked = chosen.contains(&LineRef::Removed(old));
                    old += 1;
                    kept = picked || forward;
                    if picked {
                        changed = true;
                        out.push(line.to_vec());
                    } else if forward {
                        out.push(as_context(line));
                    }
                }
                Some(b'+') => {
                    let picked = chosen.contains(&LineRef::Added(new));
                    new += 1;
                    kept = picked || !forward;
                    if picked {
                        changed = true;
                        out.push(line.to_vec());
                    } else if !forward {
                        out.push(as_context(line));
                    }
                }
                Some(b'\\') => {
                    if kept {
                        out.push(line.to_vec());
                    }
                }
                _ => {
                    old += 1;
                    new += 1;
                    kept = true;
                    out.push(line.to_vec());
                }
            }
        }
        if changed {
            any = true;
            patch.extend_from_slice(hunk_header);
            for line in out {
                patch.extend_from_slice(&line);
            }
        }
    }
    if any {
        Ok(patch)
    } else {
        Err("None of the chosen lines has a change to apply")
    }
}

/// A `-` or `+` line turned into a context line.
fn as_context(line: &[u8]) -> Vec<u8> {
    let mut context = line.to_vec();
    context[0] = b' ';
    context
}

/// The first old and new line numbers of `@@ -a,b +c,d @@`.
fn hunk_starts(header: &[u8]) -> Option<(usize, usize)> {
    let header = std::str::from_utf8(header).ok()?;
    let mut parts = header.split_whitespace().skip(1);
    let start = |part: &str, sign: char| -> Option<usize> {
        part.strip_prefix(sign)?.split(',').next()?.parse().ok()
    };
    let old = start(parts.next()?, '-')?;
    let new = start(parts.next()?, '+')?;
    Some((old, new))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{LineRef, select};

    const DIFF: &str = "diff --git a/f b/f\nindex 1..2 100644\n--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n@@ -10,2 +10,3 @@\n x\n+new\n y\n";

    fn pick(lines: &[LineRef], forward: bool) -> String {
        let chosen: HashSet<LineRef> = lines.iter().copied().collect();
        String::from_utf8(select(DIFF.as_bytes(), &chosen, forward).expect("a patch")).unwrap()
    }

    #[test]
    fn only_hunks_with_chosen_lines_are_kept() {
        let patch = pick(&[LineRef::Added(11)], true);
        assert!(
            patch.ends_with("@@ -10,2 +10,3 @@\n x\n+new\n y\n"),
            "{patch}"
        );
        assert!(!patch.contains("-b"));
    }

    #[test]
    fn unchosen_lines_turn_into_context_or_go() {
        // Forward: the removal not chosen stays as context, the addition goes.
        let patch = pick(&[LineRef::Removed(2)], true);
        assert!(patch.contains("@@ -1,3 +1,3 @@\n a\n-b\n c\n"), "{patch}");
        // Reverse: the other way round.
        let patch = pick(&[LineRef::Removed(2)], false);
        assert!(
            patch.contains("@@ -1,3 +1,3 @@\n a\n-b\n B\n c\n"),
            "{patch}"
        );
    }

    #[test]
    fn nothing_chosen_is_an_error() {
        let chosen = HashSet::from([LineRef::Added(99)]);
        assert!(select(DIFF.as_bytes(), &chosen, true).is_err());
    }
}
