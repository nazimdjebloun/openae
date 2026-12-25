//! Whole worktrees for a chat to work in: where they go, making one with the
//! files git doesn't carry over, what removing one would lose, and removing
//! it without leaving half of it behind.
//!
//! [`crate::worktree`] has the single git commands. Everything here blocks,
//! and never forces anything the caller didn't ask for.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::GitError;
use crate::cli::run_git;
use crate::refs::read_worktrees;
use crate::repo::{Head, RepoKind, clean, open};

/// How long a worktree's name may get, in characters.
const LONGEST_NAME: usize = 24;
/// What the folder is called that holds all worktrees.
const ROOT: &str = "openAE-worktrees";
/// The file in Git's folder about a worktree that says openAE made it.
pub(crate) const MADE: &str = "made-by-openae";
/// How many names are tried before giving up.
const MOST_NAMES: usize = 200;
/// Held while a worktree is removed: each also deletes what others left.
static REMOVAL: Mutex<()> = Mutex::new(());
/// How a worktree is named while its folder is being deleted.
const REMOVING: &str = ".openae-removing-";
/// Words that say nothing about the work, left out of its name.
const FILLER: &[&str] = &[
    "a", "an", "and", "are", "can", "could", "do", "for", "hello", "hey", "hi", "i", "in", "is",
    "it", "its", "just", "lets", "like", "me", "my", "need", "now", "of", "ok", "okay", "on",
    "our", "please", "so", "some", "that", "the", "then", "there", "this", "to", "u", "want", "we",
    "with", "would", "you", "your",
];
/// Names Windows keeps for devices.
const RESERVED: &[&str] = &["con", "prn", "aux", "nul"];

/// A worktree that was just made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MadeWorktree {
    /// Its folder.
    pub path: PathBuf,
    /// Its branch, also new.
    pub branch: String,
    /// The branch it was started from, if one was checked out.
    pub base_branch: Option<String>,
    /// The commit it was started from.
    pub base_commit: String,
    /// The files that were asked for and couldn't be copied, each with why.
    pub not_copied: Vec<String>,
}

/// How a worktree stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeState {
    /// The branch checked out there, if any.
    pub branch: Option<String>,
    /// How many files are changed, new ones included.
    pub changed: usize,
    /// How many commits are neither on a remote nor on the base branch.
    pub own_commits: usize,
}

/// What goes with a worktree's folder when it is deleted.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AtStake {
    /// Files with changes that were never committed.
    pub changed: Vec<String>,
    /// What git ignores there and so says nothing about, such as `.env`.
    pub ignored: Vec<String>,
    /// Commits no branch, tag or remote holds.
    pub loose_commits: usize,
    /// What is still in a folder Git has let go of, so that nothing says
    /// what became of it.
    pub left: Vec<String>,
}

impl AtStake {
    /// Whether there is something in it that `shown` doesn't have.
    pub fn is_more_than(&self, shown: &Self) -> bool {
        let new = |now: &[String], before: &[String]| now.iter().any(|file| !before.contains(file));
        new(&self.changed, &shown.changed)
            || new(&self.ignored, &shown.ignored)
            || new(&self.left, &shown.left)
            || self.loose_commits > shown.loose_commits
    }
}

/// The folder that holds all worktrees, inside `within`: the user's home or
/// what they chose. One that is it already is taken as it is.
pub fn worktrees_root(within: &Path) -> PathBuf {
    if is_root(within) {
        within.to_path_buf()
    } else {
        within.join(ROOT)
    }
}

fn is_root(folder: &Path) -> bool {
    folder
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(ROOT))
}

/// The [`worktrees_root`] the worktree at `folder` is in, if it is in one:
/// `<root>/<project>/<name>`.
pub fn root_of_worktree(folder: &Path) -> Option<&Path> {
    folder.parent()?.parent().filter(|root| is_root(root))
}

