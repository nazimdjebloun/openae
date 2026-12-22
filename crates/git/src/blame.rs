//! Blame: which commit introduced each line of a file.
//!
//! Committed blame comes from gix (following renames). Working-copy blame
//! blames `HEAD`, then line-diffs `HEAD`'s text against the file on disk:
//! matching lines keep their commit, the rest are "not committed yet".
//!
//! The two steps are also offered apart: [`read_head_blame`] is the slow
//! one, and [`HeadBlame::onto`] maps its result onto any text of the file,
//! so a caller can keep the first and redo only the second as text changes.

use std::collections::HashMap;

use gix::bstr::{BStr, ByteSlice};

use crate::error::GitError;
use crate::repo::{CommitId, RepoInfo, Signature, open_gix, read_error};

/// Which version of a file to blame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlameTarget {
    /// The file as committed at `HEAD`.
    Head,
    /// The file as committed at this commit.
    Commit(CommitId),
    /// The file on disk, with edits not yet committed.
    WorkingCopy,
}

/// A run of consecutive lines that came from one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameHunk {
    /// The first line, 0-based, in the blamed version of the file.
    pub start: usize,
    /// How many lines.
    pub len: usize,
    /// The commit that introduced the lines; `None` when they aren't
    /// committed yet (working-copy blame only).
    pub commit: Option<CommitId>,
    /// The first line, 0-based, in the file as that commit left it.
    pub original_start: usize,
    /// The file's path in that commit, when it differs from the blamed path
    /// (the file was renamed since).
    pub original_path: Option<String>,
}

impl BlameHunk {
    /// The lines after the last line, 0-based.
    pub fn end(&self) -> usize {
        self.start + self.len
    }
}

/// What the UI shows for a commit next to a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameCommit {
    /// The first line of the message.
    pub subject: String,
    /// Who wrote the change.
    pub author: Signature,
    /// Who committed it.
    pub committer: Signature,
}

/// A file's lines, split into hunks by origin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Blame {
    /// Hunks in line order, covering every line once.
    pub hunks: Vec<BlameHunk>,
    /// A summary of every commit the hunks name.
    pub commits: HashMap<CommitId, BlameCommit>,
    /// Lines in the blamed version of the file.
    pub line_count: usize,
}

impl Blame {
    /// The hunk holding `line` (0-based), if the file has that line.
    pub fn at(&self, line: usize) -> Option<&BlameHunk> {
        let i = self.hunks.partition_point(|h| h.end() <= line);
        self.hunks.get(i).filter(|h| h.start <= line)
    }

    /// The commit summary for a hunk, if it is committed.
    pub fn commit_of(&self, hunk: &BlameHunk) -> Option<&BlameCommit> {
        hunk.commit.and_then(|c| self.commits.get(&c))
    }
}

/// `HEAD`'s blame of a file and the text it blamed, to map onto other texts
/// of the same file with [`HeadBlame::onto`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadBlame {
    /// The blame of the file as committed at `HEAD`.
    pub blame: Blame,
    text: Vec<u8>,
}

impl HeadBlame {
    /// Maps this blame onto `text`, another version of the file (the one on
    /// disk, or an editor's): lines that match a `HEAD` line keep its commit,
    /// the rest are not committed. Line endings don't count.
    pub fn onto(&self, text: &[u8]) -> Blame {
        working_copy(Some(self), text)
    }
}

/// `HEAD`'s blame of the file at `path` (repo-relative with `/`), or `None`
/// when `HEAD` has no commits or doesn't have the file.
pub fn read_head_blame(info: &RepoInfo, path: &str) -> Result<Option<HeadBlame>, GitError> {
    let repo = open_gix(info)?;
    let error = read_error(&repo, "blame");
    match info.head.commit() {
        Some(head) if in_commit(&repo, head, path).map_err(&error)? => {
            let (blame, text) = committed(&repo, path, head)?;
            Ok(Some(HeadBlame { blame, text }))
        }
        _ => Ok(None),
    }
}

