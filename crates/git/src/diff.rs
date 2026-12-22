//! A file against `HEAD`, as a unified patch for the diff tab: the old text
//! comes from the `HEAD` tree with gix, the patch from `similar`.

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use similar::TextDiff;

use files_core::file_content::{self, LoadError};

use crate::paths::repo_base;

/// The text of `path` in the `HEAD` commit of the repo that holds it,
/// decoded like a file on disk.
///
/// `Ok(None)` when there is nothing to compare against: no repo, no commit
/// yet, or a file `HEAD` doesn't have (new or untracked). A binary or
/// oversized blob is an error, as it is for a file tab.
pub fn head_text(path: &Path, max_bytes: u64) -> Result<Option<String>, LoadError> {
    let Some(dir) = path.parent() else {
        return Ok(None);
    };
    let repo = match gix::discover(dir) {
        Ok(repo) => repo,
        Err(err) if err.is_not_found() => return Ok(None),
        Err(err) => return Err(git_error(err)),
    };
    let Some(workdir) = repo.workdir() else {
        return Ok(None);
    };
    let base = repo_base(workdir, dir);
    let Some(rela_path) = path.strip_prefix(&base).ok().map(PathBuf::from) else {
        return Ok(None);
    };
    if repo.head().map_err(git_error)?.is_unborn() {
        return Ok(None);
    }
    let tree = repo.head_tree().map_err(git_error)?;
    let Some(entry) = tree.lookup_entry_by_path(&rela_path).map_err(git_error)? else {
        return Ok(None);
    };
    if !entry.mode().is_blob() {
        return Ok(None);
    }
    let id = entry.object_id();
    let bytes = repo.find_header(id).map_err(git_error)?.size();
    if bytes > max_bytes {
        return Err(LoadError::TooLarge { bytes });
    }
    let blob = repo.find_blob(id).map_err(git_error)?;
    file_content::decode_text(blob.data.clone()).map(|decoded| Some(decoded.text))
}

fn git_error(err: impl std::fmt::Display) -> LoadError {
    LoadError::Io(io::Error::other(err.to_string()))
}

/// A git-style unified patch from `old` to `new` for `path` (repo-relative,
/// with `/`), or an empty string when they are the same. `old` is `None` for
/// a file `HEAD` doesn't have, which makes the patch a new file.
///
/// Every unchanged line is kept as context, so the viewer can fold them and
/// still expand any of them.
pub fn unified_patch(old: Option<&str>, new: &str, path: &str) -> String {
    renamed_patch(old, new, path, path)
}

/// Like [`unified_patch`], for a file named `old_path` on the old side.
fn renamed_patch(old: Option<&str>, new: &str, old_path: &str, path: &str) -> String {
    let before = old.unwrap_or("");
    if old.is_some() && before == new {
        return String::new();
    }
    if old.is_none() && new.is_empty() {
        // An empty new file has no lines to show.
        return String::new();
    }
    let diff = TextDiff::from_lines(before, new);
    let lines = before.lines().count().max(new.lines().count());
    let from = match old {
        Some(_) => format!("a/{old_path}"),
        None => "/dev/null".to_string(),
    };
    let to = format!("b/{path}");
    diff.unified_diff()
        .context_radius(lines.max(1))
        .header(&from, &to)
        .to_string()
}

/// Like [`unified_patch`], with either side possibly missing: `new` is
/// `None` for a file that is gone on the new side (deleted on disk, or a
/// staged deletion), which makes the patch remove every line. The old side
/// is named `old_path`, which differs from `path` for a rename.
pub fn patch_between(old: Option<&str>, new: Option<&str>, old_path: &str, path: &str) -> String {
    let (Some(old), None) = (old, new) else {
        return renamed_patch(old, new.unwrap_or(""), old_path, path);
    };
    if old.is_empty() {
        return String::new();
    }
    let diff = TextDiff::from_lines(old, "");
    diff.unified_diff()
        .context_radius(1)
        .header(&format!("a/{old_path}"), "/dev/null")
        .to_string()
}

