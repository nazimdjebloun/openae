//! Reading the git side of the diff, and building the patch from both
//! sides off the UI thread.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use files_core::documents::DocumentState;
use files_core::file_content::{self, LoadError, MAX_PREVIEW_BYTES};
use git::diff::{PatchLine, patch_between, patch_lines, patch_path};
use git::read_file_text;
use gpui_kit::component::diff::{DiffFile, DiffSide};
use gpui_kit::prelude::*;
use gpui_kit::{App, Result, SharedString};

use super::lines::folded;
use super::pictures::Pictures;
use super::{DiffPanel, Shown, layout};
use crate::ui::DiffChange;

/// A version of the file read from git: `Ok(None)` when that version has no
/// such file, `Err` with the note to show when it can't be shown.
pub(super) type GitText = Result<Option<Arc<str>>, SharedString>;

impl DiffPanel {
    /// Reads the git sides of the diff, then rebuilds the patch.
    pub(super) fn read_git(&mut self, cx: &mut Context<Self>) {
        if self.pictured {
            return self.read_pictures(cx);
        }
        let (path, source) = (self.path.clone(), self.source);
        let old_path = self.old_path.clone().unwrap_or_else(|| path.clone());
        let read = cx.background_spawn(async move {
            let text = |path: &Path, version| -> GitText {
                read_file_text(path, version, MAX_PREVIEW_BYTES)
                    .map(|text| text.map(Arc::from))
                    .map_err(|err| err.to_string().into())
            };
            let old = source
                .old_version()
                .map_or(Ok(None), |version| text(&old_path, version));
            let new = source.new_version().map(|version| text(&path, version));
            (old, new)
        });
        self.git_read = Some(cx.spawn(async move |this, cx| {
            let (old, new) = read.await;
            this.update(cx, |this, cx| {
                this.old = Some(old);
                this.new = new;
                this.rebuild(cx);
            })
            .ok();
        }));
    }

    /// The new side's text: `Ok(None)` when the file is gone there, `Err`
    /// with a note when it can't be shown, `None` while still loading.
    fn new_side(&self, cx: &App) -> Option<GitText> {
        if self.source.new_version().is_some() {
            return self.new.clone();
        }
        let state = self.documents.read(cx).document(self.document)?.state();
        match state {
            DocumentState::Ready { text, .. } => Some(Ok(Some(text.clone()))),
            // Deleted on disk: every line is removed, and still reviewable.
            DocumentState::Failed(message) if *message == LoadError::Deleted.to_string() => {
                Some(Ok(None))
            }
            DocumentState::Failed(message) => Some(Err(message.clone().into())),
            DocumentState::Loading => None,
        }
    }

    /// Builds the patch from the two sides, once both are there.
    pub(super) fn rebuild(&mut self, cx: &mut Context<Self>) {
        if self.pictured {
            return;
        }
        let (old, new) = match (self.old.clone(), self.new_side(cx)) {
            (_, Some(Err(message))) | (Some(Err(message)), _) => {
                return self.show(Shown::Note(message), None, cx);
            }
            (Some(Ok(old)), Some(Ok(new))) => (old, new),
            // Still loading one side: keep what is on show.
            _ => return,
        };
        let path = self.patch_path.clone();
        let old_path = match &self.old_path {
            Some(old) => patch_path(&self.root, old),
            None => path.clone(),
        };
        let language: SharedString = file_content::language_for(&self.path).into_owned().into();
        let build = cx.background_spawn(async move {
            let patch = patch_between(old.as_deref(), new.as_deref(), &old_path, &path);
            let files = if patch.is_empty() {
                Ok(Vec::new())
            } else {
                DiffFile::parse(&patch)
            };
            let lines: Arc<[PatchLine]> = patch_lines(&patch).into();
            (patch, files, lines)
        });
        self.patch_build = Some(cx.spawn(async move |this, cx| {
            let (patch, files, lines) = build.await;
            this.update(cx, |this, cx| {
                if this.patch.as_deref() == Some(patch.as_str()) {
                    return;
                }
                this.lines = lines;
                match files {
                    Ok(files) if files.is_empty() => {
                        this.counts = None;
                        this.show(Shown::NoChanges, Some(patch), cx);
                    }
                    Ok(files) => {
                        this.counts = Some(files.iter().fold((0, 0), |(added, removed), file| {
                            (added + file.additions(), removed + file.deletions())
                        }));
                        let shown_path = files.first().map(|file| file.path().clone());
                        this.changes = DiffChange::all(shown_path.unwrap_or_default(), &this.lines);
                        let files = files
                            .into_iter()
                            .map(|file| file.with_language(language.clone()));
                        // Inline, a line far from every change is folded away.
                        let context = layout(this.prefs).1;
                        let lines = this.lines.clone();
                        this.state.update(cx, |state, cx| {
                            // Keep the line at the top of the view at the top,
                            // unless that would unfold it: once a block is
                            // staged, the lines around it fold again.
                            let anchor = state
                                .top_visible_line(DiffSide::Modified)
                                .or_else(|| state.top_visible_line(DiffSide::Original));
                            state.set_files(files, cx);
                            if let Some(anchor) = anchor
                                && anchor.line() > 1
                                && state.has_line(&anchor)
                                && !context.is_some_and(|context| folded(&lines, &anchor, context))
                            {
                                state.scroll_to_line(anchor, cx);
                            }
                        });
                        this.show(Shown::Diff, Some(patch), cx);
                    }
                    Err(err) => this.show(
                        Shown::Note(format!("Can't show this diff: {err}").into()),
                        None,
                        cx,
                    ),
                }
            })
            .ok();
        }));
    }

    pub(super) fn show(&mut self, shown: Shown, patch: Option<String>, cx: &mut Context<Self>) {
        if shown != Shown::Diff {
            self.lines = Arc::from([]);
            self.changes = Rc::from([]);
        }
        if shown != Shown::Pictures {
            self.pictures = Pictures::default();
        }
        self.shown = shown;
        self.patch = patch;
        cx.notify();
    }
}
