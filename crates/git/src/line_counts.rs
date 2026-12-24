//! Lines added and removed per changed file in the worktree, for the Source
//! Control panel's `+12 −8`.
//!
//! Staged lines are `HEAD` against the index, unstaged ones the index against
//! the work tree, both as `git diff --numstat` counts them. An untracked file
//! is all additions: its lines are counted on disk, up to a size and file
//! limit, since a fresh checkout of a build folder can hold thousands.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::Path;

use crate::GitError;
use crate::cli::run_git_bytes;
use crate::status::WorktreeStatus;

/// One file's counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineCount {
    /// Lines added.
    pub additions: u32,
    /// Lines removed.
    pub deletions: u32,
    /// Lines weren't counted: the file is binary, or too large to read.
    pub binary: bool,
}

/// Counts by repo-relative path (with `/`) for each layer of the status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineCounts {
    /// `HEAD` against the index.
    pub staged: HashMap<String, LineCount>,
    /// The index against the work tree.
    pub unstaged: HashMap<String, LineCount>,
    /// Untracked files, all additions.
    pub untracked: HashMap<String, LineCount>,
}

/// Stops `git diff` from locking and rewriting the index on the side. This
/// runs while files are being edited, often next to an agent's own git.
const KEEP_INDEX: [&str; 2] = ["-c", "diff.autoRefreshIndex=false"];

/// Untracked files counted at most; the rest show no counts.
const MAX_UNTRACKED_FILES: usize = 400;
/// An untracked file larger than this isn't read.
const MAX_UNTRACKED_BYTES: u64 = 2 * 1024 * 1024;

/// Reads the counts for the worktree at `workdir`, whose changes are in
/// `status`. Blocking: runs `git diff`, for the staged changes and the others
/// at once, and for neither when there are none.
///
/// # Errors
///
/// Fails with git's message when either `git diff` fails.
pub fn read_line_counts(workdir: &Path, status: &WorktreeStatus) -> Result<LineCounts, GitError> {
    let any_staged = status.staged().next().is_some();
    let any_unstaged = status.unstaged().chain(status.conflicts()).next().is_some();
    std::thread::scope(|scope| {
        let staged = any_staged.then(|| scope.spawn(|| read_numstat(workdir, &["--cached", "-M"])));
        let unstaged = if any_unstaged {
            read_numstat(workdir, &[])
        } else {
            Ok(HashMap::new())
        };
        let staged = match staged.map(|read| read.join()) {
            Some(Ok(staged)) => staged?,
            Some(Err(panic)) => std::panic::resume_unwind(panic),
            None => HashMap::new(),
        };
        let untracked = status
            .untracked()
            .take(MAX_UNTRACKED_FILES)
            .filter_map(|entry| Some((entry.path.clone(), count_file(workdir, &entry.path)?)))
            .collect();
        Ok(LineCounts {
            staged,
            unstaged: unstaged?,
            untracked,
        })
    })
}

/// Runs `git diff --numstat` with `more` arguments.
fn read_numstat(workdir: &Path, more: &[&str]) -> Result<HashMap<String, LineCount>, GitError> {
    let mut args = KEEP_INDEX.to_vec();
    args.extend(["diff", "--numstat", "-z", "--no-ext-diff", "--no-color"]);
    args.extend(more);
    Ok(parse_numstat(&run_git_bytes(workdir, &args, None)?))
}

/// `git diff --numstat -z`: `added\tdeleted\tpath\0`, or for a rename
/// `added\tdeleted\t\0old\0new\0`; `-` for both counts of a binary file.
fn parse_numstat(out: &[u8]) -> HashMap<String, LineCount> {
    let mut counts = HashMap::new();
    let mut fields = out.split(|byte| *byte == 0);
    while let Some(head) = fields.next() {
        if head.is_empty() {
            continue;
        }
        let head = String::from_utf8_lossy(head);
        let mut parts = head.splitn(3, '\t');
        let (Some(added), Some(deleted), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            // A rename: the old path, then the new one.
            let _old = fields.next();
            match fields.next() {
                Some(new) => String::from_utf8_lossy(new).into_owned(),
                None => break,
            }
        } else {
            path.to_owned()
        };
        let binary = added == "-" || deleted == "-";
        counts.insert(
            path,
            LineCount {
                additions: added.parse().unwrap_or(0),
                deletions: deleted.parse().unwrap_or(0),
                binary,
            },
        );
    }
    counts
}

/// An untracked file's lines, all additions; `None` when it can't be read
/// (gone already, or a folder).
fn count_file(workdir: &Path, path: &str) -> Option<LineCount> {
    let mut full = workdir.to_path_buf();
    full.extend(path.split('/'));
    let file = std::fs::File::open(&full).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    if meta.len() > MAX_UNTRACKED_BYTES {
        return Some(LineCount {
            binary: true,
            ..LineCount::default()
        });
    }
    let mut data = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(MAX_UNTRACKED_BYTES).read_to_end(&mut data).ok()?;
    if data.iter().take(8000).any(|byte| *byte == 0) {
        return Some(LineCount {
            binary: true,
            ..LineCount::default()
        });
    }
    let newlines = data.iter().filter(|byte| **byte == b'\n').count();
    let lines = newlines + usize::from(data.last().is_some_and(|byte| *byte != b'\n'));
    Some(LineCount {
        additions: u32::try_from(lines).unwrap_or(u32::MAX),
        deletions: 0,
        binary: false,
    })
}

#[cfg(test)]
mod tests {
    use super::{LineCount, parse_numstat};

    #[test]
    fn numstat_reads_plain_renamed_and_binary_files() {
        let out = b"3\t1\tsrc/a.rs\0-\t-\timg.png\x002\t0\t\0old.txt\0new.txt\0";
        let counts = parse_numstat(out);
        assert_eq!(
            counts["src/a.rs"],
            LineCount {
                additions: 3,
                deletions: 1,
                binary: false
            }
        );
        assert!(counts["img.png"].binary);
        assert_eq!(counts["new.txt"].additions, 2);
        assert!(!counts.contains_key("old.txt"));
    }
}
