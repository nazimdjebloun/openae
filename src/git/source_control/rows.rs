//! The panel's rows, built from the store's status: groups in a fixed order,
//! each file's mark and label, then the stashes and the tags.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use git::git_status::FileStatus;
use git::{
    Change, CommitId, Conflict, FileEntry, Head, LfsStatus, LineCount, LineCounts, Stash,
    Submodule, Tag, WorktreeEntry, WorktreeStatus,
};
use gpui_kit::SharedString;

use crate::git::diff_panel::DiffSource;
use crate::when::ago;

/// A group of rows, in the order the panel shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Conflicts,
    Staged,
    Changes,
    Untracked,
    Submodules,
    Lfs,
    Stashes,
    Tags,
    Worktrees,
}

impl Group {
    const ALL: [Group; 9] = [
        Group::Conflicts,
        Group::Staged,
        Group::Changes,
        Group::Untracked,
        Group::Submodules,
        Group::Lfs,
        Group::Stashes,
        Group::Tags,
        Group::Worktrees,
    ];

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Conflicts => "Conflicts",
            Self::Staged => "Staged",
            Self::Changes => "Changes",
            Self::Untracked => "Untracked",
            Self::Submodules => "Submodules",
            Self::Lfs => "LFS files",
            Self::Stashes => "Stashes",
            Self::Tags => "Tags",
            Self::Worktrees => "Worktrees",
        }
    }

    /// The tab of the panel the group shows on.
    pub fn view(self) -> View {
        match self {
            Self::Conflicts | Self::Staged | Self::Changes | Self::Untracked => View::Changes,
            Self::Stashes => View::Stashes,
            Self::Submodules | Self::Lfs | Self::Tags | Self::Worktrees => View::Repo,
        }
    }

    /// The words an accessibility label and tooltip add after the status.
    fn layer(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Changes => "not staged",
            _ => "",
        }
    }

    /// The diff a click opens; `None` opens the file itself.
    pub(super) fn diff_source(self) -> Option<DiffSource> {
        match self {
            Self::Staged => Some(DiffSource::Staged),
            Self::Changes | Self::Untracked => Some(DiffSource::Unstaged),
            _ => None,
        }
    }
}

/// The panel's tabs: the working tree's changes, the stashes, and the rest
/// of the repo (tags, worktrees, submodules, LFS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum View {
    #[default]
    Changes,
    Stashes,
    Repo,
}

impl View {
    pub const ALL: [View; 3] = [View::Changes, View::Stashes, View::Repo];

    pub fn label(self) -> &'static str {
        match self {
            View::Changes => "Changes",
            View::Stashes => "Stashes",
            View::Repo => "Repo",
        }
    }
}

/// One row of the list.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Header {
        group: Group,
        count: usize,
        collapsed: bool,
    },
    File(FileRow),
    Stash(StashRow),
    Tag(TagRow),
    Worktree(WorktreeRow),
    Submodule(SubmoduleRow),
    Lfs(LfsStatus),
}

impl Row {
    /// What a row is, stable across rebuilds, to keep the selection on it.
    pub(super) fn key(&self) -> RowKey {
        match self {
            Row::Header { group, .. } => RowKey::Header(*group),
            Row::File(file) => RowKey::File(file.group, file.path.clone()),
            Row::Stash(stash) => RowKey::Stash(stash.commit),
            Row::Tag(tag) => RowKey::Tag(tag.name.to_string()),
            Row::Worktree(worktree) => RowKey::Worktree(worktree.name.to_string()),
            Row::Submodule(module) => RowKey::Submodule(module.path.clone()),
            Row::Lfs(_) => RowKey::Lfs,
        }
    }