/// What the folder of the project at `main` is called in a root, unless
/// another project of that name has it already.
pub fn project_folder_name(main: &Path) -> String {
    main.file_name().map_or_else(
        || "project".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The folder in `root` for the worktrees of the project at `main`: the one
/// that has some of its repo already, or else the first of `app`, `app-2`…
/// that nobody uses. Whose a folder is, is read from the worktrees in it.
/// Blocking.
pub fn worktree_home(root: &Path, main: &Path) -> PathBuf {
    let name = project_folder_name(main);
    let wanted = name.to_lowercase();
    let own = open(main)
        .ok()
        .flatten()
        .and_then(|info| info.repo.common_dir().canonicalize().ok());
    let mut taken = HashSet::new();
    let mut had: Option<(usize, PathBuf)> = None;
    for folder in folders_in(root) {
        let called = project_folder_name(&folder).to_lowercase();
        let Some(number) = numbered(&called, &wanted) else {
            continue;
        };
        let inside = folders_in(&folder);
        let is_own = own.is_some()
            && inside
                .iter()
                .any(|worktree| worktree.join(".git").is_file() && common_dir_of(worktree) == own);
        if is_own {
            if had.as_ref().is_none_or(|(before, _)| number < *before) {
                had = Some((number, folder));
            }
        } else if !is_empty(&folder) {
            taken.insert(called);
        }
    }
    if let Some((_, folder)) = had {
        return folder;
    }
    let free = numbers(&name).find(|name| !taken.contains(&name.to_lowercase()));
    root.join(free.unwrap_or(name))
}

/// Which of [`numbers`] of `wanted` `name` is, if it is one.
fn numbered(name: &str, wanted: &str) -> Option<usize> {
    match name.strip_prefix(wanted)? {
        "" => Some(1),
        rest => rest.strip_prefix('-')?.parse().ok(),
    }
}

/// `name`, `name-2`, `name-3`…
fn numbers(name: &str) -> impl Iterator<Item = String> {
    (1..=MOST_NAMES).map(move |at| match at {
        1 => name.to_owned(),
        at => format!("{name}-{at}"),
    })
}

/// The folders right in `folder`, by name, without what is being deleted.
fn folders_in(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with(REMOVING))
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// Whether there is nothing in `folder`, or only what is being deleted.
fn is_empty(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|entries| {
        entries
            .flatten()
            .all(|entry| entry.file_name().to_string_lossy().starts_with(REMOVING))
    })
}

/// A worktree found in a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeInRoot {
    /// Its folder.
    pub path: PathBuf,
    /// The main folder of its repo, which may be gone.
    pub main: PathBuf,
    /// The repo is there and knows it.
    pub repo_there: bool,
    /// openAE made it ([`mark_made`]).
    pub made: bool,
    /// Git was told to keep it.
    pub locked: bool,
}

/// What is in a root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InRoot {
    /// The worktrees, each project's after each other.
    pub worktrees: Vec<WorktreeInRoot>,
    /// Folders that are none, and what they are only the user knows.
    pub unknown: Vec<PathBuf>,
}

/// Looks what is in `root`. Blocking.
pub fn read_root(root: &Path) -> InRoot {
    let mut found = InRoot::default();
    for project in folders_in(root) {
        if let Some(worktree) = worktree_in_root(&project) {
            found.worktrees.push(worktree);
            continue;
        }
        let inside: Vec<_> = folders_in(&project)
            .into_iter()
            .map(|folder| (worktree_in_root(&folder), folder))
            .collect();
        if inside.iter().all(|(worktree, _)| worktree.is_none()) {
            if !is_empty(&project) {
                found.unknown.push(project);
            }
            continue;
        }
        for (worktree, folder) in inside {
            match worktree {
                Some(worktree) => found.worktrees.push(worktree),
                None => found.unknown.push(folder),
            }
        }
    }
    found
}

