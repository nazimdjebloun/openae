//! Bisecting: finding the commit that broke something by marking commits
//! good or bad while git checks out the one halfway between.
//!
//! A bisect is an operation in progress ([`crate::Operation::Bisect`]);
//! ending it is [`crate::step_operation`] with `Abort` (`git bisect reset`),
//! which puts `HEAD` back where it was.

use std::path::Path;

use crate::GitError;
use crate::cli::run_git;

/// What a tested commit turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BisectVerdict {
    /// The problem isn't there.
    Good,
    /// The problem is there.
    Bad,
    /// It can't be tested (it doesn't build, say): git picks a neighbour.
    Skip,
}

impl BisectVerdict {
    fn verb(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Bad => "bad",
            Self::Skip => "skip",
        }
    }
}

/// A step of a bisect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BisectWrite {
    /// Starts one between a commit that has the problem and an older one
    /// that doesn't; git checks out the commit halfway between.
    Start {
        /// A commit with the problem, as a full id.
        bad: String,
        /// An older commit without it, as a full id.
        good: String,
    },
    /// Marks a commit (`HEAD` when `None`); git checks out the next one, or
    /// names the first bad commit.
    Mark {
        /// The commit, as a full id.
        commit: Option<String>,
        /// What it turned out to be.
        verdict: BisectVerdict,
    },
}

/// Takes `write` with `git` in `workdir` and returns what git reported, in
/// short: how many commits are left, or which commit is the first bad one.
///
/// # Errors
///
/// Git's words, such as local changes in the way of checking out a commit,
/// or a good commit that isn't older than the bad one.
pub fn write_bisect(workdir: &Path, write: &BisectWrite) -> Result<Option<String>, GitError> {
    let out = match write {
        BisectWrite::Start { bad, good } => run_git(
            workdir,
            &["bisect", "start", bad.as_str(), good.as_str()],
            None,
        )?,
        BisectWrite::Mark { commit, verdict } => {
            let mut args = vec!["bisect", verdict.verb()];
            args.extend(commit.as_deref());
            run_git(workdir, &args, None)?
        }
    };
    Ok(bisect_report(&out))
}

/// The line worth showing from git's bisect output: `Bisecting: 3 revisions
/// left to test after this (roughly 2 steps)`, or `abc1234 is the first bad
/// commit` with that commit's subject.
pub fn bisect_report(out: &str) -> Option<String> {
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    if let Some(ix) = lines
        .iter()
        .position(|line| line.ends_with("is the first bad commit"))
    {
        let found = lines[ix];
        let id = found.split_whitespace().next().unwrap_or_default();
        let short: String = id.chars().take(7).collect();
        // The commit's message follows, indented, after its header lines.
        let subject = lines[ix + 1..]
            .iter()
            .skip_while(|line| !line.is_empty())
            .find(|line| !line.is_empty());
        return Some(match subject {
            Some(subject) => format!("{short} is the first bad commit: {subject}"),
            None => format!("{short} is the first bad commit"),
        });
    }
    lines
        .iter()
        .find(|line| line.starts_with("Bisecting:"))
        .map(|line| (*line).to_owned())
}