    /// The name assistive technology reads for the row.
    pub(super) fn label(&self) -> SharedString {
        match self {
            Row::Header {
                group,
                count,
                collapsed,
            } => {
                let state = if *collapsed { "collapsed" } else { "expanded" };
                format!("{}, {count}, {state}", group.title()).into()
            }
            Row::File(file) => format!("{}, {}", file.repo_path, file.status_text).into(),
            Row::Stash(stash) => format!("Stash {}, {}", stash.message, stash.ago).into(),
            Row::Tag(tag) => format!("Tag {}, {}", tag.name, tag.detail).into(),
            Row::Worktree(worktree) => {
                format!("Worktree {}, {}", worktree.name, worktree.detail).into()
            }
            Row::Submodule(module) => {
                format!("Submodule {}, {}", module.path, module.detail).into()
            }
            Row::Lfs(lfs) => lfs_text(lfs).into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum RowKey {
    Header(Group),
    File(Group, PathBuf),
    Stash(CommitId),
    Tag(String),
    Worktree(String),
    Submodule(String),
    Lfs,
}

/// A submodule.
#[derive(Debug, Clone, PartialEq)]
pub struct SubmoduleRow {
    /// Its folder, repo-relative with `/`.
    pub path: String,
    /// Its folder's name.
    pub name: SharedString,
    /// Its state in words: `not cloned`, `out of date (abc1234 → def5678)`.
    pub detail: SharedString,
    /// Updating would change it: not cloned, or not at the recorded commit.
    pub needs_update: bool,
}

/// The LFS row's words: `12 files, 3 not downloaded`.
pub(super) fn lfs_text(lfs: &LfsStatus) -> String {
    if !lfs.installed {
        return "Git LFS isn't installed: its files are pointers".to_owned();
    }
    let files = match lfs.files {
        1 => "1 file".to_owned(),
        n => format!("{n} files"),
    };
    match lfs.missing {
        0 => format!("{files}, all downloaded"),
        n => format!("{files}, {n} not downloaded"),
    }
}

fn submodule_row(module: &Submodule) -> Row {
    let name = module
        .path
        .rsplit('/')
        .next()
        .unwrap_or(module.path.as_str())
        .to_owned();
    let short = |id: Option<CommitId>| id.map(|id| id.short()).unwrap_or_else(|| "?".into());
    let (detail, needs_update) = if !module.initialized {
        ("not cloned".to_owned(), true)
    } else if module.is_out_of_date() {
        (
            format!(
                "out of date ({} → {})",
                short(module.checked_out),
                short(module.recorded)
            ),
            true,
        )
    } else {
        (format!("at {}", short(module.checked_out)), false)
    };
    Row::Submodule(SubmoduleRow {
        path: module.path.clone(),
        name: name.into(),
        detail: detail.into(),
        needs_update,
    })
}

/// A changed file in one group.
#[derive(Debug, Clone, PartialEq)]
pub struct FileRow {
    pub group: Group,
    /// On disk, spelled the way the open folder spells it.
    pub path: PathBuf,
    /// Relative to the repo top, with `/`.
    pub repo_path: String,
    pub name: SharedString,
    /// The folder it is in (repo-relative), or for a rename where it came
    /// from: see [`renamed_from`].
    pub detail: SharedString,
    /// Where a staged rename came from, on disk.
    pub original: Option<PathBuf>,
    /// The same, relative to the repo top.
    pub repo_original: Option<String>,
    pub letter: char,
    /// The tree color the letter takes.
    pub color: FileStatus,
    /// The status in words: `Modified, staged`.
    pub status_text: SharedString,
    /// In the Conflicts group, what kind of conflict it is.
    pub conflict: Option<Conflict>,
    /// Lines added and removed in this group's layer, once counted.
    pub lines: Option<LineCount>,
}

/// `↳ old`: where a renamed file in `folder` came from. Only the old name
/// when it stayed in its folder, so a narrow card can still show it.
pub(crate) fn renamed_from(original: &str, folder: &str) -> String {
    let (parent, name) = original.rsplit_once('/').unwrap_or(("", original));
    let shown = if parent == folder { name } else { original };
    format!("↳ {shown}")
}

/// A stash entry.
#[derive(Debug, Clone, PartialEq)]
pub struct StashRow {
    pub commit: CommitId,
    pub message: SharedString,
    /// How long ago it was made: `3 days ago`.
    pub ago: SharedString,
}

/// A tag.
#[derive(Debug, Clone, PartialEq)]
pub struct TagRow {
    pub name: SharedString,
    /// The commit it ends at; `None` for a tag on a tree or blob.
    pub commit: Option<CommitId>,
    /// Annotated (it has a message and tagger), not lightweight.
    pub annotated: bool,
    /// The short commit, and an annotated tag's first message line.
    pub detail: SharedString,
}

/// A worktree of the repo.
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeRow {
    /// Its folder; `None` for a bare repo's main worktree.
    pub path: Option<PathBuf>,
    /// The folder's name.
    pub name: SharedString,
    /// Its branch (or where it is detached), then what else is true of it:
    /// `feature/login · locked`.
    pub detail: SharedString,
    pub is_main: bool,
    /// The one open in this window.
    pub is_current: bool,
    pub locked: bool,
    /// Its folder is gone.
    pub prunable: bool,
    /// openAE made it, and so may delete it.
    pub ours: bool,
}

/// What the panel shows besides the status, stashes, tags and worktrees.
#[derive(Debug, Clone, Copy, Default)]
pub struct Outside<'a> {
    pub submodules: &'a [Submodule],
    pub lfs: Option<LfsStatus>,
    /// Lines added and removed per file, once counted.
    pub counts: Option<&'a LineCounts>,
}

/// The rows for `status`, `stashes`, `tags` and `worktrees`, groups in order, empty groups left
/// out, collapsed groups showing only their header. `base` is the repo top
/// as the open folder spells it; `now` is in Unix seconds.
#[allow(clippy::too_many_arguments)]
pub fn rows(
    status: &WorktreeStatus,
    stashes: &[Stash],
    tags: &[Tag],
    worktrees: &[WorktreeEntry],
    outside: Outside<'_>,
    base: &Path,
    collapsed: &HashSet<Group>,
    now: i64,
) -> Vec<Row> {
    // One pass over the status, each file dropped into every group it
    // belongs to, rather than one pass per group.
    let mut members: [Vec<Row>; Group::ALL.len()] = Default::default();
    for entry in &status.files {
        for (group, rows) in Group::ALL.iter().zip(members.iter_mut()) {
            if let Some(row) = file_row(entry, *group, base, outside.counts) {
                rows.push(Row::File(row));
            }
        }
    }
    members[4] = outside.submodules.iter().map(submodule_row).collect();
    members[5] = outside.lfs.map(Row::Lfs).into_iter().collect();
    // One worktree (the usual) is no list worth showing.
    if worktrees.len() > 1 {
        members[Group::ALL.len() - 1] = worktrees.iter().map(worktree_row).collect();
    }
    members[Group::ALL.len() - 2] = tags
        .iter()
        .map(|tag| {
            let short = tag.commit.map(|commit| commit.short()).unwrap_or_default();
            let message = tag
                .annotation
                .as_ref()
                .and_then(|annotation| annotation.message.lines().next())
                .unwrap_or_default();
            let detail = if message.is_empty() {
                short
            } else {
                format!("{short} {message}")
            };
            Row::Tag(TagRow {
                name: tag.name.clone().into(),
                commit: tag.commit,
                annotated: tag.annotation.is_some(),
                detail: detail.into(),
            })
        })
        .collect();
    members[Group::ALL.len() - 3] = stashes
        .iter()
        .map(|stash| {
            Row::Stash(StashRow {
                commit: stash.commit,
                message: stash_title(&stash.message).to_owned().into(),
                ago: ago(now - stash.created.seconds).into(),
            })
        })
        .collect();
    let mut rows = Vec::with_capacity(members.iter().map(|group| group.len() + 1).sum());
    for (group, members) in Group::ALL.into_iter().zip(members) {
        if members.is_empty() {
            continue;
        }
        let is_collapsed = collapsed.contains(&group);
        rows.push(Row::Header {
            group,
            count: members.len(),
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            rows.extend(members);
        }
    }
    rows
}

fn worktree_row(worktree: &WorktreeEntry) -> Row {
    let name = worktree
        .path
        .as_ref()
        .and_then(|path| path.file_name())
        .map_or_else(
            || "(bare)".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
    let mut detail = match &worktree.head {
        Some(Head::Branch { name, .. }) | Some(Head::Unborn { name }) => name.clone(),
        Some(Head::Detached { commit }) => format!("detached at {}", commit.short()),
        None => "unreadable".to_owned(),
    };
    for (on, word) in [
        (worktree.is_current, "open here"),
        (worktree.is_main, "main worktree"),
        (worktree.locked.is_some(), "locked"),
        (worktree.prunable, "folder missing"),
    ] {
        if on {
            detail.push_str(" · ");
            detail.push_str(word);
        }
    }
    Row::Worktree(WorktreeRow {
        path: worktree.path.clone(),
        name: name.into(),
        detail: detail.into(),
        is_main: worktree.is_main,
        is_current: worktree.is_current,
        locked: worktree.locked.is_some(),
        prunable: worktree.prunable,
        ours: worktree.made,
    })
}

/// A stash's message without the `On main: ` git puts first (it would
/// leave a narrow panel showing only that). `WIP on main: abc1234 …`, git's
/// message when none was given, keeps the commit it was made on.
fn stash_title(message: &str) -> &str {
    match message.split_once(": ") {
        Some((prefix, rest)) if prefix.starts_with("On ") && !rest.is_empty() => rest,
        Some((prefix, rest)) if prefix.starts_with("WIP on ") && !rest.is_empty() => rest,
        _ => message,
    }
}

/// `entry`'s row in `group`, if it belongs there.
pub(super) fn file_row(
    entry: &FileEntry,
    group: Group,
    base: &Path,
    counts: Option<&LineCounts>,
) -> Option<FileRow> {
    let (letter, color, word) = match group {
        Group::Conflicts => {
            let conflict = entry.conflict?;
            ('!', FileStatus::Conflicted, conflict_text(conflict))
        }
        Group::Staged => change_mark(entry.staged?),
        Group::Changes => change_mark(entry.unstaged?),
        Group::Untracked if entry.untracked => ('U', FileStatus::Untracked, "Untracked"),
        _ => return None,
    };
    let (parent, name) = match entry.path.rsplit_once('/') {
        Some((parent, name)) => (parent, name),
        None => ("", entry.path.as_str()),
    };
    let detail = match (&entry.original_path, group) {
        (Some(original), Group::Staged) => renamed_from(original, parent),
        _ => parent.to_owned(),
    };
    let status_text = match group.layer() {
        "" => word.to_owned(),
        layer => format!("{word}, {layer}"),
    };
    Some(FileRow {
        group,
        path: entry.path_in(base),
        repo_path: entry.path.clone(),
        name: name.to_owned().into(),
        detail: detail.into(),
        original: match group {
            Group::Staged => entry.original_path.as_ref().map(|original| {
                let mut path = base.to_path_buf();
                path.extend(original.split('/'));
                path
            }),
            _ => None,
        },
        repo_original: match group {
            Group::Staged => entry.original_path.clone(),
            _ => None,
        },
        letter,
        color,
        status_text: status_text.into(),
        conflict: match group {
            Group::Conflicts => entry.conflict,
            _ => None,
        },
        lines: counts.and_then(|counts| {
            let layer = match group {
                Group::Staged => &counts.staged,
                Group::Changes => &counts.unstaged,
                Group::Untracked => &counts.untracked,
                _ => return None,
            };
            layer.get(&entry.path).copied()
        }),
    })
}

/// The rows of `rows` that show on `view`. Views with one group drop its
/// header: the tab already names it.
pub fn in_view(rows: Vec<Row>, view: View) -> Vec<Row> {
    let mut current = None;
    let single = view == View::Stashes;
    rows.into_iter()
        .filter(|row| {
            if let Row::Header { group, .. } = row {
                current = Some(group.view());
                return group.view() == view && !single;
            }
            current == Some(view)
        })
        .collect()
}

pub(super) fn change_mark(change: Change) -> (char, FileStatus, &'static str) {
    match change {
        Change::Added => ('A', FileStatus::Added, "Added"),
        Change::Modified => ('M', FileStatus::Modified, "Modified"),
        Change::Deleted => ('D', FileStatus::Deleted, "Deleted"),
        Change::Renamed => ('R', FileStatus::Renamed, "Renamed"),
        Change::Copied => ('C', FileStatus::Renamed, "Copied"),
        Change::TypeChanged => ('T', FileStatus::Modified, "Type changed"),
    }
}

pub(super) fn conflict_text(conflict: Conflict) -> &'static str {
    match conflict {
        Conflict::BothModified => "Conflict: both modified",
        Conflict::BothAdded => "Conflict: both added",
        Conflict::BothDeleted => "Conflict: both deleted",
        Conflict::AddedByUs => "Conflict: added by us",
        Conflict::AddedByThem => "Conflict: added by them",
        Conflict::DeletedByUs => "Conflict: deleted by us",
        Conflict::DeletedByThem => "Conflict: deleted by them",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;

    use git::{Change, Conflict, FileEntry, WorktreeStatus};
    use gpui_kit::SharedString;

    use super::{Group, Row, rows};

    fn entry(path: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            ..FileEntry::default()
        }
    }

    #[test]
    fn groups_come_in_order_and_skip_empty_ones() {
        let status = WorktreeStatus {
            files: vec![
                FileEntry {
                    staged: Some(Change::Modified),
                    unstaged: Some(Change::Modified),
                    ..entry("both.txt")
                },
                FileEntry {
                    untracked: true,
                    ..entry("src/new.rs")
                },
                FileEntry {
                    staged: Some(Change::Renamed),
                    original_path: Some("old.txt".into()),
                    ..entry("moved.txt")
                },
            ],
        };
        let base = Path::new("/repo");
        let rows = rows(
            &status,
            &[],
            &[],
            &[],
            Default::default(),
            base,
            &HashSet::new(),
            0,
        );
        let summary: Vec<String> = rows
            .iter()
            .map(|row| match row {
                Row::Header { group, count, .. } => format!("# {} {count}", group.title()),
                Row::File(file) => format!("{} {} [{}]", file.letter, file.repo_path, file.detail),
                Row::Stash(stash) => format!("stash {}", stash.message),
                Row::Tag(tag) => format!("tag {}", tag.name),
                Row::Worktree(worktree) => format!("worktree {}", worktree.name),
                Row::Submodule(module) => format!("submodule {}", module.path),
                Row::Lfs(_) => "lfs".to_owned(),
            })
            .collect();
        assert_eq!(
            summary,
            [
                "# Staged 2",
                "M both.txt []",
                "R moved.txt [↳ old.txt]",
                "# Changes 1",
                "M both.txt []",
                "# Untracked 1",
                "U src/new.rs [src]",
            ]
        );
        let Row::File(file) = &rows[6] else {
            panic!("a file row");
        };
        assert_eq!(file.path, base.join("src").join("new.rs"));

        let collapsed = HashSet::from([Group::Staged]);
        let rows = super::rows(
            &status,
            &[],
            &[],
            &[],
            Default::default(),
            base,
            &collapsed,
            0,
        );
        assert_eq!(rows.len(), 5, "the staged group keeps only its header");
        assert_eq!(
            rows[0],
            Row::Header {
                group: Group::Staged,
                count: 2,
                collapsed: true
            }
        );
    }

    #[test]
    fn labels_spell_the_status_out() {
        let status = WorktreeStatus {
            files: vec![
                FileEntry {
                    unstaged: Some(Change::Deleted),
                    ..entry("gone.txt")
                },
                FileEntry {
                    conflict: Some(Conflict::BothModified),
                    ..entry("c.txt")
                },
            ],
        };
        let rows = rows(
            &status,
            &[],
            &[],
            &[],
            Default::default(),
            Path::new("/r"),
            &HashSet::new(),
            0,
        );
        let labels: Vec<SharedString> = rows.iter().map(Row::label).collect();
        assert_eq!(
            labels,
            [
                "Conflicts, 1, expanded",
                "c.txt, Conflict: both modified",
                "Changes, 1, expanded",
                "gone.txt, Deleted, not staged",
            ]
        );
    }
}