fn worktree_in_root(folder: &Path) -> Option<WorktreeInRoot> {
    let admin = admin_dir_of(folder)?;
    let list = admin.parent().filter(|list| list.ends_with("worktrees"))?;
    let main = folders_of_worktree(folder).into_iter().next();
    let common = list.parent()?;
    Some(WorktreeInRoot {
        path: folder.to_path_buf(),
        repo_there: main.is_some(),
        main: main.unwrap_or_else(|| {
            common
                .parent()
                .filter(|_| common.ends_with(".git"))
                .unwrap_or(common)
                .to_path_buf()
        }),
        made: admin.join(MADE).is_file(),
        locked: admin.join("locked").is_file(),
    })
}

/// Git's own folder about the linked worktree at `folder`, there or not.
fn admin_dir_of(folder: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(folder.join(".git")).ok()?;
    let admin = text.trim().strip_prefix("gitdir:")?.trim();
    Some(clean(&folder.join(admin)))
}

/// Notes in Git's own folder about the worktree at `folder` that openAE made
/// it. That goes away with the worktree, and stays when openAE forgets the
/// project.
pub fn mark_made(folder: &Path) {
    let Some(admin) = admin_dir_of(folder) else {
        return;
    };
    if let Err(err) = fs::write(admin.join(MADE), "") {
        host::log::warn("worktrees", format!("{}: {err}", admin.display()));
    }
}

/// The first folder in `home` for the worktree of `branch` that isn't there
/// yet. Blocking.
pub fn free_worktree_folder(home: &Path, branch: &str) -> PathBuf {
    numbers(branch)
        .map(|name| worktree_folder(home, &name))
        .find(|folder| !folder.exists())
        .unwrap_or_else(|| worktree_folder(home, branch))
}

/// The folder of the worktree for `branch` in `home`.
pub fn worktree_folder(home: &Path, branch: &str) -> PathBuf {
    let name: String = branch
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    home.join(name)
}

/// A short name for the work `words` ask for: `Please fix the login page` →
/// `fix-login-page`. It is good as a branch and as a folder.
pub fn worktree_name(words: &str) -> String {
    let all: Vec<String> = words
        .lines()
        .find(|line| line.chars().any(char::is_alphanumeric))
        .unwrap_or_default()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let telling: Vec<&String> = all
        .iter()
        .filter(|word| !FILLER.contains(&word.as_str()))
        .collect();
    let chosen = if telling.is_empty() {
        all.iter().collect()
    } else {
        telling
    };
    let mut name = String::new();
    for word in chosen.into_iter().take(5) {
        let longer = name.chars().count() + word.chars().count() + 1;
        if !name.is_empty() && longer > LONGEST_NAME {
            break;
        }
        if !name.is_empty() {
            name.push('-');
        }
        name.extend(word.chars().take(LONGEST_NAME));
    }
    if name.is_empty() || RESERVED.contains(&name.as_str()) {
        return "new-work".to_owned();
    }
    name
}

/// Makes a worktree for the repo at `main`, on a new branch from the commit
/// checked out there. It goes in the project's folder in `root`
/// ([`worktree_home`]) and is called `name`, or `name-2` and so on if that is
/// taken. `wanted` puts it in a folder of the user's instead. The files `copy`
/// lists come along ([`copy_files`]).
///
/// # Errors
///
/// `main` is in no repo or has no commit yet, or git's own words.
pub fn make_worktree(
    main: &Path,
    root: &Path,
    name: &str,
    wanted: Option<&Path>,
    copy: &[String],
) -> Result<MadeWorktree, GitError> {
    let (base_branch, base_commit) = start_of(main)?;
    let home = worktree_home(root, main);
    let name = free_name(main, &home, name)
        .ok_or_else(|| no_worktree("Every name for a new worktree is taken."))?;
    let path = wanted.map_or_else(|| worktree_folder(&home, &name), Path::to_path_buf);
    add_and_fill(main, root, &path, &["-b", &name], &base_commit, copy).map(|not_copied| {
        MadeWorktree {
            path,
            branch: name,
            base_branch,
            base_commit,
            not_copied,
        }
    })
}

