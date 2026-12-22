//! Fetch, pull and push: the commands that talk to a remote.
//!
//! They run the real `git`, so the user's credential helper, SSH keys and
//! config all work as in a terminal. Nothing ever prompts in a terminal; a
//! run the user asked for may still open the credential helper's own sign-in
//! window, and a background run may not ([`SyncWrite::Fetch`]).
//!
//! Each run streams git's progress ([`Progress`]) and stops when asked
//! ([`GitError::Cancelled`]). A failure keeps git's message; [`sync_problem`]
//! sorts the ones the app answers with a question or a plain explanation.
//!
//! A force push is only ever `--force-with-lease --force-if-includes`: it
//! stops when the remote branch has commits this repo never had checked out,
//! even ones a background fetch brought in.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::GitError;
use crate::cli::run_git_watched;

/// A command that talks to a remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncWrite {
    /// Fetches every remote, dropping remote branches deleted there.
    Fetch {
        /// Nobody asked for it (auto-fetch): credential helpers and SSH may
        /// not open a window to ask for a sign-in; it fails instead.
        background: bool,
    },
    /// Pulls the current branch's upstream into it.
    Pull {
        /// Merge, rebase, or what the user's config says.
        how: PullHow,
        /// Stashes local changes first and puts them back after.
        autostash: bool,
    },
    /// Pushes the current branch.
    Push {
        /// Pushes to this remote under the same name and makes that the
        /// branch's upstream; `None` pushes to the upstream it has.
        publish_to: Option<String>,
        /// Replaces the remote branch, but only if it holds nothing this
        /// repo hasn't seen (`--force-with-lease --force-if-includes`).
        force: bool,
    },
    /// Pushes one tag, or every tag, to a remote.
    PushTags {
        /// Where to.
        remote: String,
        /// The tag; `None` pushes them all.
        tag: Option<String>,
    },
    /// Deletes a branch or tag on a remote. The local one, if any, stays.
    DeleteRemote {
        /// The remote.
        remote: String,
        /// The branch or tag's name there.
        name: String,
        /// A tag, not a branch.
        tag: bool,
    },
}

/// How a pull joins the upstream's commits to the branch's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PullHow {
    /// As `pull.rebase` and `pull.ff` say. Fails with
    /// [`SyncProblem::Diverged`] when both moved and neither is set.
    #[default]
    Config,
    /// Merges the upstream in (`--no-rebase`).
    Merge,
    /// Replays the branch's own commits on the upstream (`--rebase`).
    Rebase,
}

/// A step of git's progress, such as "Receiving objects" at 45%.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// What git is doing, in its words.
    pub phase: String,
    /// How far along, when git says.
    pub percent: Option<u8>,
}

impl Progress {
    /// Reads one line of git's stderr as progress: `Receiving objects:  45%
    /// (450/1000), 1.2 MiB`, `Enumerating objects: 5, done.`, either with a
    /// `remote: ` in front. `None` for anything else.
    pub fn parse(line: &str) -> Option<Self> {
        let mut line = line.trim();
        while let Some(rest) = line.strip_prefix("remote:") {
            line = rest.trim_start();
        }
        let (phase, rest) = line.split_once(": ")?;
        let words = phase.chars().all(|c| c.is_ascii_alphabetic() || c == ' ');
        if !words || !phase.contains(' ') || phase.starts_with(' ') {
            return None;
        }
        let rest = rest.trim_start();
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return None;
        }
        let percent = rest[digits.len()..]
            .starts_with('%')
            .then(|| digits.parse::<u8>().ok())
            .flatten()
            .map(|percent| percent.min(100));
        Some(Self {
            phase: phase.to_owned(),
            percent,
        })
    }
}

