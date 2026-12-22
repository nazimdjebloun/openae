//! Finishing or abandoning an operation git left half done: a merge,
//! rebase, cherry-pick, revert, patch series or bisect that stopped (on a
//! conflict, or to let the user look).
//!
//! Continuing takes git's default message where one is needed (the editor
//! is `true`, so it is accepted as written). Aborting puts the branch and
//! files back to where they were before the operation started.

use std::path::Path;

use crate::GitError;
use crate::cli::run_git;
use crate::repo::Operation;

/// What to do with the operation in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationStep {
    /// Go on, once the conflicts are resolved and staged.
    Continue,
    /// Leave out the current commit (rebase, cherry-pick, revert, patches).
    Skip,
    /// Stop and put everything back as it was before.
    Abort,
}

impl OperationStep {
    /// Whether `operation` can take this step.
    pub fn applies_to(self, operation: Operation) -> bool {
        !matches!(
            (self, operation),
            (Self::Skip, Operation::Merge | Operation::Bisect)
                | (Self::Continue, Operation::Bisect)
        )
    }
}

/// Takes `step` on `operation` with `git` in `workdir`.
///
/// # Errors
///
/// Git's words, such as conflicts that aren't resolved yet.
pub fn step_operation(
    workdir: &Path,
    operation: Operation,
    step: OperationStep,
) -> Result<(), GitError> {
    let verb = match operation {
        Operation::Merge => "merge",
        Operation::Rebase { .. } => "rebase",
        Operation::CherryPick => "cherry-pick",
        Operation::Revert => "revert",
        Operation::ApplyMailbox => "am",
        Operation::Bisect => {
            return match step {
                OperationStep::Abort => run_git(workdir, &["bisect", "reset"], None).map(drop),
                _ => Err(GitError::Command {
                    command: "git bisect".into(),
                    message: "A bisect can only be ended.".into(),
                }),
            };
        }
    };
    let flag = match step {
        OperationStep::Continue => "--continue",
        OperationStep::Skip => "--skip",
        OperationStep::Abort => "--abort",
    };
    run_git(workdir, &[verb, flag], None).map(drop)
}