/// Blames the file at `path` (repo-relative with `/`).
pub fn read_blame(info: &RepoInfo, path: &str, target: BlameTarget) -> Result<Blame, GitError> {
    let repo = open_gix(info)?;
    let error = read_error(&repo, "blame");
    let blame = match target {
        BlameTarget::Commit(commit) => committed(&repo, path, commit)?.0,
        BlameTarget::Head => match info.head.commit() {
            Some(head) => committed(&repo, path, head)?.0,
            None => return Err(error("HEAD has no commits yet".into())),
        },
        BlameTarget::WorkingCopy => {
            let Some(workdir) = info.workdir.as_deref() else {
                return Err(GitError::NoWorktree {
                    path: info.worktree.git_dir().to_path_buf(),
                });
            };
            let mut file = workdir.to_path_buf();
            file.extend(path.split('/'));
            let disk =
                std::fs::read(&file).map_err(|err| error(format!("{}: {err}", file.display())))?;
            working_copy(read_head_blame(info, path)?.as_ref(), &disk)
        }
    };
    Ok(blame)
}

fn in_commit(repo: &gix::Repository, commit: CommitId, path: &str) -> Result<bool, String> {
    let commit = repo.find_commit(commit.0).map_err(|err| err.to_string())?;
    crate::history::entry_at(&commit, path).map(|e| e.is_some())
}

/// gix's blame at `commit`, and the blamed text.
fn committed(
    repo: &gix::Repository,
    path: &str,
    commit: CommitId,
) -> Result<(Blame, Vec<u8>), GitError> {
    let error = read_error(repo, "blame");
    let options = gix::repository::blame_file::Options {
        rewrites: Some(Default::default()),
        ..Default::default()
    };
    let outcome = repo
        .blame_file(BStr::new(path), commit.0, options)
        .map_err(|err| error(err.to_string()))?;
    let hunks = outcome
        .entries
        .iter()
        .map(|entry| BlameHunk {
            start: entry.start_in_blamed_file as usize,
            len: entry.len.get() as usize,
            commit: Some(CommitId(entry.commit_id)),
            original_start: entry.start_in_source_file as usize,
            original_path: entry
                .source_file_name
                .as_ref()
                .map(|p| p.to_str_lossy().into_owned())
                .filter(|p| p != path),
        })
        .collect();
    let mut blame = Blame {
        hunks,
        commits: HashMap::new(),
        line_count: line_count(&outcome.blob),
    };
    fill_commits(repo, &mut blame).map_err(error)?;
    Ok((blame, outcome.blob))
}

fn fill_commits(repo: &gix::Repository, blame: &mut Blame) -> Result<(), String> {
    for id in blame.hunks.iter().filter_map(|h| h.commit) {
        if blame.commits.contains_key(&id) {
            continue;
        }
        let commit = repo.find_commit(id.0).map_err(|err| err.to_string())?;
        let message = commit.message().map_err(|err| err.to_string())?;
        blame.commits.insert(
            id,
            BlameCommit {
                subject: message.summary().to_str_lossy().into_owned(),
                author: Signature::from_ref(commit.author().map_err(|err| err.to_string())?),
                committer: Signature::from_ref(commit.committer().map_err(|err| err.to_string())?),
            },
        );
    }
    Ok(())
}

/// Lines in `text`, counting a last line without a newline.
fn line_count(text: &[u8]) -> usize {
    text.lines().count()
}

/// Where one line of the working copy came from.
#[derive(Clone, PartialEq, Eq)]
struct Origin<'a> {
    commit: Option<CommitId>,
    original_line: usize,
    original_path: Option<&'a str>,
}

