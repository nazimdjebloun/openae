//! Creating, switching, renaming and deleting branches, with the `git` CLI.
//!
//! A switch carries uncommitted changes along when git can; when they
//! would be overwritten, git refuses ([`is_blocked_by_changes`]) and the
//! caller can ask to stash them first. A delete refuses a branch that isn't
//! merged ([`is_unmerged`]) unless forced.

use std::path::Path;

use crate::GitError;
use crate::cli::run_git;

/// A change to the repo's branches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchWrite {
    /// A new branch.
    Create {
        /// Its name.
        name: String,
        /// Where it starts: a branch, tag or commit; `HEAD` when `None`.
        start: Option<String>,
        /// Switch to it once made.
        switch: bool,
    },
    /// Switches branch.
    Switch {
        /// Where to.
        to: SwitchTo,
        /// Stash uncommitted changes first, untracked files too, so the
        /// switch can't be refused for them. The stash stays for the user
        /// to apply or drop.
        stash: bool,
    },
    /// Renames a local branch.
    Rename {
        /// Its name now.
        from: String,
        /// Its new name.
        to: String,
    },
    /// Deletes a local branch.
    Delete {
        /// Its name.
        name: String,
        /// Delete it even when it isn't merged.
        force: bool,
    },
    /// Sets the remote branch a local one tracks, or stops it tracking one.
    SetUpstream {
        /// The local branch.
        name: String,
        /// A remote-tracking branch such as `origin/main`; `None` unsets it.
        upstream: Option<String>,
    },
}

/// Where a switch goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchTo {
    /// A local branch, by its short name.
    Local(String),
    /// A remote-tracking branch such as `origin/feature`: switches to a new
    /// local `feature` that tracks it.
    Remote(String),
}

impl SwitchTo {
    /// The branch `HEAD` is on after the switch.
    pub fn local_name(&self) -> &str {
        match self {
            Self::Local(name) => name,
            Self::Remote(full) => full.split_once('/').map_or(full.as_str(), |(_, name)| name),
        }
    }
}

/// Makes `write` with `git` in `workdir`.
///
/// # Errors
///
/// Git's own words when it refuses, such as a name that is taken, changes a
/// switch would overwrite, or a branch that isn't merged.
pub fn write_branch(workdir: &Path, write: &BranchWrite) -> Result<(), GitError> {
    match write {
        BranchWrite::Create {
            name,
            start,
            switch,
        } => {
            let mut args = if *switch {
                vec!["switch", "--quiet", "--create", name]
            } else {
                vec!["branch", name]
            };
            args.extend(start.as_deref());
            run_git(workdir, &args, None).map(drop)
        }
        BranchWrite::Switch { to, stash } => {
            let stashed = *stash && stash_changes(workdir, to.local_name())?;
            let Err(refused) = switch(workdir, to) else {
                return Ok(());
            };
            if !stashed {
                return Err(refused);
            }
            // Put the changes back where they were.
            match run_git(workdir, &["stash", "pop", "--quiet", "--index"], None) {
                Ok(_) => Err(refused),
                Err(pop) => Err(GitError::Command {
                    command: "git switch".into(),
                    message: format!(
                        "{refused}\nYour changes were stashed first and couldn't be put back \
                         ({pop}). They are safe: apply the newest entry in the stash list."
                    ),
                }),
            }
        }
        BranchWrite::Rename { from, to } => {
            run_git(workdir, &["branch", "--move", from, to], None).map(drop)
        }
        BranchWrite::Delete { name, force } => {
            let flag = if *force { "-D" } else { "-d" };
            run_git(workdir, &["branch", flag, name], None).map(drop)
        }
        BranchWrite::SetUpstream { name, upstream } => {
            let args = match upstream {
                Some(upstream) => vec!["branch", "--set-upstream-to", upstream, name],
                None => vec!["branch", "--unset-upstream", name],
            };
            run_git(workdir, &args, None).map(drop)
        }
    }
}

fn switch(workdir: &Path, to: &SwitchTo) -> Result<(), GitError> {
    let args = match to {
        SwitchTo::Local(name) => vec!["switch", "--quiet", name.as_str()],
        SwitchTo::Remote(full) => vec!["switch", "--quiet", "--track", full.as_str()],
    };
    run_git(workdir, &args, None).map(drop)
}

/// Stashes every uncommitted change, untracked files too. `false` when
/// there was nothing to stash.
fn stash_changes(workdir: &Path, to: &str) -> Result<bool, GitError> {
    let message = format!("openAE: before switching to {to}");
    let said = run_git(
        workdir,
        &[
            "stash",
            "push",
            "--include-untracked",
            "--message",
            &message,
        ],
        None,
    )?;
    Ok(!said.contains("No local changes to save"))
}

/// Git refused a switch, in `message`, because it would overwrite
/// uncommitted changes (or untracked files).
pub fn is_blocked_by_changes(message: &str) -> bool {
    message.contains("would be overwritten by checkout")
        || message.contains("would be overwritten by switch")
}

/// Git refused to delete a branch, in `message`, because it isn't merged.
pub fn is_unmerged(message: &str) -> bool {
    message.contains("is not fully merged")
}

/// What is wrong with `name` as a new branch name, by git's rules
/// (`git check-ref-format --branch`); `None` when it is fine.
pub fn branch_name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("Type a name for the branch");
    }
    if name.chars().any(|c| c.is_whitespace()) {
        return Some("A branch name can't have spaces");
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
    {
        return Some("A branch name can't have ~ ^ : ? * [ or \\");
    }
    if name.starts_with('-') {
        return Some("A branch name can't start with -");
    }
    if name == "@" || name.contains("@{") {
        return Some("A branch name can't be @ or have @{");
    }
    if name.contains("..") {
        return Some("A branch name can't have ..");
    }
    if name.starts_with('/') || name.ends_with('/') || name.contains("//") {
        return Some("A branch name can't start or end with / or have //");
    }
    let bad_part = name
        .split('/')
        .any(|part| part.starts_with('.') || part.ends_with(".lock"));
    if bad_part {
        return Some("No part of a branch name can start with . or end with .lock");
    }
    if name.ends_with('.') {
        return Some("A branch name can't end with .");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{SwitchTo, branch_name_problem};

    #[test]
    fn names_follow_gits_rules() {
        for good in ["main", "feature/login", "fix-12", "v1.2", "été", "a@b"] {
            assert_eq!(branch_name_problem(good), None, "{good}");
        }
        for bad in [
            "",
            "my branch",
            "a..b",
            "-x",
            "a/",
            "/a",
            "a//b",
            ".hidden",
            "a/.b",
            "x.lock",
            "a.",
            "@",
            "a@{1}",
            "what?",
            "a:b",
            "tab\there",
        ] {
            assert!(branch_name_problem(bad).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn a_remote_branch_switches_to_its_own_name() {
        assert_eq!(
            SwitchTo::Remote("origin/feature/x".into()).local_name(),
            "feature/x"
        );
        assert_eq!(SwitchTo::Local("main".into()).local_name(), "main");
    }
}
