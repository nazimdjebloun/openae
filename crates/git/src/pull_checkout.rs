//! Checking out a pull request's head locally, with the `git` CLI: as a
//! branch in this worktree, or in a new worktree.
//!
//! A pull request from a branch of the same repo checks out that branch,
//! tracking the remote's. One from a fork has no branch here: its head is
//! fetched from the host's `refs/pull/<n>/head` into a local `pr-<n>`.

use std::path::{Path, PathBuf};

use crate::GitError;
use crate::cli::run_git;

/// A pull request's head to check out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullCheckout {
    /// Its number.
    pub number: u64,
    /// The remote the repo's host is reached as, such as `origin`.
    pub remote: String,
    /// The head branch, when it is on the same repo; `None` for a fork.
    pub branch: Option<String>,
    /// A new worktree's folder; `None` checks out here.
    pub worktree: Option<PathBuf>,
}

impl PullCheckout {
    /// The local branch it checks out.
    pub fn local_branch(&self) -> String {
        self.branch
            .clone()
            .unwrap_or_else(|| format!("pr-{}", self.number))
    }
}

fn succeeds(workdir: &Path, args: &[&str]) -> bool {
    run_git(workdir, args, None).is_ok()
}

/// Fetches the pull request's head and checks it out; `Ok` says where.
///
/// # Errors
///
/// Git's words, such as local changes in the way, a branch checked out in
/// another worktree, or a fetch that failed.
pub fn checkout_pull(workdir: &Path, checkout: &PullCheckout) -> Result<String, GitError> {
    let local = checkout.local_branch();
    let local_ref = format!("refs/heads/{local}");
    let exists = succeeds(workdir, &["rev-parse", "--verify", "--quiet", &local_ref]);
    let current = run_git(workdir, &["symbolic-ref", "--short", "-q", "HEAD"], None)
        .map(|name| name.trim() == local)
        .unwrap_or(false);
    let head = match &checkout.branch {
        Some(branch) => {
            run_git(workdir, &["fetch", &checkout.remote, branch], None)?;
            let tracking = format!("refs/remotes/{}/{branch}", checkout.remote);
            if !exists {
                run_git(
                    workdir,
                    &[
                        "branch",
                        "--track",
                        &local,
                        &format!("{}/{branch}", checkout.remote),
                    ],
                    None,
                )?;
            }
            tracking
        }
        None => {
            run_git(
                workdir,
                &[
                    "fetch",
                    &checkout.remote,
                    &format!("refs/pull/{}/head", checkout.number),
                ],
                None,
            )?;
            let fetched = run_git(workdir, &["rev-parse", "FETCH_HEAD"], None)?;
            let fetched = fetched.trim().to_owned();
            if !exists {
                run_git(workdir, &["branch", &local, &fetched], None)?;
            }
            fetched
        }
    };
    // Brings an existing branch up to the head when it is only behind;
    // local commits on it are left alone.
    let behind = exists && succeeds(workdir, &["merge-base", "--is-ancestor", &local_ref, &head]);
    if behind && !current {
        run_git(workdir, &["branch", "-f", &local, &head], None)?;
    }
    match &checkout.worktree {
        Some(folder) => {
            let folder = folder.to_string_lossy().into_owned();
            run_git(workdir, &["worktree", "add", &folder, &local], None)?;
            Ok(format!(
                "Checked out #{} as {local} in {folder}.",
                checkout.number
            ))
        }
        None => {
            if !current {
                run_git(workdir, &["switch", &local], None)?;
            }
            if behind {
                run_git(workdir, &["merge", "--ff-only", &head], None)?;
            }
            Ok(format!("Checked out #{} as {local}.", checkout.number))
        }
    }
}
