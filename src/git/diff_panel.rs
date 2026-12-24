//! A diff tab: one file between two of its versions ([`DiffSource`]),
//! inline or side by side, with or without word wrap. Inline folds unchanged
//! lines around each change; side by side shows both whole files, before on
//! the left and after on the right. A bar above the diff names the file and
//! the two versions, and holds the two toggles.
//!
//! It holds the file's document open, so it follows the file as it reloads,
//! and reads the git side again whenever git status changes (a commit moves
//! `HEAD`, a stage changes the index). The patch is built and parsed off the
//! UI thread; an unchanged patch leaves the view alone, and a changed one
//! keeps the line at the top of the view where it was.
//!
//! The staged and unstaged diffs of a changed file (not a new, deleted or
//! renamed one) pick lines: a gutter button beside each block of changes
//! stages it (unstages it, staged), and lines selected by their numbers can
//! be staged, unstaged or discarded from the bar. A bar under the diff steps
//! from change to change and does the same to the one on show.
//!
//! A picture has no lines: both versions of it are shown beside each other
//! instead. An SVG has both faces, and a button that turns between them.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crate::tab::{TabKind, TabPanel};
use files_core::documents::DocumentId;
use git::CommitId;
use git::diff::{PatchLine, patch_path};
use gpui_kit::AnyElement;
use gpui_kit::component::diff::{DiffEvent, DiffMode, DiffState};
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Task, Window,
};

use crate::editor::highlight::color_diff;
use crate::editor::preview::Kind;
use crate::files::documents::{DocumentEvent, Documents};
use crate::git::diff_panel::patch::GitText;
use crate::git::diff_panel::pictures::Pictures;
use crate::git::repo_store::{RepoChanged, RepoStore, WriteFinished};
use crate::tab::TabActivated;
use crate::ui::DiffChange;

mod source;
pub use source::{DiffPrefs, DiffSource, DiffTarget};

mod lines;
mod patch;
mod pictures;
mod view;

/// Unchanged lines kept around each change inline.
const INLINE_CONTEXT: usize = 3;

/// The commit `HEAD` is on, if the folder is in a repo with commits.
fn head_commit(repo: &Entity<RepoStore>, cx: &App) -> Option<CommitId> {
    repo.read(cx).info().and_then(|info| info.head.commit())
}

/// The user switched a toggle; new diff tabs start with these.
pub struct DiffPrefsChanged(pub DiffPrefs);

/// What the tab shows.
#[derive(Clone, Debug, PartialEq)]
enum Shown {
    Loading,
    /// Why there is no diff: the same notes a file tab shows.
    Note(SharedString),
    NoChanges,
    Diff,
    /// Both versions of a picture, or the only one.
    Pictures,
}

