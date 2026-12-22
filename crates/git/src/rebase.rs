//! Interactive rebase without an editor: the app shows the commits after a
//! base, the user picks what happens to each and their order, and this
//! writes git's todo list and runs `git rebase -i` with a sequence editor
//! that copies it in.
//!
//! Rewording takes the new message from a file, through an `exec` line
//! after the pick (`git commit --amend --only -F <file>`), so no editor
//! ever opens. Squash keeps both messages, as git does with no editor;
//! fixup keeps the first. The files live in the repo's git dir, since an
//! `edit` or a conflict stops the rebase and the later `exec` lines run on
//! `--continue`, after this call has returned.
//!
//! Only a straight line of commits is handled: a range with a merge in it
//! is refused, rather than flattened.

use std::path::{Path, PathBuf};

use crate::GitError;
use crate::cli::{run_git, run_git_env};

/// What happens to one commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RebaseAction {
    /// Kept as it is.
    Pick,
    /// Kept, with a new message.
    Reword,
    /// Kept, and the rebase stops after it to let the user change it.
    Edit,
    /// Folded into the commit before it, keeping both messages.
    Squash,
    /// Folded into the commit before it, keeping that one's message.
    Fixup,
    /// Left out.
    Drop,
}

impl RebaseAction {
    /// Every action, in menu order.
    pub const ALL: [RebaseAction; 6] = [
        Self::Pick,
        Self::Reword,
        Self::Edit,
        Self::Squash,
        Self::Fixup,
        Self::Drop,
    ];

    /// Its name, as git's todo list spells it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Reword => "reword",
            Self::Edit => "edit",
            Self::Squash => "squash",
            Self::Fixup => "fixup",
            Self::Drop => "drop",
        }
    }

    /// Folds into the commit before it.
    pub fn folds(self) -> bool {
        matches!(self, Self::Squash | Self::Fixup)
    }
}

/// One commit of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseStep {
    /// The commit, as a full id.
    pub commit: String,
    /// Its first message line.
    pub subject: String,
    /// Its whole message, the starting point for a reword.
    pub message: String,
    /// What happens to it.
    pub action: RebaseAction,
    /// The new message, for [`RebaseAction::Reword`].
    pub new_message: Option<String>,
}

/// The commits after `base` up to `HEAD`, oldest first, each a pick.
///
/// # Errors
///
/// When `base` isn't an ancestor of `HEAD`, when a commit in between is a
/// merge, or when git can't be read.
pub fn read_rebase_steps(workdir: &Path, base: &str) -> Result<Vec<RebaseStep>, GitError> {
    let refused = |message: &str| GitError::Command {
        command: "git rebase".into(),
        message: message.into(),
    };
    if run_git(
        workdir,
        &["merge-base", "--is-ancestor", base, "HEAD"],
        None,
    )
    .is_err()
    {
        return Err(refused(
            "That commit isn't on the current branch: only commits before HEAD can be rebased onto.",
        ));
    }
    let range = format!("{base}..HEAD");
    // Records end with NUL; fields split by the unit separator.
    let out = run_git(
        workdir,
        &[
            "log",
            "--reverse",
            "--format=%H%x1f%P%x1f%B%x00",
            range.as_str(),
        ],
        None,
    )?;
    let mut steps = Vec::new();
    for record in out.split('\0') {
        let record = record.trim_start_matches('\n');
        if record.trim().is_empty() {
            continue;
        }
        let mut fields = record.splitn(3, '\u{1f}');
        let (Some(commit), Some(parents), Some(message)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if parents.split_whitespace().count() > 1 {
            return Err(refused(
                "There's a merge commit after that one: only a straight line of commits can be rebased here.",
            ));
        }
        let message = message.trim_end().to_owned();
        steps.push(RebaseStep {
            commit: commit.trim().to_owned(),
            subject: message.lines().next().unwrap_or_default().to_owned(),
            message,
            action: RebaseAction::Pick,
            new_message: None,
        });
    }
    Ok(steps)
}

/// What is wrong with `steps` as a plan, if anything: nothing kept, or a
/// squash or fixup with no kept commit before it to fold into.
pub fn rebase_plan_problem(steps: &[RebaseStep]) -> Option<&'static str> {
    let mut kept = false;
    for step in steps {
        match step.action {
            RebaseAction::Drop => {}
            action if action.folds() && !kept => {
                return Some(
                    "The first kept commit can't be squashed or fixed up: there's nothing before it to fold into.",
                );
            }
            RebaseAction::Reword
                if step
                    .new_message
                    .as_deref()
                    .is_none_or(|message| message.trim().is_empty()) =>
            {
                return Some("A reworded commit needs a message.");
            }
            _ => kept = true,
        }
    }
    (!kept && !steps.is_empty())
        .then_some("Every commit is dropped: reset the branch instead if that's what you want.")
}