/// Runs `write` in `workdir`, handing each step of git's progress to
/// `on_progress`. Setting `cancel` stops it ([`GitError::Cancelled`]).
pub fn run_sync(
    workdir: &Path,
    write: &SyncWrite,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), GitError> {
    let mut args = Vec::new();
    let mut env = Vec::new();
    // Ref names built here, borrowed into `args` once the match is done.
    let mut refs: Vec<String> = Vec::new();
    match write {
        SyncWrite::Fetch { background } => {
            if *background {
                // Git Credential Manager's sign-in window, and ssh's askpass.
                args.extend(["-c", "credential.interactive=never"]);
                env.extend([
                    ("GCM_INTERACTIVE", "never"),
                    ("SSH_ASKPASS_REQUIRE", "never"),
                ]);
            }
            args.extend(["fetch", "--all", "--prune", "--progress"]);
        }
        SyncWrite::Pull { how, autostash } => {
            args.extend(["pull", "--progress"]);
            match how {
                PullHow::Config => {}
                PullHow::Merge => args.push("--no-rebase"),
                PullHow::Rebase => args.push("--rebase"),
            }
            if *autostash {
                args.push("--autostash");
            }
        }
        SyncWrite::Push { publish_to, force } => {
            args.extend(["push", "--progress"]);
            if *force {
                args.extend(["--force-with-lease", "--force-if-includes"]);
            }
            if let Some(remote) = publish_to {
                args.extend(["--set-upstream", remote.as_str(), "HEAD"]);
            }
        }
        SyncWrite::PushTags { remote, tag } => {
            args.extend(["push", "--progress", remote.as_str()]);
            match tag {
                Some(tag) => refs.push(format!("refs/tags/{tag}")),
                None => args.push("--tags"),
            }
        }
        SyncWrite::DeleteRemote { remote, name, tag } => {
            args.extend(["push", "--progress", remote.as_str(), "--delete"]);
            let kind = if *tag { "tags" } else { "heads" };
            refs.push(format!("refs/{kind}/{name}"));
        }
    }
    args.extend(refs.iter().map(String::as_str));
    run_git_watched(workdir, &args, &env, cancel, &mut |line| {
        if let Some(progress) = Progress::parse(line) {
            on_progress(progress);
        }
    })
    .map(drop)
}

/// A failed fetch, pull or push the app can say more about than git does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncProblem {
    /// The remote wanted a sign-in that failed or couldn't be asked for.
    SignIn,
    /// The remote couldn't be reached: offline, a wrong URL, or no access.
    Unreachable,
    /// The remote branch has commits the local one doesn't: pull first.
    Rejected,
    /// A force push stopped: the remote branch moved since this repo last
    /// had it checked out.
    Stale,
    /// Both the branch and its upstream have commits of their own and the
    /// config doesn't say whether to merge or rebase.
    Diverged,
    /// The branch has no upstream to pull from or push to.
    NoUpstream,
    /// Local changes would be overwritten.
    LocalChanges,
    /// The merge or rebase stopped on conflicts, which are now in the files.
    Conflict,
}

