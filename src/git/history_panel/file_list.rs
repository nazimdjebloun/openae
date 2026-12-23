//! A commit's changed files, and opening one's diff.

use std::path::PathBuf;
use std::sync::Arc;

use git::git_status::{FileStatus, repo_base};
use git::{Change, ChangedFile, CommitId};
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{IndexPath, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, FontWeight, SharedString, Window, div};

use super::{Detail, HistoryEvent, HistoryPanel};
use crate::git::diff_panel::{DiffSource, DiffTarget};
use crate::git::source_control::renamed_from;
use crate::ui::{self, color, size, space, text, tight};

/// A commit's or a compare's changed files, for gpui-component's `List`.
pub struct Files {
    pub(super) files: Arc<[ChangedFile]>,
}

impl ListDelegate for Files {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.files.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        self.files.get(ix.row).map(|file| file_row(file, ix.row))
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        let file = self.files.get(ix.row)?;
        let (_, _, word) = change_mark(file.change);
        let counts = if file.binary {
            "binary".to_owned()
        } else {
            format!("{} added, {} removed", file.additions, file.deletions)
        };
        Some(format!("{}, {word}, {counts}", file.path).into())
    }

    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div()
            .px(space::s3())
            .pt(space::s1())
            .text_size(text::sm())
            .text_color(color::text_tertiary())
            .child("No files changed.")
    }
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

pub(super) fn file_row(file: &ChangedFile, ix: usize) -> ListItem {
    let (letter, status, word) = change_mark(file.change);
    let (folder, name) = match file.path.rsplit_once('/') {
        Some((folder, name)) => (folder.to_owned(), name.to_owned()),
        None => (String::new(), file.path.clone()),
    };
    let detail = match &file.original_path {
        Some(original) => renamed_from(original, &folder),
        None => folder,
    };
    let counts = h_flex()
        .flex_shrink_0()
        .gap(space::s1())
        .text_size(text::xs())
        .map(|counts| {
            if file.binary {
                counts.text_color(color::text_tertiary()).child("binary")
            } else {
                counts
                    .child(
                        div()
                            .text_color(color::success())
                            .child(format!("+{}", file.additions)),
                    )
                    .child(
                        div()
                            .text_color(color::danger())
                            .child(format!("−{}", file.deletions)),
                    )
            }
        });
    ui::list_item(("history-file", ix), false)
        .mr(size::scrollbar_lane())
        .child(
            h_flex()
                .gap(tight::LG)
                .items_center()
                .child(ui::file_icon(&name))
                .child(
                    div()
                        .flex_shrink(1.)
                        .min_w_0()
                        .truncate()
                        .when(status == FileStatus::Deleted, |name| name.line_through())
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(detail),
                )
                .child(counts)
                .child(
                    div()
                        .id(("history-file-mark", ix))
                        .w(size::git_letter())
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .text_size(text::xs())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ui::git_color(status))
                        .child(letter.to_string())
                        .tooltip(move |window, cx| Tooltip::new(word).build(window, cx)),
                ),
        )
}

impl HistoryPanel {
    /// In a file history, the file's path at commit `id`: its row's, or its
    /// name now for a commit the list doesn't show.
    pub(super) fn step_path(&self, id: CommitId, cx: &App) -> Option<String> {
        let rows = self.commits.read(cx).delegate();
        let ix = rows.commits.iter().position(|commit| commit.id == id);
        match ix.and_then(|ix| rows.steps.get(ix)) {
            Some(step) => Some(step.path.clone()),
            None => rows.current.clone(),
        }
    }

    /// Opens the diff of changed file `ix`.
    pub(super) fn open_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(file) = self.files.read(cx).delegate().files.get(ix).cloned() else {
            return;
        };
        let source = match &self.detail {
            Detail::Commit(commit) => DiffSource::Commit {
                id: commit.summary.id,
                parent: commit.summary.parents.first().copied(),
            },
            Detail::Compare { from, to, .. } => DiffSource::Compare {
                from: *from,
                to: *to,
            },
            _ => return,
        };
        let Some(base) = self.base(cx) else {
            return;
        };
        let on_disk = |path: &str| {
            let mut on_disk = base.clone();
            on_disk.extend(path.split('/'));
            on_disk
        };
        let target = DiffTarget::new(on_disk(&file.path), source)
            .renamed_from(file.original_path.as_deref().map(on_disk));
        cx.emit(HistoryEvent::OpenDiff(target));
    }

    /// The repo top as the open folder spells it.
    pub(super) fn base(&mut self, cx: &App) -> Option<PathBuf> {
        let workdir = self.info(cx)?.workdir.clone()?;
        Some(match &self.base {
            Some((known, base)) if *known == workdir => base.clone(),
            _ => {
                let base = repo_base(&workdir, &self.root);
                self.base = Some((workdir, base.clone()));
                base
            }
        })
    }
}
