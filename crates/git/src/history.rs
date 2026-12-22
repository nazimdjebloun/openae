//! History: a commit log a page at a time, one commit's details, and the
//! changed files between any two commits.
//!
//! The log lists newest first by commit time, like `git log`, so it streams:
//! the first page doesn't wait for the whole history to be walked. (The commit
//! graph in phase 6 needs topological order and will walk differently.)

use std::collections::{HashMap, HashSet};
use std::fmt;

use gix::bstr::ByteSlice;
use gix::revision::walk::Sorting;
use gix::traverse::commit::simple::CommitTimeOrder;

use crate::error::GitError;
use crate::refs::{Refs, Upstreams, read_refs_in};
use crate::repo::{CommitId, Head, RepoInfo, Signature, open_gix, read_error};

mod commit;
pub use commit::{
    ChangedFile, CommitDetail, DiffStats, TreeDiff, compare, read_commit, read_message,
};

mod filter;
use filter::Matcher;

/// Where a log walk starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogStart {
    /// The worktree's `HEAD`.
    #[default]
    Head,
    /// Every local branch, remote branch and tag, plus `HEAD`: `git log --all`
    /// without the stash and other hidden refs.
    AllRefs,
    /// One commit.
    Commit(CommitId),
}

/// Which commits a log keeps. Empty fields keep everything; set fields must
/// all match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogFilter {
    /// Matched against the message, the author's name and email, and the
    /// start of the commit id, ignoring case. The search box.
    pub query: Option<String>,
    /// Matched against the author's name and email, ignoring case.
    pub author: Option<String>,
    /// Repo-relative path with `/`, a file or a folder. Keeps commits where
    /// it differs from every parent, as `git log -- <path>` does.
    pub path: Option<String>,
}

/// One page of a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogQuery {
    /// Where the walk starts.
    pub start: LogStart,
    /// Which commits to keep.
    pub filter: LogFilter,
    /// How many matching commits to skip: the previous pages. Ignored when
    /// `resume` is given.
    pub skip: usize,
    /// The page size.
    pub limit: usize,
    /// Where the previous page stopped ([`LogPage::next`]). Resuming walks
    /// on from there instead of walking every earlier page again to skip it.
    pub resume: Option<LogCursor>,
}

impl Default for LogQuery {
    fn default() -> Self {
        Self {
            start: LogStart::Head,
            filter: LogFilter::default(),
            skip: 0,
            limit: 200,
            resume: None,
        }
    }
}

impl LogQuery {
    /// The query for the page after `page`, or `None` at the end.
    pub fn next(&self, page: &LogPage) -> Option<LogQuery> {
        page.has_more.then(|| LogQuery {
            skip: self.skip + page.commits.len(),
            resume: page.next.clone(),
            ..self.clone()
        })
    }
}

/// Where a log page stopped: the commits still waiting to be walked, and the
/// ones already walked. A walk newest first holds exactly these between two
/// steps, so a walk started from them carries on as if it never stopped.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LogCursor {
    /// Waiting to be walked: the tips not reached yet and the parents of
    /// walked commits that weren't walked themselves.
    pub(crate) frontier: Vec<gix::ObjectId>,
    /// Already walked (shown or filtered out), so a commit reachable again
    /// (clock skew can bring an ancestor up late) isn't listed twice.
    pub(crate) walked: HashSet<gix::ObjectId>,
    /// For a file's history: the path the file had where the page stopped,
    /// after the renames already followed.
    pub(crate) follow: Option<String>,
}

impl fmt::Debug for LogCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogCursor")
            .field("frontier", &self.frontier.len())
            .field("walked", &self.walked.len())
            .field("follow", &self.follow)
            .finish()
    }
}

/// A page of matching commits, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogPage {
    /// The commits on this page.
    pub commits: Vec<CommitSummary>,
    /// More matching commits follow.
    pub has_more: bool,
    /// Where to resume for the next page, when there is one.
    pub next: Option<LogCursor>,
}