/// Makes a worktree for the repo at `main` with the branch `branch` checked
/// out, which is there already: here, or on a remote it was fetched from. Its
/// folder is `wanted` if that is free, and otherwise named after the branch
/// like any other.
///
/// # Errors
///
/// There is no such branch, it is checked out somewhere else, or git's own
/// words.
pub fn make_worktree_of(
    main: &Path,
    root: &Path,
    branch: &str,
    wanted: Option<&Path>,
    copy: &[String],
) -> Result<MadeWorktree, GitError> {
    let (base_branch, base_commit) = start_of(main)?;
    let found = find_branch(main, branch)
        .ok_or_else(|| no_worktree(&format!("There is no branch {branch} any more.")))?;
    let home = worktree_home(root, main);
    let path = match wanted.filter(|wanted| !wanted.exists()) {
        Some(wanted) => wanted.to_path_buf(),
        None => free_worktree_folder(&home, &worktree_name(&found.name)),
    };
    // Git still knows one whose folder was deleted by hand, and gives neither
    // the folder nor the branch away again.
    if let Some(wanted) = wanted.filter(|wanted| !wanted.exists()) {
        let gone = wanted.to_string_lossy();
        run_git(main, &["worktree", "remove", "--force", &gone], None).ok();
    }
    // What it was made from is where it left the branch it goes back to.
    let base_commit = run_git(main, &["merge-base", "HEAD", &found.start], None)
        .map(|commit| commit.trim().to_owned())
        .ok()
        .filter(|commit| !commit.is_empty())
        .unwrap_or(base_commit);
    let not_copied = if found.is_local {
        add_and_fill(main, root, &path, &[], &found.name, copy)?
    } else {
        let new = ["--track", "-b", &found.name];
        add_and_fill(main, root, &path, &new, &found.start, copy)?
    };
    Ok(MadeWorktree {
        path,
        branch: found.name,
        base_branch,
        base_commit,
        not_copied,
    })
}

/// A branch that is there already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundBranch {
    /// Its name, without that of a remote.
    pub name: String,
    /// It is in this repo, not only on a remote.
    pub is_local: bool,
    /// What Git finds it by: `fix-login`, or `origin/fix-login`.
    start: String,
}

/// The branch the user means by `name`: `fix-login` here or on a remote, or
/// `origin/fix-login`.
pub fn find_branch(main: &Path, name: &str) -> Option<FoundBranch> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        return None;
    }
    let is_there = |of: &str| run_git(main, &["show-ref", "--verify", "--quiet", of], None).is_ok();
    if is_there(&format!("refs/heads/{name}")) {
        return Some(FoundBranch {
            name: name.to_owned(),
            is_local: true,
            start: name.to_owned(),
        });
    }
    let remotes = run_git(main, &["remote"], None).unwrap_or_default();
    remotes.lines().map(str::trim).find_map(|remote| {
        let short = name
            .strip_prefix(remote)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(name);
        is_there(&format!("refs/remotes/{remote}/{short}")).then(|| {
            // One of that name may be here even so.
            let is_local = is_there(&format!("refs/heads/{short}"));
            FoundBranch {
                name: short.to_owned(),
                is_local,
                start: if is_local {
                    short.to_owned()
                } else {
                    format!("{remote}/{short}")
                },
            }
        })
    })
}

/// How the branch of a worktree that is gone stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchLeft {
    /// It was deleted too.
    Gone,
    /// Everything on it is in the branch it was made from.
    Merged,
    /// It has this many commits that one doesn't.
    Ahead(usize),
}

/// How `branch` stands against `base`, or against what is checked out at
/// `main` if that isn't known or is gone.
pub fn branch_left(main: &Path, branch: &str, base: Option<&str>) -> BranchLeft {
    let there = format!("refs/heads/{branch}");
    if run_git(main, &["show-ref", "--verify", "--quiet", &there], None).is_err() {
        return BranchLeft::Gone;
    }
    let ahead_of = |base: &str| {
        run_git(
            main,
            &[
                "rev-list",
                "--count",
                "--cherry-pick",
                "--right-only",
                "--no-merges",
                &format!("{base}...{there}"),
            ],
            None,
        )
        .ok()
        .and_then(|count| count.trim().parse::<usize>().ok())
    };
    let ahead = base
        .and_then(|base| ahead_of(&format!("refs/heads/{base}")))
        .or_else(|| ahead_of("HEAD"));
    match ahead {
        Some(0) => BranchLeft::Merged,
        // Better one too many than work nobody hears of.
        Some(ahead) => BranchLeft::Ahead(ahead),
        None => BranchLeft::Ahead(1),
    }
}

