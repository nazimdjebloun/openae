//! Branches, tags, stashes, worktrees and submodules: everything the Source
//! Control panel and the branch picker list besides status.
//!
//! Each reader is a plain blocking call that opens the repo afresh, so the app
//! can run them on its background executor and refresh only what an event
//! touched (a `refs/` change re-reads branches, not submodules).

use gix::bstr::ByteSlice;
use gix::remote::Direction;

use crate::error::GitError;
use crate::repo::{CommitId, RepoInfo, Signature, open_gix, read_error};

mod stash;
pub(crate) use stash::read_stashes_in;
pub use stash::{Stash, read_stashes};
mod worktrees;
pub(crate) use worktrees::read_worktrees_in;
pub use worktrees::{WorktreeEntry, read_worktrees};
mod submodules;
pub(crate) use submodules::read_submodules_in;
pub use submodules::{Submodule, read_submodules};

/// A local branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// The short name, such as `feature/login`.
    pub name: String,
    /// The commit it points at.
    pub commit: CommitId,
    /// `HEAD` is on this branch in the worktree the refs were read from.
    pub is_head: bool,
    /// The branch it tracks, if one is configured.
    pub upstream: Option<Upstream>,
}

/// The remote branch a local branch tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    /// The tracking branch's short name, such as `origin/main`.
    pub name: String,
    /// Where it stands against the local branch; `None` when the config names
    /// a branch that no longer exists ("gone": deleted on the remote and
    /// pruned on fetch).
    pub state: Option<AheadBehind>,
}

/// How a local branch and its upstream have diverged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AheadBehind {
    /// The upstream's commit.
    pub commit: CommitId,
    /// Commits on the local branch that the upstream lacks: what a push sends.
    pub ahead: usize,
    /// Commits on the upstream that the local branch lacks: what a pull brings.
    pub behind: usize,
}

/// A remote-tracking branch, such as `origin/main`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteBranch {
    /// The remote's name, such as `origin`.
    pub remote: String,
    /// The branch's name on the remote, such as `main`.
    pub name: String,
    /// The commit it pointed at when last fetched.
    pub commit: CommitId,
}

impl RemoteBranch {
    /// `remote/name`, the way git shows it.
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.remote, self.name)
    }
}

/// A tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    /// The tag's name, such as `v1.2.0`.
    pub name: String,
    /// The commit it ends at after following annotated tags; `None` for a tag
    /// on a tree or a blob.
    pub commit: Option<CommitId>,
    /// The message and tagger of an annotated tag; `None` for a lightweight one.
    pub annotation: Option<Annotation>,
}

/// What an annotated tag records besides its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    /// The tag message.
    pub message: String,
    /// Who made the tag, if recorded.
    pub tagger: Option<Signature>,
}

/// Branches and tags, each list sorted by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refs {
    /// Local branches.
    pub branches: Vec<Branch>,
    /// Remote-tracking branches, without the symbolic `<remote>/HEAD`.
    pub remote_branches: Vec<RemoteBranch>,
    /// Tags.
    pub tags: Vec<Tag>,
}

impl Refs {
    /// The branch `HEAD` is on, if any.
    pub fn head_branch(&self) -> Option<&Branch> {
        self.branches.iter().find(|b| b.is_head)
    }
}

/// Reads the branches and tags of the repo `info` belongs to, with `HEAD`
/// taken from `info`'s worktree.
pub fn read_refs(info: &RepoInfo) -> Result<Refs, GitError> {
    read_refs_in(&open_gix(info)?, info, Upstreams::Counted)
}

/// Whether [`read_refs_in`] works out each branch's upstream. Counting
/// ahead/behind walks history, so readers that only need where refs point
/// (the log's labels) skip it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Upstreams {
    /// Each branch's upstream with its ahead/behind counts.
    Counted,
    /// No upstreams: [`Branch::upstream`] is always `None`.
    Skipped,
}

/// [`read_refs`] on a repo the caller already opened.
pub(crate) fn read_refs_in(
    repo: &gix::Repository,
    info: &RepoInfo,
    upstreams: Upstreams,
) -> Result<Refs, GitError> {
    let error = read_error(repo, "refs");
    let platform = repo.references().map_err(|err| error(err.to_string()))?;
    let head_branch = info.head.branch();

    let mut branches = Vec::new();
    for reference in platform
        .local_branches()
        .map_err(|err| error(err.to_string()))?
    {
        let mut reference = reference.map_err(|err| error(err.to_string()))?;
        let Ok(id) = reference.peel_to_id() else {
            continue;
        };
        let commit = CommitId(id.detach());
        let name = reference.name().shorten().to_str_lossy().into_owned();
        let upstream = match upstreams {
            Upstreams::Counted => upstream(repo, reference.name(), commit).map_err(&error)?,
            Upstreams::Skipped => None,
        };
        branches.push(Branch {
            is_head: head_branch == Some(name.as_str()),
            name,
            commit,
            upstream,
        });
    }

    let remote_names: Vec<&str> = info.remotes.iter().map(|r| r.name.as_str()).collect();
    let mut remote_branches = Vec::new();
    for reference in platform
        .remote_branches()
        .map_err(|err| error(err.to_string()))?
    {
        let mut reference = reference.map_err(|err| error(err.to_string()))?;
        if matches!(reference.target(), gix::refs::TargetRef::Symbolic(_)) {
            continue;
        }
        let Ok(id) = reference.peel_to_id() else {
            continue;
        };
        let short = reference.name().shorten().to_str_lossy().into_owned();
        let (remote, name) = split_remote(&short, &remote_names);
        remote_branches.push(RemoteBranch {
            remote,
            name,
            commit: CommitId(id.detach()),
        });
    }

    let mut tags = Vec::new();
    for reference in platform.tags().map_err(|err| error(err.to_string()))? {
        let reference = reference.map_err(|err| error(err.to_string()))?;
        tags.push(tag(repo, reference).map_err(&error)?);
    }

    branches.sort_by(|a, b| a.name.cmp(&b.name));
    remote_branches.sort_by(|a, b| (&a.remote, &a.name).cmp(&(&b.remote, &b.name)));
    tags.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Refs {
        branches,
        remote_branches,
        tags,
    })
}