/// `path` relative to `root`, with `/` separators, for patch headers.
pub fn patch_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// `patch` (one hunk, every unchanged line as context) with the unchanged
/// lines after its last change cut down to `context`, and how many were
/// cut. A card's footer names those instead of a fold inside the diff.
pub fn trim_patch_tail(patch: &str, context: usize) -> (String, usize) {
    let lines: Vec<&str> = patch.split_inclusive('\n').collect();
    let Some(head) = lines.iter().rposition(|line| line.starts_with("@@")) else {
        return (patch.to_owned(), 0);
    };
    // The body's unchanged lines after the last change, top to bottom
    // (`\ No newline` notes aside).
    let mut tail = Vec::new();
    for (ix, line) in lines.iter().enumerate().skip(head + 1).rev() {
        if line.starts_with(' ') {
            tail.push(ix);
        } else if !line.starts_with('\\') {
            break;
        }
    }
    tail.reverse();
    let Some(&cut_from) = tail.get(context) else {
        return (patch.to_owned(), 0);
    };
    let cut = tail.len() - context;
    let Some(header) = shrink_header(lines[head], cut) else {
        return (patch.to_owned(), 0);
    };
    let mut out: String = lines[..head].concat();
    out.push_str(&header);
    out.push_str(&lines[head + 1..cut_from].concat());
    (out, cut)
}

/// `@@ -a,b +c,d @@` with `cut` taken off both counts.
fn shrink_header(header: &str, cut: usize) -> Option<String> {
    let rest = header.strip_prefix("@@ -")?;
    let (ranges, after) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let shrink = |range: &str| -> Option<String> {
        let (start, count) = range.split_once(',').unwrap_or((range, "1"));
        let count: usize = count.parse().ok()?;
        Some(format!("{start},{}", count.checked_sub(cut)?))
    };
    Some(format!("@@ -{} +{} @@{after}", shrink(old)?, shrink(new)?))
}

/// The rows a patch with every unchanged line as context shows under its
/// hunk heading once the viewer keeps `context` lines around each change:
/// the text of each changed or kept line, and `None` for each folded run.
pub fn shown_patch_rows(patch: &str, context: usize) -> Vec<Option<&str>> {
    let lines: Vec<&str> = patch
        .lines()
        .skip_while(|line| !line.starts_with("@@"))
        .filter(|line| !line.starts_with("@@") && !line.starts_with('\\'))
        .collect();
    let mut near = vec![false; lines.len()];
    for (ix, _) in lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with(['+', '-']))
    {
        let from = ix.saturating_sub(context);
        let to = (ix + context + 1).min(lines.len());
        near[from..to].iter_mut().for_each(|near| *near = true);
    }
    let mut rows = Vec::new();
    for (line, near) in lines.into_iter().zip(near) {
        if near {
            // Without its sign; an empty context line may have lost it.
            rows.push(Some(line.get(1..).unwrap_or_default()));
        } else if rows.last() != Some(&None) {
            rows.push(None);
        }
    }
    rows
}

/// One line of a patch's hunks, by its number on each side: both for an
/// unchanged line, only the old one for a removed line, only the new one for
/// an added line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchLine {
    /// The line's number in the old text.
    pub old: Option<usize>,
    /// The line's number in the new text.
    pub new: Option<usize>,
}

impl PatchLine {
    /// The line was added or removed.
    pub fn is_change(self) -> bool {
        self.old.is_none() || self.new.is_none()
    }
}

/// The lines of `patch`'s hunks in order. File headers and `\ No newline`
/// notes are left out; a hunk's header counts say where its lines end, so a
/// removed line that reads `-- x` is never taken for a header.
pub fn patch_lines(patch: &str) -> Vec<PatchLine> {
    let mut lines = Vec::new();
    let (mut old, mut new) = (0, 0);
    // Lines still to come in the current hunk, on each side.
    let (mut old_left, mut new_left) = (0usize, 0usize);
    for line in patch.lines() {
        if old_left == 0 && new_left == 0 {
            if let Some((start_old, count_old, start_new, count_new)) = hunk_header(line) {
                (old, new) = (start_old, start_new);
                (old_left, new_left) = (count_old, count_new);
            }
            continue;
        }
        match line.as_bytes().first() {
            Some(b'-') => {
                lines.push(PatchLine {
                    old: Some(old),
                    new: None,
                });
                old += 1;
                old_left = old_left.saturating_sub(1);
            }
            Some(b'+') => {
                lines.push(PatchLine {
                    old: None,
                    new: Some(new),
                });
                new += 1;
                new_left = new_left.saturating_sub(1);
            }
            Some(b'\\') => {}
            // A context line; an empty one has lost its leading space.
            _ => {
                lines.push(PatchLine {
                    old: Some(old),
                    new: Some(new),
                });
                old += 1;
                new += 1;
                old_left = old_left.saturating_sub(1);
                new_left = new_left.saturating_sub(1);
            }
        }
    }
    lines
}