fn no_worktree(message: &str) -> GitError {
    GitError::Command {
        command: "git worktree add".to_owned(),
        message: message.to_owned(),
    }
}

/// The branch and the commit checked out at `main`.
fn start_of(main: &Path) -> Result<(Option<String>, String), GitError> {
    let info = open(main)?.ok_or_else(|| {
        no_worktree("This folder isn't a Git repository, so it can't have worktrees.")
    })?;
    let Some(commit) = info.head.commit() else {
        return Err(no_worktree(
            "A worktree starts from a commit, and this repository has none yet.",
        ));
    };
    let commit = commit.hex();
    let branch = match info.head {
        Head::Branch { name, .. } => Some(name),
        _ => None,
    };
    Ok((branch, commit))
}

/// Adds the worktree at `path` with what `how` says from `start`, and copies
/// the files it needs.
fn add_and_fill(
    main: &Path,
    root: &Path,
    path: &Path,
    how: &[&str],
    start: &str,
    copy: &[String],
) -> Result<Vec<String>, GitError> {
    keep_out_of_git(root);
    let folder = path.to_string_lossy();
    let mut args = vec!["worktree", "add"];
    args.extend(how);
    args.extend([folder.as_ref(), start]);
    run_git(main, &args, None)?;
    mark_made(path);
    Ok(copy_files(main, path, copy))
}

/// `name`, or the first of `name-2`, `name-3`… that is neither a folder in
/// `home` nor a branch, here or on a remote when that was last fetched.
fn free_name(main: &Path, home: &Path, name: &str) -> Option<String> {
    let branches = |format: &str, of: &str| {
        run_git(main, &["for-each-ref", format, of], None).unwrap_or_default()
    };
    let mut taken = branches("--format=%(refname:lstrip=2)", "refs/heads");
    // `refs/remotes/origin/fix-login`, without the remote.
    taken.push('\n');
    taken.push_str(&branches("--format=%(refname:lstrip=3)", "refs/remotes"));
    let taken = taken.to_lowercase();
    let is_taken = |name: &str| {
        // A branch `a/b` is a folder of refs, so `a` can't be one too.
        let lower = name.to_lowercase();
        let below = format!("{lower}/");
        taken
            .lines()
            .any(|branch| branch == lower || branch.starts_with(&below))
            || worktree_folder(home, name).exists()
    };
    numbers(name).find(|name| !is_taken(name))
}

/// Has the repo `home` lies in, if any, leave it alone: worktrees would show
/// up there as new files otherwise. It goes in the repo's private exclude
/// file, which is never committed.
pub fn keep_out_of_git(home: &Path) {
    let Some(top) = home.ancestors().find(|dir| dir.join(".git").exists()) else {
        return;
    };
    let Ok(Some(info)) = open(top) else { return };
    let Some(below) = info
        .workdir
        .as_deref()
        .and_then(|workdir| home.strip_prefix(workdir).ok())
        .filter(|below| !below.as_os_str().is_empty())
    else {
        return;
    };
    let below: Vec<String> = below
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let line = format!("/{}/", below.join("/"));
    let folder = info.repo.common_dir().join("info");
    let file = folder.join("exclude");
    let mut text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
        Err(err) => return host::log::warn("worktrees", format!("{}: {err}", file.display())),
    };
    if text.lines().any(|existing| existing.trim() == line) {
        return;
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&line);
    text.push('\n');
    if let Err(err) = fs::create_dir_all(&folder).and_then(|()| fs::write(&file, text)) {
        host::log::warn("worktrees", format!("{}: {err}", file.display()));
    }
}