/// The upstream of the local branch `name`, with ahead/behind counts.
fn upstream(
    repo: &gix::Repository,
    name: &gix::refs::FullNameRef,
    local: CommitId,
) -> Result<Option<Upstream>, String> {
    let Some(tracking) = repo.branch_remote_tracking_ref_name(name, Direction::Fetch) else {
        return Ok(None);
    };
    let tracking = tracking.map_err(|err| err.to_string())?;
    let short = tracking.as_ref().shorten().to_str_lossy().into_owned();
    let found = repo
        .try_find_reference(tracking.as_ref())
        .map_err(|err| err.to_string())?;
    let Some(mut found) = found else {
        return Ok(Some(Upstream {
            name: short,
            state: None,
        }));
    };
    let remote = CommitId(found.peel_to_id().map_err(|err| err.to_string())?.detach());
    Ok(Some(Upstream {
        name: short,
        state: Some(AheadBehind {
            commit: remote,
            ahead: count_only_in(repo, local, remote)?,
            behind: count_only_in(repo, remote, local)?,
        }),
    }))
}

/// Commits reachable from `tip` but not from `hidden`.
fn count_only_in(repo: &gix::Repository, tip: CommitId, hidden: CommitId) -> Result<usize, String> {
    if tip == hidden {
        return Ok(0);
    }
    let walk = repo
        .rev_walk([tip.0])
        .with_hidden([hidden.0])
        .all()
        .map_err(|err| err.to_string())?;
    let mut count = 0;
    for info in walk {
        info.map_err(|err| err.to_string())?;
        count += 1;
    }
    Ok(count)
}

/// Splits `origin/feature/x` into the remote and the branch, preferring the
/// longest configured remote name that matches (remote names may hold `/`).
fn split_remote(short: &str, remotes: &[&str]) -> (String, String) {
    let known = remotes
        .iter()
        .filter(|remote| {
            short.len() > remote.len()
                && short.starts_with(**remote)
                && short.as_bytes()[remote.len()] == b'/'
        })
        .max_by_key(|remote| remote.len());
    match known {
        Some(remote) => (remote.to_string(), short[remote.len() + 1..].to_owned()),
        None => match short.split_once('/') {
            Some((remote, name)) => (remote.to_owned(), name.to_owned()),
            None => (String::new(), short.to_owned()),
        },
    }
}

fn tag(repo: &gix::Repository, mut reference: gix::Reference<'_>) -> Result<Tag, String> {
    let name = reference.name().shorten().to_str_lossy().into_owned();
    let direct = reference.target().try_id().map(|id| id.to_owned());
    let annotation = match direct {
        Some(id) => {
            let object = repo.find_object(id).map_err(|err| err.to_string())?;
            if object.kind == gix::object::Kind::Tag {
                let tag = object.into_tag();
                let decoded = tag.decode().map_err(|err| err.to_string())?;
                Some(Annotation {
                    message: decoded.message.to_str_lossy().trim_end().to_owned(),
                    tagger: decoded.tagger().ok().flatten().map(Signature::from_ref),
                })
            } else {
                None
            }
        }
        None => None,
    };
    let peeled = reference.peel_to_id().map_err(|err| err.to_string())?;
    let kind = repo
        .find_header(peeled)
        .map_err(|err| err.to_string())?
        .kind();
    let commit = (kind == gix::object::Kind::Commit).then(|| CommitId(peeled.detach()));
    Ok(Tag {
        name,
        commit,
        annotation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_remote_prefers_the_longest_known_remote() {
        let remotes = ["origin", "team", "team/alice"];
        let split = |s| split_remote(s, &remotes);
        assert_eq!(split("origin/main"), ("origin".into(), "main".into()));
        assert_eq!(
            split("origin/feature/x"),
            ("origin".into(), "feature/x".into())
        );
        assert_eq!(split("team/alice/wip"), ("team/alice".into(), "wip".into()));
        assert_eq!(split("team/main"), ("team".into(), "main".into()));
        assert_eq!(split("unknown/b"), ("unknown".into(), "b".into()));
        assert_eq!(split("originx/b"), ("originx".into(), "b".into()));
    }
}
