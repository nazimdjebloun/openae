//! A pull request file's diff in its own tab: the same diff widget the
//! working tree's diff tabs use, showing the patch GitHub read. The patch
//! arrives with the file, so the tab opens complete, inline or side by
//! side, with the same view toggles as a working tree diff.
//!
//! This tab isn't saved with the layout: its patch came from the pull
//! request's tab, which is.

use std::path::Path;
use std::sync::Arc;

use files_core::file_content;
use forge::{PrFile, PrFileStatus};
use gpui_kit::component::diff::{DiffFile, DiffState};
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription,
    Window, div,
};

use crate::editor::highlight::color_diff;
use crate::git::diff_panel::{DiffPrefs, DiffPrefsChanged};
use crate::tab::{TabActivated, TabPanel};
use crate::ui;

use super::forge_store::ForgeStore;

/// What opens a pull request file's diff: the file, and the pull request
/// it belongs to, for labels and finding the tab again.
#[derive(Clone)]
pub struct PrDiffSource {
    /// The owning store, so the tab can be found again per repo.
    pub store: gpui_kit::Entity<ForgeStore>,
    /// The pull request's number.
    pub number: u64,
    /// The branch it merges into.
    pub base: String,
    /// The branch it merges from.
    pub head: String,
    /// The file, with its patch.
    pub file: Arc<PrFile>,
}

impl std::fmt::Debug for PrDiffSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrDiffSource")
            .field("number", &self.number)
            .field("base", &self.base)
            .field("head", &self.head)
            .field("file", &self.file)
            .finish()
    }
}

impl PrDiffSource {
    /// The same source with a different open target, for finding the tab.
    pub fn same_tab(&self, other: &Self) -> bool {
        self.store == other.store
            && self.number == other.number
            && self.file.path == other.file.path
            && self.file.previous_path == other.file.previous_path
    }

    /// The file's name alone.
    pub fn file_name(&self) -> String {
        file_name(&self.file.path)
    }
}

/// A file's name alone.
fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_owned())
}

/// GitHub's patch field holds the hunks only. The diff widget reads whole
/// git patches, so this puts the file headers the hunks miss in front of
/// them; `None` when there is no patch to show (binary, or too large to
/// send).
pub(crate) fn full_patch(file: &PrFile) -> Option<String> {
    let patch = file.patch.as_deref()?.trim();
    if patch.is_empty() {
        return None;
    }
    let mut patch = patch.to_owned();
    if !patch.ends_with('\n') {
        patch.push('\n');
    }
    let old = match file.status {
        PrFileStatus::Added => "/dev/null".to_owned(),
        _ => format!("a/{}", file.previous_path.as_deref().unwrap_or(&file.path)),
    };
    let new = match file.status {
        PrFileStatus::Removed => "/dev/null".to_owned(),
        _ => format!("b/{}", file.path),
    };
    Some(format!("--- {old}\n+++ {new}\n{patch}"))
}

pub struct PrFileDiffPanel {
    source: Arc<PrDiffSource>,
    prefs: DiffPrefs,
    /// The diff on show; `None` when there is no patch to show.
    state: Option<Entity<DiffState>>,
    /// Why there is no diff.
    note: Option<SharedString>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl PrFileDiffPanel {
    pub fn new(
        source: Arc<PrDiffSource>,
        prefs: DiffPrefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (state, note) = match full_patch(&source.file) {
            Some(patch) => match DiffFile::parse(&patch) {
                Ok(mut files) if !files.is_empty() => {
                    let language: SharedString =
                        file_content::language_for(Path::new(&source.file.path))
                            .into_owned()
                            .into();
                    let (mode, context) = crate::git::diff_panel::layout(prefs);
                    (
                        Some(cx.new(|cx| {
                            let file = files.remove(0).with_language(language);
                            color_diff(DiffState::new([file], cx), cx)
                                .with_mode(mode)
                                .with_context_lines(context)
                        })),
                        None,
                    )
                }
                Ok(_) => (None, Some("No changes in this file".into())),
                Err(error) => (None, Some(format!("Can't show this diff: {error}").into())),
            },
            None => (
                None,
                Some("No diff to show: binary, or too large for GitHub to send.".into()),
            ),
        };
        let focus = cx.focus_handle();
        let subscriptions = vec![cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated))];
        Self {
            source,
            prefs,
            state,
            note,
            focus,
            _subscriptions: subscriptions,
        }
    }

    /// What the tab shows, for finding it again.
    pub fn source(&self) -> &Arc<PrDiffSource> {
        &self.source
    }

    /// The tab's label: `<file> · PR #<number>`.
    pub fn title(&self) -> SharedString {
        format!("{} · PR #{}", self.source.file_name(), self.source.number).into()
    }

    /// Switches between inline and side by side.
    pub fn toggle_side_by_side(&mut self, cx: &mut Context<Self>) {
        self.prefs.side_by_side = !self.prefs.side_by_side;
        self.relayout(cx);
    }

    /// Turns word wrap on or off.
    pub fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        self.prefs.wrap = !self.prefs.wrap;
        self.prefs_changed(cx);
    }

    fn relayout(&mut self, cx: &mut Context<Self>) {
        let (mode, context) = crate::git::diff_panel::layout(self.prefs);
        if let Some(state) = &self.state {
            state.update(cx, |state, cx| {
                state.set_context_lines(context, cx);
                state.set_mode(mode, cx);
            });
        }
        self.prefs_changed(cx);
    }

    fn prefs_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(DiffPrefsChanged(self.prefs));
        cx.notify();
    }
}

