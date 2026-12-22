//! Adding, changing and removing remotes, with the `git` CLI.
//!
//! These only change the repo's config; nothing talks to a remote. A new
//! remote has no branches until it is fetched.

use std::path::Path;

use crate::GitError;
use crate::cli::run_git;

/// A change to the repo's remotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteWrite {
    /// A new remote.
    Add {
        /// Its name, such as `upstream`.
        name: String,
        /// Where it is: an HTTPS or SSH URL, or a path.
        url: String,
    },
    /// Points a remote somewhere else (fetch and push alike).
    SetUrl {
        /// The remote.
        name: String,
        /// Its new URL.
        url: String,
    },
    /// Renames a remote, and its remote-tracking branches with it.
    Rename {
        /// Its name now.
        from: String,
        /// Its new name.
        to: String,
    },
    /// Removes a remote and its remote-tracking branches. Local branches
    /// that tracked it stop tracking anything.
    Remove {
        /// The remote.
        name: String,
    },
}

/// Makes `write` with `git` in `workdir`.
///
/// # Errors
///
/// Git's words, such as a name that is taken or a remote that doesn't
/// exist.
pub fn write_remote(workdir: &Path, write: &RemoteWrite) -> Result<(), GitError> {
    let args = match write {
        RemoteWrite::Add { name, url } => vec!["remote", "add", name.as_str(), url.as_str()],
        RemoteWrite::SetUrl { name, url } => {
            vec!["remote", "set-url", name.as_str(), url.as_str()]
        }
        RemoteWrite::Rename { from, to } => vec!["remote", "rename", from.as_str(), to.as_str()],
        RemoteWrite::Remove { name } => vec!["remote", "remove", name.as_str()],
    };
    run_git(workdir, &args, None).map(drop)
}
