//! What a diff tab compares (its source and target) and how it is shown.

use std::path::PathBuf;

use git::{CommitId, FileVersion, LinesAction};
use gpui_kit::SharedString;

/// How a diff tab lays the diff out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiffPrefs {
    /// Both whole files side by side, rather than one folded column.
    pub side_by_side: bool,
    /// Long lines wrap, rather than scroll sideways.
    pub wrap: bool,
}

/// Which two versions of a file a diff tab compares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiffSource {
    /// `HEAD` against the file on disk: everything not yet committed.
    #[default]
    Head,
    /// `HEAD` against the index: what the next commit takes.
    Staged,
    /// The index against the file on disk: what is not staged yet.
    Unstaged,
    /// What one commit changed: its first parent (`None` for a root commit)
    /// against the commit.
    Commit {
        id: CommitId,
        parent: Option<CommitId>,
    },
    /// One commit against another.
    Compare { from: CommitId, to: CommitId },
}

impl DiffSource {
    /// The old and new sides, as the toolbar names them.
    pub fn sides(self) -> (SharedString, SharedString) {
        let (old, new): (String, String) = match self {
            Self::Head => ("HEAD".into(), "Working tree".into()),
            Self::Staged => ("HEAD".into(), "Index".into()),
            Self::Unstaged => ("Index".into(), "Working tree".into()),
            Self::Commit { id, parent } => (
                parent.map_or_else(|| "Nothing".into(), |parent| parent.short()),
                id.short(),
            ),
            Self::Compare { from, to } => (from.short(), to.short()),
        };
        (old.into(), new.into())
    }

    /// The source as a saved layout keeps it, beside the path. Never change
    /// these names. `HEAD` writes nothing, so v1 layouts and new ones agree.
    pub(super) fn save(self, info: &mut serde_json::Map<String, serde_json::Value>) {
        let key = match self {
            Self::Head => return,
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
            Self::Commit { id, parent } => {
                info.insert("commit".into(), id.hex().into());
                if let Some(parent) = parent {
                    info.insert("parent".into(), parent.hex().into());
                }
                "commit"
            }
            Self::Compare { from, to } => {
                info.insert("from".into(), from.hex().into());
                info.insert("to".into(), to.hex().into());
                "compare"
            }
        };
        info.insert("source".into(), key.into());
    }

    /// The source a saved layout names; anything else (and v1 layouts, which
    /// name none) is [`Self::Head`].
    pub fn from_saved(info: &serde_json::Value) -> Self {
        let id = |key: &str| info.get(key)?.as_str().and_then(CommitId::from_hex);
        match info.get("source").and_then(serde_json::Value::as_str) {
            Some("staged") => Self::Staged,
            Some("unstaged") => Self::Unstaged,
            Some("commit") => match id("commit") {
                Some(commit) => Self::Commit {
                    id: commit,
                    parent: id("parent"),
                },
                None => Self::Head,
            },
            Some("compare") => match (id("from"), id("to")) {
                (Some(from), Some(to)) => Self::Compare { from, to },
                _ => Self::Head,
            },
            _ => Self::Head,
        }
    }

    /// The word after the file's name in its tab.
    pub(super) fn tab_word(self) -> String {
        match self {
            Self::Head => "Diff".into(),
            Self::Staged => "Staged".into(),
            Self::Unstaged => "Unstaged".into(),
            Self::Commit { id, .. } => id.short(),
            Self::Compare { from, to } => format!("{}..{}", from.short(), to.short()),
        }
    }

    /// The git version on the old side; `None` when there is none (a root
    /// commit's parent).
    pub(crate) fn old_version(self) -> Option<FileVersion> {
        match self {
            Self::Head | Self::Staged => Some(FileVersion::Head),
            Self::Unstaged => Some(FileVersion::Index),
            Self::Commit { parent, .. } => parent.map(FileVersion::Commit),
            Self::Compare { from, .. } => Some(FileVersion::Commit(from)),
        }
    }

    /// The git version on the new side, or `None` when it is the file on
    /// disk.
    pub(crate) fn new_version(self) -> Option<FileVersion> {
        match self {
            Self::Head | Self::Unstaged => None,
            Self::Staged => Some(FileVersion::Index),
            Self::Commit { id, .. } => Some(FileVersion::Commit(id)),
            Self::Compare { to, .. } => Some(FileVersion::Commit(to)),
        }
    }

    /// What picked lines can do here: stage or discard what isn't staged,
    /// unstage what is. Nothing for the other sources.
    pub(super) fn line_actions(self) -> &'static [LinesAction] {
        match self {
            Self::Unstaged => &[LinesAction::Stage, LinesAction::Discard],
            Self::Staged => &[LinesAction::Unstage],
            Self::Head | Self::Commit { .. } | Self::Compare { .. } => &[],
        }
    }

    /// Both sides are commits, which never change.
    pub(super) fn is_fixed(self) -> bool {
        matches!(self, Self::Commit { .. } | Self::Compare { .. })
    }
}

/// What a diff tab shows: a file, from a source. A rename names its old
/// path too, which the old side is read from.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffTarget {
    pub path: PathBuf,
    pub old_path: Option<PathBuf>,
    pub source: DiffSource,
}

impl DiffTarget {
    pub fn new(path: impl Into<PathBuf>, source: DiffSource) -> Self {
        Self {
            path: path.into(),
            old_path: None,
            source,
        }
    }

    /// The same target, renamed from `old_path` (if given).
    pub fn renamed_from(mut self, old_path: Option<PathBuf>) -> Self {
        self.old_path = old_path;
        self
    }
}