/// Copies the files and folders `wanted` names from `from` into `to`. A name
/// is a path inside the project; its last part may hold a `*`. One that
/// isn't there is passed over, and nothing already in `to` is replaced.
/// Returns what couldn't be copied, with why.
pub fn copy_files(from: &Path, to: &Path, wanted: &[String]) -> Vec<String> {
    let mut problems = Vec::new();
    for name in wanted.iter().map(|name| name.trim()) {
        let below = Path::new(name);
        let inside = below
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
        if name.is_empty() {
            continue;
        }
        if !inside || below.components().any(|part| part.as_os_str() == ".git") {
            problems.push(format!("{name}: only files of the project can be copied"));
            continue;
        }
        for file in matching(from, below) {
            let copied = copy_all(&from.join(&file), &to.join(&file));
            if let Err(err) = copied {
                problems.push(format!("{}: {err}", file.display()));
            }
        }
    }
    problems
}

/// The paths below `root` that `below` names, its last part read as a
/// pattern.
fn matching(root: &Path, below: &Path) -> Vec<PathBuf> {
    let pattern = below
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !pattern.contains('*') {
        return vec![below.to_path_buf()];
    }
    let folder = below.parent().unwrap_or(Path::new(""));
    let mut found: Vec<PathBuf> = fs::read_dir(root.join(folder))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .filter(|name| name != ".git" && fits(&name.to_string_lossy(), &pattern))
        .map(|name| folder.join(name))
        .collect();
    found.sort();
    found
}

/// `name` fits `pattern`, in which `*` stands for anything.
fn fits(name: &str, pattern: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else {
        return name == pattern;
    };
    let Some(name) = name.strip_prefix(start) else {
        return false;
    };
    (0..=name.len())
        .filter(|at| name.is_char_boundary(*at))
        .any(|at| fits(&name[at..], rest))
}