/// A branch or tag shown next to a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoration {
    /// What kind of ref it is.
    pub kind: DecorationKind,
    /// Its short name, such as `main`, `origin/main` or `v1.0`; `HEAD` for a
    /// detached `HEAD`.
    pub name: String,
}

/// The kinds of [`Decoration`], in the order they are listed on a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DecorationKind {
    /// A detached `HEAD`.
    Head,
    /// A local branch; `is_head` when `HEAD` is on it.
    Branch {
        /// `HEAD` is on this branch.
        is_head: bool,
    },
    /// A remote-tracking branch.
    RemoteBranch,
    /// A tag.
    Tag,
}

/// A commit as the log lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSummary {
    /// The commit.
    pub id: CommitId,
    /// Its parents; two or more for a merge.
    pub parents: Vec<CommitId>,
    /// The first line of the message.
    pub subject: String,
    /// Who wrote the change.
    pub author: Signature,
    /// Who made the commit, and when (the log's order).
    pub committer: Signature,
    /// Branches and tags pointing at it, `HEAD` and the current branch first.
    pub decorations: Vec<Decoration>,
}

impl CommitSummary {
    /// More than one parent.
    pub fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }
}

/// Reads one page of the log.
pub fn read_log(info: &RepoInfo, query: &LogQuery) -> Result<LogPage, GitError> {
    let repo = open_gix(info)?;
    let error = read_error(&repo, "history");
    // Only where refs point is needed (labels, tips): no ahead/behind walks.
    let refs = read_refs_in(&repo, info, Upstreams::Skipped)?;
    let labels = decorations(info, &refs);
    let filter = Matcher::new(&query.filter);
    let (starts, mut walked, mut skip) = match &query.resume {
        Some(cursor) => (cursor.frontier.clone(), cursor.walked.clone(), 0),
        None => (tips(info, &refs, query.start), HashSet::new(), query.skip),
    };
    if starts.is_empty() {
        return Ok(LogPage::default());
    }

    let walk = repo
        .rev_walk(starts.iter().copied())
        .sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
        .all()
        .map_err(|err| error(err.to_string()))?;
    let mut page = LogPage::default();
    // What the walk will want next, kept as it goes: see `LogCursor`.
    let mut waiting: HashSet<gix::ObjectId> = starts.into_iter().collect();
    for step in walk {
        let step = step.map_err(|err| error(err.to_string()))?;
        if walked.contains(&step.id) {
            waiting.remove(&step.id);
            continue;
        }
        let commit = step.object().map_err(|err| error(err.to_string()))?;
        let matches = filter.matches(&repo, &commit).map_err(&error)?;
        if matches && skip == 0 && page.commits.len() == query.limit {
            // Left unwalked, still waiting: it leads the next page.
            page.has_more = true;
            break;
        }
        waiting.remove(&step.id);
        walked.insert(step.id);
        waiting.extend(
            step.parent_ids
                .iter()
                .copied()
                .filter(|parent| !walked.contains(parent)),
        );
        if !matches {
            continue;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        page.commits
            .push(summary(&commit, &labels).map_err(&error)?);
    }
    if page.has_more {
        let mut frontier: Vec<gix::ObjectId> = waiting.into_iter().collect();
        frontier.sort();
        page.next = Some(LogCursor {
            frontier,
            walked,
            follow: None,
        });
    }
    Ok(page)
}

pub(crate) fn tips(info: &RepoInfo, refs: &Refs, start: LogStart) -> Vec<gix::ObjectId> {
    let mut tips: Vec<gix::ObjectId> = match start {
        LogStart::Head => info.head.commit().into_iter().map(|c| c.0).collect(),
        LogStart::Commit(id) => vec![id.0],
        LogStart::AllRefs => info
            .head
            .commit()
            .into_iter()
            .chain(refs.branches.iter().map(|b| b.commit))
            .chain(refs.remote_branches.iter().map(|b| b.commit))
            .chain(refs.tags.iter().filter_map(|t| t.commit))
            .map(|c| c.0)
            .collect(),
    };
    tips.sort();
    tips.dedup();
    tips
}

/// The labels for every labelled commit, each list in display order.
pub(crate) fn decorations(info: &RepoInfo, refs: &Refs) -> HashMap<CommitId, Vec<Decoration>> {
    let mut map: HashMap<CommitId, Vec<Decoration>> = HashMap::new();
    let mut add = |commit: CommitId, kind, name: String| {
        map.entry(commit)
            .or_default()
            .push(Decoration { kind, name });
    };
    if let Head::Detached { commit } = info.head {
        add(commit, DecorationKind::Head, "HEAD".into());
    }
    for branch in &refs.branches {
        let kind = DecorationKind::Branch {
            is_head: branch.is_head,
        };
        add(branch.commit, kind, branch.name.clone());
    }
    for branch in &refs.remote_branches {
        add(
            branch.commit,
            DecorationKind::RemoteBranch,
            branch.full_name(),
        );
    }
    for tag in &refs.tags {
        if let Some(commit) = tag.commit {
            add(commit, DecorationKind::Tag, tag.name.clone());
        }
    }
    for list in map.values_mut() {
        // The current branch before other branches; then by kind and name.
        list.sort_by(|a, b| {
            let rank = |d: &Decoration| match d.kind {
                DecorationKind::Head => 0,
                DecorationKind::Branch { is_head: true } => 1,
                DecorationKind::Branch { is_head: false } => 2,
                DecorationKind::RemoteBranch => 3,
                DecorationKind::Tag => 4,
            };
            (rank(a), &a.name).cmp(&(rank(b), &b.name))
        });
    }
    map
}

pub(crate) fn summary(
    commit: &gix::Commit<'_>,
    labels: &HashMap<CommitId, Vec<Decoration>>,
) -> Result<CommitSummary, String> {
    let id = CommitId(commit.id);
    let subject = commit
        .message()
        .map_err(|err| err.to_string())?
        .summary()
        .to_str_lossy()
        .into_owned();
    Ok(CommitSummary {
        id,
        parents: commit.parent_ids().map(|p| CommitId(p.detach())).collect(),
        subject,
        author: Signature::from_ref(commit.author().map_err(|err| err.to_string())?),
        committer: Signature::from_ref(commit.committer().map_err(|err| err.to_string())?),
        decorations: labels.get(&id).cloned().unwrap_or_default(),
    })
}

/// The tree entry id at `path` in `commit`, if the path exists there.
pub(crate) fn entry_at(
    commit: &gix::Commit<'_>,
    path: &str,
) -> Result<Option<gix::ObjectId>, String> {
    let tree = commit.tree().map_err(|err| err.to_string())?;
    let entry = tree
        .lookup_entry_by_path(path)
        .map_err(|err| err.to_string())?;
    Ok(entry.map(|e| e.object_id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::commit::is_binary;

    #[test]
    fn binary_is_a_nul_in_the_first_8000_bytes() {
        assert!(!is_binary(b"plain text\n"));
        assert!(is_binary(b"a\0b"));
        let mut late = vec![b'a'; 9000];
        late[8500] = 0;
        assert!(!is_binary(&late));
    }

    #[test]
    fn next_query_continues_after_the_page() {
        let query = LogQuery {
            limit: 2,
            ..LogQuery::default()
        };
        let full = LogPage {
            commits: Vec::new(),
            has_more: true,
            next: None,
        };
        assert_eq!(query.next(&full).map(|q| q.skip), Some(0));
        let end = LogPage::default();
        assert_eq!(query.next(&end), None);
    }

    #[test]
    fn an_empty_filter_text_keeps_everything() {
        let matcher = Matcher::new(&LogFilter {
            query: Some("  ".into()),
            author: Some(String::new()),
            path: Some("/".into()),
        });
        assert!(matcher.query.is_none() && matcher.author.is_none() && matcher.path.is_none());
    }
}