pub struct DiffPanel {
    document: DocumentId,
    source: DiffSource,
    documents: Entity<Documents>,
    repo: Entity<RepoStore>,
    path: PathBuf,
    /// The project root, which saved paths are relative to.
    root: PathBuf,
    /// Where a renamed file was: the old side is read from here.
    old_path: Option<PathBuf>,
    /// The path as patch headers spell it: relative to the project root.
    patch_path: String,
    /// The old side from git: `None` until read.
    old: Option<GitText>,
    /// The new side when it comes from git (the index or a commit): `None`
    /// until read. Other sources take it from the document.
    new: Option<GitText>,
    /// The patch on show, so an unchanged one isn't shown again.
    patch: Option<String>,
    /// The `HEAD` commit the git side was last read at. A HEAD-vs-disk diff
    /// reads nothing else from git, so a status change that left `HEAD`
    /// alone (some other file edited) doesn't read it again.
    read_at: Option<Option<CommitId>>,
    shown: Shown,
    /// It compares pictures rather than lines.
    pictured: bool,
    /// The pictures on show.
    pictures: Pictures,
    /// Lines added and removed in the patch on show.
    counts: Option<(usize, usize)>,
    /// The patch's lines by number, to pick lines from.
    lines: Arc<[PatchLine]>,
    /// The runs of changed lines, which the bar under the diff steps
    /// through.
    changes: Rc<[DiffChange]>,
    /// How many changes were staged or unstaged from that bar.
    taken: usize,
    /// Why the last lines this tab sent to git weren't taken.
    line_error: Option<SharedString>,
    /// The discard last asked about, for tests (which can't open dialogs).
    #[cfg(test)]
    asked: Option<SharedString>,
    /// Ask before discarding picked lines. Off discards at once.
    confirm_discard: bool,
    prefs: DiffPrefs,
    state: Entity<DiffState>,
    /// Held by the panel's root. Focusing it passes focus on to the diff.
    focus: FocusHandle,
    /// The newest git read and patch build. Replacing one drops the older.
    git_read: Option<Task<()>>,
    patch_build: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl DiffPanel {
    /// A diff tab for `document` from `source`; the caller has already
    /// opened the document for it.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        document: DocumentId,
        source: DiffSource,
        old_path: Option<PathBuf>,
        documents: Entity<Documents>,
        repo: &Entity<RepoStore>,
        root: &Path,
        prefs: DiffPrefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let path = documents
            .read(cx)
            .document(document)
            .map(|document| document.path().to_path_buf())
            .unwrap_or_default();
        let state = cx.new(|cx| {
            let (mode, context) = layout(prefs);
            color_diff(DiffState::new([], cx), cx)
                .with_mode(mode)
                .with_context_lines(context)
        });
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.subscribe(&documents, move |this, _, event, cx| {
                if matches!(event, DocumentEvent::Changed(changed) if *changed == document) {
                    this.rebuild(cx);
                }
                if this.pictured
                    && this.source.new_version().is_none()
                    && event.on_disk(|file| file == this.path)
                {
                    this.read_git(cx);
                }
            }),
            cx.subscribe(repo, |this, repo, changed: &RepoChanged, cx| {
                if !changed.status || this.source.is_fixed() {
                    return;
                }
                let head = head_commit(&repo, cx);
                if this.source == DiffSource::Head && this.read_at == Some(head) {
                    return;
                }
                this.read_at = Some(head);
                this.read_git(cx);
            }),
            cx.subscribe(repo, |this, _, finished: &WriteFinished, cx| {
                this.write_finished(finished, cx);
            }),
            cx.subscribe(&state, |this, _, event: &DiffEvent, cx| {
                // The bar's line buttons follow the selection.
                if matches!(event, DiffEvent::SelectionChanged(_)) && this.can_pick_lines() {
                    cx.notify();
                }
            }),
            cx.on_focus(&focus, window, |this, window, cx| {
                if this.shown == Shown::Diff && !this.pictured {
                    let inner = this.state.focus_handle(cx);
                    window.focus(&inner, cx);
                }
            }),
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
        ];
        let mut this = Self {
            document,
            source,
            documents,
            repo: repo.clone(),
            patch_path: patch_path(root, &path),
            pictured: Kind::of(&path) == Some(Kind::Picture),
            pictures: Pictures::default(),
            path,
            root: root.to_path_buf(),
            old_path,
            old: None,
            new: None,
            patch: None,
            read_at: Some(head_commit(repo, cx)),
            shown: Shown::Loading,
            counts: None,
            lines: Arc::from([]),
            changes: Rc::from([]),
            taken: 0,
            line_error: None,
            #[cfg(test)]
            asked: None,
            confirm_discard: true,
            prefs,
            state,
            focus,
            git_read: None,
            patch_build: None,
            _subscriptions: subscriptions,
        };
        this.read_git(cx);
        this
    }

    pub fn document(&self) -> DocumentId {
        self.document
    }

    pub fn source(&self) -> DiffSource {
        self.source
    }

    /// What the tab shows, to open it again elsewhere.
    /// Sets whether discarding picked lines asks first.
    pub fn set_confirm_discard(&mut self, confirm: bool) {
        self.confirm_discard = confirm;
    }

    pub fn target(&self) -> DiffTarget {
        DiffTarget::new(self.path.clone(), self.source).renamed_from(self.old_path.clone())
    }

    /// The tab's label: `<file name> · Diff` (or `· Staged`, `· Unstaged`,
    /// `· <commit>`, `· <from>..<to>`).
    pub fn title(&self) -> SharedString {
        format!("{} · {}", file_name(&self.path), self.source.tab_word()).into()
    }

    /// The file's name, for its tab icon.
    pub fn file_name(&self) -> SharedString {
        file_name(&self.path).into()
    }

    #[cfg(test)]
    pub fn prefs(&self) -> DiffPrefs {
        self.prefs
    }

    /// Switches between inline and side by side.
    pub fn toggle_side_by_side(&mut self, cx: &mut Context<Self>) {
        self.prefs.side_by_side = !self.prefs.side_by_side;
        let (mode, context) = layout(self.prefs);
        self.state.update(cx, |state, cx| {
            state.set_context_lines(context, cx);
            state.set_mode(mode, cx);
        });
        self.prefs_changed(cx);
    }

    /// Turns word wrap on or off.
    pub fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        self.prefs.wrap = !self.prefs.wrap;
        self.prefs_changed(cx);
    }

    fn prefs_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(DiffPrefsChanged(self.prefs));
        cx.notify();
    }

    #[cfg(test)]
    pub fn mode(&self, cx: &App) -> (DiffMode, Option<usize>) {
        let state = self.state.read(cx);
        (state.mode(), state.context_lines())
    }
}

/// The diff layout and folding for `prefs`: inline keeps a few lines around
/// each change, side by side keeps every line.
pub(crate) fn layout(prefs: DiffPrefs) -> (DiffMode, Option<usize>) {
    if prefs.side_by_side {
        (DiffMode::Split, None)
    } else {
        (DiffMode::Unified, Some(INLINE_CONTEXT))
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

impl EventEmitter<PanelEvent> for DiffPanel {}
impl EventEmitter<TabActivated> for DiffPanel {}
impl EventEmitter<DiffPrefsChanged> for DiffPanel {}

impl Focusable for DiffPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for DiffPanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "diff"
    }

    /// Saved as the file's path relative to the root, its old path for a
    /// rename, and the source unless it is `HEAD` (so v1 layouts and new
    /// ones agree).
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let mut info = serde_json::Map::new();
        info.insert("path".into(), self.patch_path.clone().into());
        info.insert("repo".into(), self.root.to_string_lossy().into());
        if let Some(old) = &self.old_path {
            info.insert("old_path".into(), patch_path(&self.root, old).into());
        }
        self.source.save(&mut info);
        if self.pictured && self.has_two_faces() {
            info.insert("face".into(), "picture".into());
        }
        state.info = PanelInfo::panel(info.into());
        state
    }

    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let document = self.document;
        self.documents
            .update(cx, |documents, _| documents.release(document));
    }
}

impl TabPanel for DiffPanel {
    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        let icon = crate::ui::file_icon(&self.file_name()).into_any_element();
        (self.title(), icon)
    }

    fn tab_kind(&self) -> Option<TabKind> {
        Some(TabKind::Diff(self.document(), self.source()))
    }
}