/// Sorts a failed [`run_sync`] by what git said (its messages are always
/// English here). `None` for failures that only git's own words describe.
pub fn sync_problem(error: &GitError) -> Option<SyncProblem> {
    let GitError::Command { message, .. } = error else {
        return None;
    };
    let said = message.to_ascii_lowercase();
    let any = |needles: &[&str]| needles.iter().any(|needle| said.contains(needle));
    // Checked in order: a rejected push also says "failed to push", and an
    // SSH sign-in failure also says "could not read from remote".
    if any(&["(stale info)", "(remote ref updated since checkout)"]) {
        Some(SyncProblem::Stale)
    } else if any(&["[rejected]", "(fetch first)", "(non-fast-forward)"]) {
        Some(SyncProblem::Rejected)
    } else if any(&[
        "authentication failed",
        "terminal prompts disabled",
        "could not read username",
        "could not read password",
        "permission denied (publickey",
        "host key verification failed",
        "access denied",
        "the requested url returned error: 401",
        "the requested url returned error: 403",
    ]) {
        Some(SyncProblem::SignIn)
    } else if any(&["conflict (", "automatic merge failed", "could not apply"]) {
        Some(SyncProblem::Conflict)
    } else if any(&[
        "would be overwritten by merge",
        "would be overwritten by checkout",
        "your local changes to the following files would be overwritten",
        "cannot pull with rebase: you have unstaged changes",
        "cannot pull with rebase: your index contains uncommitted changes",
        "please commit or stash them",
        "please commit your changes or stash them",
    ]) {
        Some(SyncProblem::LocalChanges)
    } else if any(&[
        "need to specify how to reconcile divergent branches",
        "not possible to fast-forward",
    ]) {
        Some(SyncProblem::Diverged)
    } else if any(&[
        "no tracking information for the current branch",
        "has no upstream branch",
    ]) {
        Some(SyncProblem::NoUpstream)
    } else if any(&[
        "could not resolve host",
        "unable to access",
        "could not read from remote repository",
        "does not appear to be a git repository",
        "connection timed out",
        "connection refused",
        "failed to connect",
        "network is unreachable",
        "repository not found",
    ]) {
        Some(SyncProblem::Unreachable)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Progress, SyncProblem, sync_problem};
    use crate::GitError;

    fn progress(phase: &str, percent: Option<u8>) -> Option<Progress> {
        Some(Progress {
            phase: phase.into(),
            percent,
        })
    }

    #[test]
    fn progress_lines_read() {
        assert_eq!(
            Progress::parse("Receiving objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s"),
            progress("Receiving objects", Some(45))
        );
        assert_eq!(
            Progress::parse("remote: Counting objects: 100% (3/3), done."),
            progress("Counting objects", Some(100))
        );
        assert_eq!(
            Progress::parse("remote: Enumerating objects: 5, done."),
            progress("Enumerating objects", None)
        );
        assert_eq!(
            Progress::parse("fatal: unable to access 'x': 3 tries"),
            None
        );
        assert_eq!(Progress::parse("From ../origin"), None);
        assert_eq!(Progress::parse(" * branch main -> FETCH_HEAD"), None);
        assert_eq!(Progress::parse("To ../origin"), None);
    }

    fn problem(message: &str) -> Option<SyncProblem> {
        sync_problem(&GitError::Command {
            command: "git push".into(),
            message: message.into(),
        })
    }

    #[test]
    fn failures_sort_by_what_git_said() {
        let rejected = "To ../origin\n ! [rejected]        main -> main (fetch first)\nFailed to push some refs to '../origin'";
        assert_eq!(problem(rejected), Some(SyncProblem::Rejected));
        let stale = " ! [rejected]        main -> main (stale info)\nFailed to push some refs";
        assert_eq!(problem(stale), Some(SyncProblem::Stale));
        let https = "Could not read Username for 'https://github.com': terminal prompts disabled";
        assert_eq!(problem(https), Some(SyncProblem::SignIn));
        let ssh = "git@github.com: Permission denied (publickey).\nCould not read from remote repository.";
        assert_eq!(problem(ssh), Some(SyncProblem::SignIn));
        let offline =
            "Unable to access 'https://github.com/a/b/': Could not resolve host: github.com";
        assert_eq!(problem(offline), Some(SyncProblem::Unreachable));
        let diverged = "Need to specify how to reconcile divergent branches.";
        assert_eq!(problem(diverged), Some(SyncProblem::Diverged));
        let dirty = "Your local changes to the following files would be overwritten by merge:\n\tf.txt\nPlease commit your changes or stash them before you merge.\nAborting";
        assert_eq!(problem(dirty), Some(SyncProblem::LocalChanges));
        let conflict = "CONFLICT (content): Merge conflict in f.txt\nAutomatic merge failed; fix conflicts and then commit the result.";
        assert_eq!(problem(conflict), Some(SyncProblem::Conflict));
        let none = "The current branch main has no upstream branch.";
        assert_eq!(problem(none), Some(SyncProblem::NoUpstream));
        assert_eq!(problem("Something else went wrong"), None);
        let cancelled = GitError::Cancelled {
            command: "git fetch".into(),
        };
        assert_eq!(sync_problem(&cancelled), None);
    }
}