/// Rebases the commits after `base` as `steps` say, in their order.
///
/// # Errors
///
/// A plan with a problem ([`rebase_plan_problem`]), or git's words: a
/// conflict or an `edit` leaves the rebase in progress, for
/// [`crate::step_operation`].
pub fn run_rebase(workdir: &Path, base: &str, steps: &[RebaseStep]) -> Result<(), GitError> {
    if let Some(problem) = rebase_plan_problem(steps) {
        return Err(GitError::Command {
            command: "git rebase".into(),
            message: problem.into(),
        });
    }
    let git_dir = git_dir(workdir)?;
    // One under way still needs the files of its own plan.
    if ["rebase-merge", "rebase-apply"]
        .iter()
        .any(|state| git_dir.join(state).exists())
    {
        return Err(GitError::Command {
            command: "git rebase".into(),
            message: "A rebase is already in progress. Continue or abort it first.".into(),
        });
    }
    let folder = git_dir.join(FOLDER);
    let io = |err: std::io::Error| GitError::Command {
        command: "git rebase".into(),
        message: format!("Couldn't write the rebase plan: {err}"),
    };
    // Files of an earlier rebase that has finished.
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(io)?;
    let mut todo = String::new();
    for (ix, step) in steps.iter().enumerate() {
        let subject = step.subject.replace(['\r', '\n'], " ");
        match step.action {
            RebaseAction::Reword => {
                let file = folder.join(format!("message-{ix}.txt"));
                let message = step.new_message.as_deref().unwrap_or(&step.message);
                std::fs::write(&file, message).map_err(io)?;
                todo.push_str(&format!("pick {} {subject}\n", step.commit));
                todo.push_str(&format!(
                    "exec git commit --amend --only --allow-empty --cleanup=whitespace -F {}\n",
                    shell_path(&file)
                ));
            }
            action => todo.push_str(&format!("{} {} {subject}\n", action.word(), step.commit)),
        }
    }
    let todo_file = folder.join("todo.txt");
    std::fs::write(&todo_file, todo).map_err(io)?;
    // Git runs the sequence editor through its shell with the todo list's
    // path after it: copying our list over it is the whole edit.
    let editor = format!("cp {}", shell_path(&todo_file));
    run_git_env(
        workdir,
        &["rebase", "--interactive", "--autostash", base],
        &[("GIT_SEQUENCE_EDITOR", editor.as_str())],
        None,
    )
    .map(drop)
}

/// Where in the git dir, which the working files don't see, a rebase's plan
/// and messages are kept.
const FOLDER: &str = "openae-rebase";

fn git_dir(workdir: &Path) -> Result<PathBuf, GitError> {
    let dir = run_git(workdir, &["rev-parse", "--absolute-git-dir"], None)?;
    Ok(PathBuf::from(dir.trim()))
}

/// `path` for git's shell: forward slashes, single-quoted.
fn shell_path(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    format!("'{}'", path.replace('\'', r"'\''"))
}