fn copy_all(from: &Path, to: &Path) -> io::Result<()> {
    let kind = match fs::symlink_metadata(from) {
        Ok(found) => found.file_type(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if kind.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_all(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    // A link could lead anywhere, out of the project too.
    if !kind.is_file() || to.exists() {
        return Ok(());
    }
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::copy(from, to).map(drop)
}

/// The folders of the repo that `folder` is a linked worktree of, its main
/// one first. Empty for anything else, a folder inside a worktree included.
pub fn folders_of_worktree(folder: &Path) -> Vec<PathBuf> {
    if !folder.join(".git").is_file() {
        return Vec::new();
    }
    let Ok(Some(info)) = open(folder) else {
        return Vec::new();
    };
    if info.kind != RepoKind::Linked {
        return Vec::new();
    }
    read_worktrees(&info)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|worktree| worktree.path)
        .collect()
}

/// How the worktree at `folder` stands, against the branch it was made from.
///
/// # Errors
///
/// Git's own words.
pub fn worktree_state(folder: &Path, base: Option<&str>) -> Result<WorktreeState, GitError> {
    let status = run_git(folder, &["status", "--porcelain=v1", "-z"], None)?;
    let count = |args: &[&str]| {
        run_git(folder, args, None).map(|out| out.trim().parse::<usize>().unwrap_or(0))
    };
    let base = base.map(|base| format!("refs/heads/{base}"));
    let mut args = vec!["rev-list", "--count", "HEAD", "--not", "--remotes"];
    let without_base = args.clone();
    args.extend(base.as_deref());
    // The base branch may be gone; the remotes still count.
    let own_commits = count(&args).or_else(|_| count(&without_base)).unwrap_or(0);
    Ok(WorktreeState {
        branch: open(folder)?.and_then(|info| info.head.branch().map(str::to_owned)),
        changed: entries(&status).count(),
        own_commits,
    })
}

/// What deleting the worktree at `folder` would lose. Its branch and the
/// commits on it stay in the repo, so they aren't named.
///
/// # Errors
///
/// Git's own words.
pub fn worktree_at_stake(folder: &Path) -> Result<AtStake, GitError> {
    if is_leftover(folder) {
        return Ok(AtStake {
            left: left_in(folder),
            ..AtStake::default()
        });
    }
    let status = run_git(
        folder,
        &["status", "--porcelain=v1", "-z", "--ignored"],
        None,
    )?;
    let mut at_stake = AtStake::default();
    for (state, path) in entries(&status) {
        if state == "!!" {
            at_stake.ignored.push(path.to_owned());
        } else {
            at_stake.changed.push(path.to_owned());
        }
    }
    at_stake.loose_commits = run_git(
        folder,
        &[
            "rev-list",
            "--count",
            "HEAD",
            "--not",
            "--branches",
            "--tags",
            "--remotes",
        ],
        None,
    )
    .ok()
    .and_then(|out| out.trim().parse().ok())
    .unwrap_or(0);
    Ok(at_stake)
}

/// The entries of `git status --porcelain=v1 -z`: two letters and a path. A
/// rename has the old path as an entry of its own after it, left out here.
fn entries(status: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut parts = status.split('\0');
    std::iter::from_fn(move || {
        let entry = parts.next().filter(|entry| entry.len() > 3)?;
        let (state, path) = (entry.get(..2)?, entry.get(3..)?);
        if state.contains(['R', 'C']) {
            parts.next();
        }
        Some((state, path))
    })
}

/// Whether `folder` was a worktree and Git has let go of it, while something
/// is still there. Git deletes a worktree file by file and forgets it even if
/// the folder can't go, because a program sits in it.
pub fn is_leftover(folder: &Path) -> bool {
    if !folder.is_dir() {
        return false;
    }
    let dot_git = folder.join(".git");
    match fs::read_to_string(&dot_git) {
        // It names Git's folder about the worktree, which is gone.
        Ok(text) => text
            .trim()
            .strip_prefix("gitdir:")
            .is_some_and(|git_dir| !folder.join(git_dir.trim()).exists()),
        // A repo of its own has a folder there, which is no file to read.
        Err(err) => err.kind() == io::ErrorKind::NotFound && !dot_git.exists(),
    }
}

/// The files still in the folder at `folder`, by their path inside it. Of a
/// folder with very many, the first ones and a line for the rest.
fn left_in(folder: &Path) -> Vec<String> {
    const MOST: usize = 2_000;
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(dir) = folders.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
                continue;
            }
            let inside = path.strip_prefix(folder).unwrap_or(&path);
            if inside == Path::new(".git") {
                continue;
            }
            if found.len() == MOST {
                found.push("more files".to_owned());
                return found;
            }
            found.push(inside.to_string_lossy().replace('\\', "/"));
        }
    }
    found.sort();
    found
}

/// How much disk `folder` takes, not following links. `None` if `stop` was
/// set before it was known.
pub fn folder_size(folder: &Path, stop: &AtomicBool) -> Option<u64> {
    let mut size = 0;
    let mut folders = vec![folder.to_path_buf()];
    while let Some(dir) = folders.pop() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            match entry.metadata() {
                Ok(found) if found.is_dir() => folders.push(entry.path()),
                Ok(found) if found.is_file() => size += found.len(),
                _ => {}
            }
        }
    }
    Some(size)
}

