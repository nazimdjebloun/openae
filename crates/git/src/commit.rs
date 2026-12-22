//! Committing what is staged, through the `git` CLI, so hooks, signing
//! (`commit.gpgsign`) and the user's identity all come from git itself.

use std::path::Path;

use crate::GitError;
use crate::cli::run_git;

/// How to commit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CommitOptions {
    /// Replace the last commit (its message and what is staged now).
    pub amend: bool,
    /// Add a `Signed-off-by` trailer with the committer's name.
    pub signoff: bool,
}

/// Commits what is staged with `message`, handed to git on stdin. A hook
/// that refuses, a missing identity or nothing to commit fail with git's own
/// words (a hook's output included).
pub fn commit(workdir: &Path, message: &str, options: CommitOptions) -> Result<(), GitError> {
    let mut args = vec!["commit", "--quiet", "--file=-"];
    if options.amend {
        args.push("--amend");
    }
    if options.signoff {
        args.push("--signoff");
    }
    run_git(workdir, &args, Some(message.as_bytes())).map(drop)
}
