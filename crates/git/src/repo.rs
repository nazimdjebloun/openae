//! Which repo and worktree a folder belongs to, and the repo's shape: `HEAD`,
//! any operation left half done, and its remotes.
//!
//! [`RepoId`] and [`WorktreeId`] are the keys every other piece of git state is
//! filed under. Two worktrees of one repo share a `RepoId` (refs, objects and
//! remotes are shared) and differ in `WorktreeId` (each has its own index,
//! `HEAD` and files).

use std::fmt;
use std::path::{Component, Path, PathBuf};

use gix::bstr::ByteSlice;

use crate::error::GitError;

/// A repo, named by its common git dir: the folder holding the refs and
/// objects that all its worktrees share. Absolute, with `..` resolved.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoId(pub(crate) PathBuf);

impl RepoId {
    /// The common git dir, such as `C:\code\app\.git`.
    pub fn common_dir(&self) -> &Path {
        &self.0
    }
}

/// One worktree of a repo, named by its private git dir: the repo's own git
/// dir for the main worktree, `.git/worktrees/<name>` for a linked one.
/// Absolute, with `..` resolved.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorktreeId(pub(crate) PathBuf);

impl WorktreeId {
    /// The worktree's private git dir.
    pub fn git_dir(&self) -> &Path {
        &self.0
    }
}

/// A commit's object id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommitId(pub(crate) gix::ObjectId);

impl CommitId {
    /// The full hex id.
    pub fn hex(&self) -> String {
        self.0.to_string()
    }

    /// The first seven hex digits, the way `git log --oneline` shows them.
    pub fn short(&self) -> String {
        self.0.to_hex_with_len(7).to_string()
    }

    /// The id a full hex string names (as [`Self::hex`] writes it), or
    /// `None` for anything else, a short id included.
    pub fn from_hex(hex: &str) -> Option<Self> {
        let id = gix::ObjectId::from_hex(hex.as_bytes()).ok()?;
        Some(Self(id))
    }
}

impl fmt::Display for CommitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<gix::ObjectId> for CommitId {
    fn from(id: gix::ObjectId) -> Self {
        Self(id)
    }
}

/// Who did something, and when: a commit's author or committer, a tagger, the
/// person who made a stash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// The name as recorded.
    pub name: String,
    /// The email as recorded.
    pub email: String,
    /// Seconds since the Unix epoch, UTC.
    pub seconds: i64,
    /// The recorder's UTC offset in seconds, for showing local time.
    pub offset: i32,
}

impl Signature {
    pub(crate) fn from_ref(sig: gix::actor::SignatureRef<'_>) -> Self {
        let time = sig.time().unwrap_or_default();
        Self {
            name: sig.name.to_str_lossy().into_owned(),
            email: sig.email.to_str_lossy().into_owned(),
            seconds: time.seconds,
            offset: time.offset,
        }
    }

    pub(crate) fn from_owned(sig: &gix::actor::Signature) -> Self {
        Self {
            name: sig.name.to_str_lossy().into_owned(),
            email: sig.email.to_str_lossy().into_owned(),
            seconds: sig.time.seconds,
            offset: sig.time.offset,
        }
    }
}

/// How a repo is laid out on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoKind {
    /// The repo's main worktree, with `.git` as a folder inside it.
    Main,
    /// A worktree added with `git worktree add`.
    Linked,
    /// A submodule checked out inside another repo.
    Submodule,
    /// No worktree at all: only the git data.
    Bare,
}

/// What `HEAD` points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    /// A branch with at least one commit.
    Branch {
        /// The short name, such as `main` or `feature/login`.
        name: String,
        /// The commit the branch points at.
        commit: CommitId,
    },
    /// A branch with no commits yet, as in a fresh `git init`.
    Unborn {
        /// The short name of the branch the first commit will create.
        name: String,
    },
    /// A commit checked out directly, not through a branch.
    Detached {
        /// The checked-out commit.
        commit: CommitId,
    },
}

impl Head {
    /// The branch name, if `HEAD` is on a branch (born or not).
    pub fn branch(&self) -> Option<&str> {
        match self {
            Self::Branch { name, .. } | Self::Unborn { name } => Some(name),
            Self::Detached { .. } => None,
        }
    }

