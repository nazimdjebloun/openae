//! Making and deleting local tags, with the `git` CLI.
//!
//! Only the local tag changes here. Pushing a tag, and deleting one on a
//! remote, talk to the remote: they are [`crate::SyncWrite`]s, and the UI
//! keeps them separate actions, so deleting a local tag never looks like it
//! deleted the remote one.

use std::path::Path;

use crate::GitError;
use crate::cli::run_git;

/// A change to the repo's tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagWrite {
    /// A new tag.
    Create {
        /// Its name, such as `v1.2.0`.
        name: String,
        /// What it points at: a branch, tag or commit; `HEAD` when `None`.
        target: Option<String>,
        /// A message makes it an annotated tag (with tagger and date);
        /// `None` makes a lightweight one.
        message: Option<String>,
    },
    /// Deletes a local tag.
    Delete {
        /// Its name.
        name: String,
    },
}

/// Makes `write` with `git` in `workdir`.
///
/// # Errors
///
/// Git's words, such as a name that is taken or a target that doesn't
/// exist.
pub fn write_tag(workdir: &Path, write: &TagWrite) -> Result<(), GitError> {
    match write {
        TagWrite::Create {
            name,
            target,
            message,
        } => {
            let message = message.as_deref().filter(|m| !m.trim().is_empty());
            let mut args = vec!["tag"];
            if message.is_some() {
                // The message on stdin keeps its lines as typed.
                args.extend(["--annotate", "--file", "-"]);
            }
            args.push(name);
            args.extend(target.as_deref());
            run_git(workdir, &args, message.map(str::as_bytes)).map(drop)
        }
        TagWrite::Delete { name } => run_git(workdir, &["tag", "--delete", name], None).map(drop),
    }
}