/// Why a worktree wasn't removed.
#[derive(Debug, thiserror::Error)]
pub enum NotRemoved {
    /// A program has the folder open. Nothing was deleted.
    #[error("{}", in_use(.0))]
    InUse(Vec<host::holders::Holder>),
    /// Git's own words, or the system's.
    #[error(transparent)]
    Git(#[from] GitError),
}

/// What to say of `holders`, which have a folder open.
fn in_use(holders: &[host::holders::Holder]) -> String {
    match host::holders::names(holders) {
        Some(names) => format!("{names} is still using the folder, so nothing was deleted."),
        None => "A program is still using the folder, so nothing was deleted.".to_owned(),
    }
}

/// Removes the worktree at `folder` from the repo at `main` and deletes the
/// folder, with everything in it. Its branch stays. If it is `ours`, what is
/// left of one Git has forgotten ([`is_leftover`]) goes too: nothing else says
/// that such a folder ever was a worktree.
///
/// Git deletes file by file, so a program still using the folder leaves half
/// of it behind. Here the folder is moved aside first, which on Windows fails
/// with nothing lost if anything in it is in use. Elsewhere it never fails, so
/// there it is asked first who uses it.
///
/// # Errors
///
/// The folder is in use, or git's own words (it is locked, say). Everything
/// is still there then.
pub fn remove_worktree(main: &Path, folder: &Path, ours: bool) -> Result<(), NotRemoved> {
    let _alone = REMOVAL.lock();
    let failed = |message: String| GitError::Command {
        command: "git worktree remove".to_owned(),
        message,
    };
    let text = folder.to_string_lossy();
    let forget = || run_git(main, &["worktree", "remove", "--force", &text], None);
    if !folder.exists() {
        return Ok(forget().map(drop)?);
    }
    let leftover = ours && is_leftover(folder);
    // The main worktree and an unrelated repo have a `.git` folder instead.
    if !leftover && folders_of_worktree(folder).is_empty() {
        return Err(failed(format!(
            "{} isn't a worktree openAE can remove.",
            folder.display()
        ))
        .into());
    }
    let (Some(home), Some(name)) = (folder.parent(), folder.file_name()) else {
        return Err(failed(format!("{} can't be removed.", folder.display())).into());
    };
    let aside = home.join(format!(
        "{REMOVING}{}-{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    if !cfg!(windows) {
        let holders = holders_that_stay(folder);
        if !holders.is_empty() {
            return Err(NotRemoved::InUse(holders));
        }
    }
    // What a program that just ended had open is let go of a moment later.
    if let Err(err) = with_patience(|| fs::rename(folder, &aside)) {
        host::log::warn("worktrees", format!("{}: {err}", folder.display()));
        return Err(NotRemoved::InUse(host::holders::of_folder(folder)));
    }
    match forget() {
        Err(err) if !leftover => {
            if let Err(back) = fs::rename(&aside, folder) {
                return Err(failed(format!(
                    "{err}\nThe folder's files are now in {} ({back}).",
                    aside.display()
                ))
                .into());
            }
            return Err(err.into());
        }
        // Git had forgotten a leftover already.
        _ => {}
    }
    sweep(home, &aside);
    // The project's folder and the one around it, each only if it is empty.
    if let Some(root) = root_of_worktree(folder) {
        let _ = fs::remove_dir(home).and_then(|()| fs::remove_dir(root));
    }
    Ok(())
}

/// Deletes `aside`, and what an earlier removal couldn't delete in `home`.
fn sweep(home: &Path, aside: &Path) {
    let left = fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(REMOVING))
        .map(|entry| entry.path());
    for folder in left {
        let delete = || fs::remove_dir_all(&folder);
        let deleted = if folder == aside {
            with_patience(delete)
        } else {
            delete()
        };
        if let Err(err) = deleted {
            host::log::warn("worktrees", format!("{}: {err}", folder.display()));
        }
    }
}

/// Who uses `folder`, and still does a moment later: what openAE ran there
/// may only just be ending.
fn holders_that_stay(folder: &Path) -> Vec<host::holders::Holder> {
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        let holders = host::holders::of_folder(folder);
        if holders.is_empty() || Instant::now() >= until {
            return holders;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Tries `work` a few times over two seconds.
fn with_patience(mut work: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..8 {
        if work().is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    work()
}

/// The git data shared by the worktrees of the repo whose top is `dir`,
/// read from `.git` alone.
pub(crate) fn common_dir_of(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        return dot_git.canonicalize().ok();
    }
    let text = fs::read_to_string(&dot_git).ok()?;
    let git_dir = clean(&dir.join(text.trim().strip_prefix("gitdir:")?.trim()));
    let list = git_dir.parent()?;
    // A submodule's lies under `modules` and is a repo of its own.
    (list.file_name()? == "worktrees")
        .then(|| list.parent()?.canonicalize().ok())
        .flatten()
}