    /// The commit `HEAD` resolves to, if there is one.
    pub fn commit(&self) -> Option<CommitId> {
        match self {
            Self::Branch { commit, .. } | Self::Detached { commit } => Some(*commit),
            Self::Unborn { .. } => None,
        }
    }
}

/// An operation git has started and not finished, usually stopped on a
/// conflict. The UI shows it as a banner with the way out (continue, abort).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// `git merge`.
    Merge,
    /// `git rebase`.
    Rebase {
        /// Started with `--interactive` (or by a tool using the same backend).
        interactive: bool,
    },
    /// `git cherry-pick`, of one commit or a sequence.
    CherryPick,
    /// `git revert`, of one commit or a sequence.
    Revert,
    /// `git bisect`.
    Bisect,
    /// `git am`, applying patches from a mailbox.
    ApplyMailbox,
}

impl From<gix::state::InProgress> for Operation {
    fn from(state: gix::state::InProgress) -> Self {
        use gix::state::InProgress as P;
        match state {
            P::Merge => Self::Merge,
            // `git rebase` without `-i` on the old `am` backend.
            P::ApplyMailboxRebase | P::Rebase => Self::Rebase { interactive: false },
            P::RebaseInteractive => Self::Rebase { interactive: true },
            P::CherryPick | P::CherryPickSequence => Self::CherryPick,
            P::Revert | P::RevertSequence => Self::Revert,
            P::Bisect => Self::Bisect,
            P::ApplyMailbox => Self::ApplyMailbox,
        }
    }
}

/// A remote's URL as configured, plus the parts the forge layer maps to an
/// owner and repo. This crate doesn't decide which forge a URL belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteUrl {
    /// The URL as git would use it, after `insteadOf` rewrites.
    pub url: String,
    /// The host, such as `github.com`, when the URL has one (a local path
    /// doesn't).
    pub host: Option<String>,
    /// The path with any leading `/` removed, such as `owner/repo.git`.
    pub path: String,
}

impl RemoteUrl {
    fn from_gix(url: &gix::Url) -> Self {
        Self {
            url: url.to_bstring().to_str_lossy().into_owned(),
            host: url.host().map(str::to_owned),
            path: url.path.to_str_lossy().trim_start_matches('/').to_owned(),
        }
    }
}

/// One configured remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    /// The remote's name, such as `origin`.
    pub name: String,
    /// Where `git fetch` reads from. `None` if unset or unreadable.
    pub fetch: Option<RemoteUrl>,
    /// Where `git push` writes to: the push URL if one is set, else the fetch
    /// URL.
    pub push: Option<RemoteUrl>,
}

/// One repo and worktree, as seen from a folder inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoInfo {
    /// The repo, shared by all its worktrees.
    pub repo: RepoId,
    /// This worktree.
    pub worktree: WorktreeId,
    /// The checked-out folder; `None` for a bare repo.
    pub workdir: Option<PathBuf>,
    /// How the repo is laid out.
    pub kind: RepoKind,
    /// What `HEAD` points at.
    pub head: Head,
    /// An operation left half done, if any.
    pub operation: Option<Operation>,
    /// The remotes, sorted by name.
    pub remotes: Vec<Remote>,
}

/// Finds the repo and worktree that contain `folder` and reads their shape.
///
/// Returns `Ok(None)` when `folder` is in no repo.
pub fn open(folder: &Path) -> Result<Option<RepoInfo>, GitError> {
    Ok(discover(folder)?.map(|(info, _)| info))
}

/// [`open`], also handing back the gix repo it opened, so a caller reading
/// several things (a snapshot) opens the repo once rather than per read.
pub(crate) fn discover(folder: &Path) -> Result<Option<(RepoInfo, gix::Repository)>, GitError> {
    let open_error = |message: String| GitError::Open {
        path: folder.to_path_buf(),
        message,
    };
    let mut repo = match gix::discover(folder) {
        Ok(repo) => repo,
        Err(err) if err.is_not_found() => return Ok(None),
        Err(err) => return Err(open_error(err.to_string())),
    };
    repo.make_paths_absolute()
        .map_err(|err| open_error(err.to_string()))?;
    let info = read_info(&repo)?;
    Ok(Some((info, repo)))
}