/// `@@ -a,b +c,d @@` as `(a, b, c, d)`; a missing count is 1.
fn hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |text: &str| -> Option<(usize, usize)> {
        match text.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((text.parse().ok()?, 1)),
        }
    };
    let ((a, b), (c, d)) = (range(old)?, range(new)?);
    Some((a, b, c, d))
}

/// The runs of changed lines in `lines`, as index ranges: each block of
/// removed and added lines between unchanged ones.
pub fn change_blocks(lines: &[PatchLine]) -> Vec<Range<usize>> {
    let mut blocks = Vec::new();
    let mut start = None;
    for (ix, line) in lines.iter().enumerate() {
        match (line.is_change(), start) {
            (true, None) => start = Some(ix),
            (false, Some(begin)) => {
                blocks.push(begin..ix);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(begin) = start {
        blocks.push(begin..lines.len());
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(old: Option<usize>, new: Option<usize>) -> PatchLine {
        PatchLine { old, new }
    }

    #[test]
    fn patch_lines_number_both_sides() {
        let patch = unified_patch(Some("a\nb\nc\n-- x\n"), "a\nB\nc\n", "f.txt");
        let lines = patch_lines(&patch);
        assert_eq!(
            lines,
            vec![
                line(Some(1), Some(1)),
                line(Some(2), None),
                line(None, Some(2)),
                line(Some(3), Some(3)),
                // Removed `-- x` reads `--- x`: still a line, not a header.
                line(Some(4), None),
            ]
        );
        assert_eq!(change_blocks(&lines), vec![1..3, 4..5]);
    }

    #[test]
    fn patch_lines_skip_no_newline_notes_and_read_bare_counts() {
        let patch = "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n";
        assert_eq!(
            patch_lines(patch),
            vec![line(Some(1), None), line(None, Some(1))]
        );
        assert_eq!(change_blocks(&[]), Vec::<Range<usize>>::new());
    }

    #[test]
    fn a_missing_new_side_removes_every_line() {
        assert_eq!(
            patch_between(Some("a\nb\n"), None, "x.txt", "x.txt"),
            "--- a/x.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n"
        );
        assert_eq!(patch_between(None, None, "x.txt", "x.txt"), "");
        assert_eq!(patch_between(Some(""), None, "x.txt", "x.txt"), "");
        assert_eq!(
            patch_between(None, Some("n\n"), "x.txt", "x.txt"),
            unified_patch(None, "n\n", "x.txt")
        );
    }

    #[test]
    fn a_rename_names_the_old_path_on_the_old_side() {
        assert_eq!(
            patch_between(Some("a\n"), Some("a\nb\n"), "old.txt", "new.txt"),
            "--- a/old.txt\n+++ b/new.txt\n@@ -1 +1,2 @@\n a\n+b\n"
        );
    }

    #[test]
    fn a_changed_line_in_the_middle() {
        insta::assert_snapshot!(unified_patch(
            Some("one\ntwo\nthree\nfour\n"),
            "one\n2\nthree\nfour\n",
            "src/a.rs"
        ));
    }

    #[test]
    fn a_new_file_comes_from_dev_null() {
        insta::assert_snapshot!(unified_patch(
            None,
            "fn main() {}\nfn more() {}\n",
            "new.rs"
        ));
    }

    #[test]
    fn an_emptied_file_removes_every_line() {
        insta::assert_snapshot!(unified_patch(Some("a\nb\n"), "", "gone.txt"));
    }

    #[test]
    fn a_missing_final_newline_is_marked() {
        insta::assert_snapshot!(unified_patch(Some("a\nb\n"), "a\nb", "tail.txt"));
    }

    #[test]
    fn separate_changes_share_one_hunk_with_all_context() {
        let old: String = (1..=12).map(|n| format!("line {n}\n")).collect();
        let new = old
            .replace("line 2\n", "line two\n")
            .replace("line 11\n", "");
        insta::assert_snapshot!(unified_patch(Some(&old), &new, "long.txt"));
    }

    #[test]
    fn unchanged_and_empty_new_files_have_no_patch() {
        assert_eq!(unified_patch(Some("same\n"), "same\n", "a"), "");
        assert_eq!(unified_patch(None, "", "empty"), "");
    }

    #[test]
    fn patch_paths_use_forward_slashes() {
        let root = Path::new("/p");
        assert_eq!(patch_path(root, &root.join("src").join("a.rs")), "src/a.rs");
    }
}