/// Maps `HEAD`'s blame onto the file on disk. `head` is `HEAD`'s blame and
/// text, or `None` when the file isn't in `HEAD`.
fn working_copy(head: Option<&HeadBlame>, disk: &[u8]) -> Blame {
    let disk_lines: Vec<String> = text_lines(disk);
    let Some(HeadBlame {
        blame: head,
        text: head_text,
    }) = head
    else {
        return uncommitted(disk_lines.len());
    };
    let head_lines: Vec<String> = text_lines(head_text);

    // Each HEAD line's origin.
    let mut head_origin = Vec::with_capacity(head_lines.len());
    for hunk in &head.hunks {
        for offset in 0..hunk.len {
            head_origin.push(Origin {
                commit: hunk.commit,
                original_line: hunk.original_start + offset,
                original_path: hunk.original_path.as_deref(),
            });
        }
    }

    // Each disk line's origin: a HEAD line's when they match, else none.
    let none = Origin {
        commit: None,
        original_line: 0,
        original_path: None,
    };
    let mut disk_origin = vec![none; disk_lines.len()];
    let old: Vec<&str> = head_lines.iter().map(String::as_str).collect();
    let new: Vec<&str> = disk_lines.iter().map(String::as_str).collect();
    for op in similar::capture_diff_slices(similar::Algorithm::Myers, &old, &new) {
        if let similar::DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = op
        {
            for i in 0..len {
                if let Some(origin) = head_origin.get(old_index + i) {
                    disk_origin[new_index + i] = origin.clone();
                }
            }
        }
    }

    let mut hunks: Vec<BlameHunk> = Vec::new();
    for (line, origin) in disk_origin.iter().enumerate() {
        let continues = hunks.last().is_some_and(|h| {
            h.commit == origin.commit
                && h.original_path.as_deref() == origin.original_path
                && (origin.commit.is_none() || h.original_start + h.len == origin.original_line)
        });
        match hunks.last_mut() {
            Some(last) if continues => last.len += 1,
            _ => hunks.push(BlameHunk {
                start: line,
                len: 1,
                commit: origin.commit,
                original_start: if origin.commit.is_some() {
                    origin.original_line
                } else {
                    line
                },
                original_path: origin.original_path.map(str::to_owned),
            }),
        }
    }
    let mut commits = head.commits.clone();
    commits.retain(|id, _| hunks.iter().any(|h| h.commit == Some(*id)));
    Blame {
        hunks,
        commits,
        line_count: disk_lines.len(),
    }
}

fn uncommitted(lines: usize) -> Blame {
    let hunks = (lines > 0)
        .then_some(BlameHunk {
            start: 0,
            len: lines,
            commit: None,
            original_start: 0,
            original_path: None,
        })
        .into_iter()
        .collect();
    Blame {
        hunks,
        commits: HashMap::new(),
        line_count: lines,
    }
}

/// The lines of `text` without their endings, so `\r\n` and `\n` compare equal.
fn text_lines(text: &[u8]) -> Vec<String> {
    text.lines()
        .map(|line| line.to_str_lossy().into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hunk(start: usize, len: usize) -> BlameHunk {
        BlameHunk {
            start,
            len,
            commit: None,
            original_start: start,
            original_path: None,
        }
    }

    #[test]
    fn at_finds_the_hunk_for_a_line() {
        let blame = Blame {
            hunks: vec![hunk(0, 2), hunk(2, 1), hunk(3, 4)],
            commits: HashMap::new(),
            line_count: 7,
        };
        assert_eq!(blame.at(0).map(|h| h.start), Some(0));
        assert_eq!(blame.at(1).map(|h| h.start), Some(0));
        assert_eq!(blame.at(2).map(|h| h.start), Some(2));
        assert_eq!(blame.at(6).map(|h| h.start), Some(3));
        assert_eq!(blame.at(7), None);
    }

    #[test]
    fn line_endings_do_not_matter() {
        assert_eq!(text_lines(b"a\r\nb\r\n"), text_lines(b"a\nb"));
        assert_eq!(line_count(b"a\nb"), 2);
        assert_eq!(line_count(b"a\nb\n"), 2);
        assert_eq!(line_count(b""), 0);
    }

    #[test]
    fn a_file_not_in_head_is_all_uncommitted() {
        let blame = working_copy(None, b"one\ntwo\n");
        assert_eq!(blame.hunks, [hunk(0, 2)]);
        assert_eq!(blame.line_count, 2);
        assert!(working_copy(None, b"").hunks.is_empty());
    }
}