/// Opens the gix repo for the worktree `info` describes: from its folder, or
/// from the git dir when the repo is bare.
pub(crate) fn open_gix(info: &RepoInfo) -> Result<gix::Repository, GitError> {
    let path = info.workdir.as_deref().unwrap_or(info.worktree.git_dir());
    let mut repo = gix::open(path).map_err(|err| GitError::Open {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    repo.make_paths_absolute().map_err(|err| GitError::Open {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    Ok(repo)
}

/// A [`GitError::Read`] about `what` in `repo`.
pub(crate) fn read_error(
    repo: &gix::Repository,
    what: &'static str,
) -> impl Fn(String) -> GitError {
    let path = repo.git_dir().to_path_buf();
    move |message| GitError::Read {
        path: path.clone(),
        what,
        message,
    }
}

fn read_info(repo: &gix::Repository) -> Result<RepoInfo, GitError> {
    Ok(RepoInfo {
        repo: RepoId(clean(repo.common_dir())),
        worktree: WorktreeId(clean(repo.git_dir())),
        workdir: repo.workdir().map(clean),
        kind: kind(repo),
        head: head(repo)?,
        operation: repo.state().map(Operation::from),
        remotes: remotes(repo),
    })
}

fn kind(repo: &gix::Repository) -> RepoKind {
    use gix::repository::Kind;
    if repo.is_bare() {
        return RepoKind::Bare;
    }
    match repo.kind() {
        Kind::Submodule => RepoKind::Submodule,
        Kind::LinkedWorkTree => RepoKind::Linked,
        Kind::Common => RepoKind::Main,
    }
}

pub(crate) fn head(repo: &gix::Repository) -> Result<Head, GitError> {
    let read_error = |message: String| GitError::Read {
        path: repo.git_dir().to_path_buf(),
        what: "HEAD",
        message,
    };
    let head = repo.head().map_err(|err| read_error(err.to_string()))?;
    let name = head
        .referent_name()
        .map(|name| name.shorten().to_str_lossy().into_owned());
    let commit = head.id().map(|id| CommitId(id.detach()));
    match (name, commit) {
        (Some(name), Some(commit)) => Ok(Head::Branch { name, commit }),
        (Some(name), None) => Ok(Head::Unborn { name }),
        (None, Some(commit)) => Ok(Head::Detached { commit }),
        (None, None) => Err(read_error(
            "HEAD names neither a branch nor a commit".into(),
        )),
    }
}

/// Every configured remote. One that can't be read (a malformed URL) is still
/// listed, with no URLs, so the user can see and fix it.
fn remotes(repo: &gix::Repository) -> Vec<Remote> {
    let mut remotes: Vec<Remote> = repo
        .remote_names()
        .into_iter()
        .map(|name| {
            let found = repo.find_remote(name.as_bstr()).ok();
            let url = |direction| {
                found
                    .as_ref()
                    .and_then(|remote| remote.url(direction))
                    .map(RemoteUrl::from_gix)
            };
            Remote {
                name: name.to_str_lossy().into_owned(),
                fetch: url(gix::remote::Direction::Fetch),
                push: url(gix::remote::Direction::Push),
            }
        })
        .collect();
    remotes.sort_by(|a, b| a.name.cmp(&b.name));
    remotes
}

/// `path` with `.` and `..` resolved by spelling alone, so the `../..` a
/// linked worktree's `commondir` file holds names the same folder as the main
/// worktree's `.git`. Expects an absolute path.
pub(crate) fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_resolves_dots_by_spelling() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let path = Path::new(root).join("code/app/.git/worktrees/wt/../../.");
        assert_eq!(clean(&path), Path::new(root).join("code/app/.git"));
    }

    #[test]
    fn head_accessors() {
        let commit = CommitId(gix::ObjectId::null(gix::hash::Kind::Sha1));
        let branch = Head::Branch {
            name: "main".into(),
            commit,
        };
        assert_eq!(branch.branch(), Some("main"));
        assert_eq!(branch.commit(), Some(commit));
        assert_eq!(Head::Unborn { name: "dev".into() }.commit(), None);
        assert_eq!(Head::Detached { commit }.branch(), None);
        assert_eq!(commit.short(), "0000000");
    }
}