impl Render for PrFileDiffPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let split = ui::toggle_button(
            "pr-diff-side-by-side",
            gpui_kit::assets::IconName::Columns2,
            "Side by side",
            self.prefs.side_by_side,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_side_by_side(cx)));
        let wrap = ui::toggle_button(
            "pr-diff-wrap",
            gpui_kit::assets::IconName::TextWrap,
            "Word wrap",
            self.prefs.wrap,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_wrap(cx)));
        let file = &self.source.file;
        let path = match &file.previous_path {
            Some(previous) => format!("{previous} → {}", file.path),
            None => file.path.clone(),
        };
        let body = match (&self.state, &self.note) {
            (Some(state), _) => ui::diff_view(
                state,
                self.prefs.side_by_side,
                self.prefs.wrap,
                |diff| diff,
                window,
                cx,
            )
            .into_any_element(),
            (_, Some(note)) => ui::note(note.clone()).into_any_element(),
            (None, None) => ui::note("No diff").into_any_element(),
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .child(ui::diff_toolbar(
                path,
                (
                    self.source.base.clone().into(),
                    self.source.head.clone().into(),
                ),
                Some((
                    self.source.file.additions as usize,
                    self.source.file.deletions as usize,
                )),
                [split.into_any_element(), wrap.into_any_element()],
            ))
            .child(div().flex_1().min_h_0().child(body))
    }
}

impl EventEmitter<PanelEvent> for PrFileDiffPanel {}
impl EventEmitter<TabActivated> for PrFileDiffPanel {}
impl EventEmitter<DiffPrefsChanged> for PrFileDiffPanel {}

impl Focusable for PrFileDiffPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for PrFileDiffPanel {
    /// Never restored: see the module docs.
    fn panel_name(&self) -> &'static str {
        "github-pr-diff"
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState::new(self.panel_name())
    }
}

impl TabPanel for PrFileDiffPanel {
    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        (
            self.title(),
            ui::file_icon(&self.source.file_name()).into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(status: PrFileStatus, path: &str, previous: Option<&str>, patch: &str) -> PrFile {
        PrFile {
            path: path.to_owned(),
            previous_path: previous.map(str::to_owned),
            status,
            additions: 1,
            deletions: 1,
            patch: Some(patch.to_owned()),
        }
    }

    #[test]
    fn wraps_github_hunks_in_file_headers() {
        let file = file(
            PrFileStatus::Modified,
            "src/app.rs",
            None,
            "@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n",
        );
        let patch = full_patch(&file).expect("has a patch");
        assert_eq!(
            patch,
            "--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n"
        );
        let files = DiffFile::parse(&patch).expect("parses");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path().to_string(), "src/app.rs");
        assert_eq!(files[0].additions(), 1);
        assert_eq!(files[0].deletions(), 1);
    }

    #[test]
    fn added_files_name_dev_null_on_the_old_side() {
        let file = file(PrFileStatus::Added, "new.rs", None, "@@ -0,0 +1 @@\n+hi\n");
        let patch = full_patch(&file).expect("has a patch");
        assert!(patch.starts_with("--- /dev/null\n+++ b/new.rs\n"));
        let files = DiffFile::parse(&patch).expect("parses");
        assert_eq!(files[0].original_path(), None);
        assert_eq!(files[0].path().to_string(), "new.rs");
    }

    #[test]
    fn removed_files_name_dev_null_on_the_new_side() {
        let file = file(
            PrFileStatus::Removed,
            "old.rs",
            None,
            "@@ -1 +0,0 @@\n-bye\n",
        );
        let patch = full_patch(&file).expect("has a patch");
        assert!(patch.starts_with("--- a/old.rs\n+++ /dev/null\n"));
        let files = DiffFile::parse(&patch).expect("parses");
        assert_eq!(files[0].path().to_string(), "old.rs");
    }

    #[test]
    fn renames_name_both_ends() {
        let file = file(
            PrFileStatus::Renamed,
            "renamed.rs",
            Some("former.rs"),
            "@@ -1 +1 @@\n-a\n+b\n",
        );
        let patch = full_patch(&file).expect("has a patch");
        assert!(patch.starts_with("--- a/former.rs\n+++ b/renamed.rs\n"));
    }

    #[test]
    fn no_patch_gives_no_patch_text() {
        let mut file = file(PrFileStatus::Modified, "big.bin", None, "");
        file.patch = None;
        assert_eq!(full_patch(&file), None);
        file.patch = Some("  ".to_owned());
        assert_eq!(full_patch(&file), None);
    }
}
