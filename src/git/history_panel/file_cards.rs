//! The detail side's changed files, as cards that open onto their diffs
//! ([`ui::DiffCard`]), so a commit's files read one after the other without
//! leaving the History tab. The first file opens by itself.
//!
//! A diff is read when its card first opens (both sides from git, the patch
//! built and parsed on the background executor) and kept until another
//! commit is shown.

use std::path::Path;
use std::sync::Arc;

use files_core::file_content::{self, MAX_PREVIEW_BYTES};
use git::diff::patch_between;
use git::{ChangedFile, read_file_text};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, SharedString};

use super::file_list::change_mark;
use super::{Detail, HistoryPanel};
use crate::git::diff_panel::DiffSource;
use crate::ui::{self, DiffBody, DiffCard, MAX_EXPANDED, PatchRead};

/// Cards drawn at most; a larger commit says how many more there are.
pub(super) const MAX_CARDS: usize = 300;

impl HistoryPanel {
    /// What the detail's diffs compare, for the commit or compare on show.
    pub(super) fn detail_source(&self) -> Option<DiffSource> {
        match &self.detail {
            Detail::Commit(commit) => Some(DiffSource::Commit {
                id: commit.summary.id,
                parent: commit.summary.parents.first().copied(),
            }),
            Detail::Compare { from, to, .. } => Some(DiffSource::Compare {
                from: *from,
                to: *to,
            }),
            _ => None,
        }
    }

    /// Opens card `ix`, or folds it if it is open.
    pub(super) fn toggle_card(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(file) = self.files.read(cx).delegate().files.get(ix).cloned() else {
            return;
        };
        if self.cards.is_open(&file.path) {
            self.cards.fold(&file.path);
        } else {
            self.open_card(&file, cx);
        }
        cx.notify();
    }

    /// Opens every card (up to [`MAX_EXPANDED`]), or folds them all when
    /// any is open.
    pub(super) fn toggle_all_cards(&mut self, cx: &mut Context<Self>) {
        if self.cards.any_open() {
            self.cards.fold_all();
        } else {
            let files: Vec<ChangedFile> = self
                .files
                .read(cx)
                .delegate()
                .files
                .iter()
                .take(MAX_EXPANDED)
                .cloned()
                .collect();
            for file in &files {
                self.open_card(file, cx);
            }
        }
        cx.notify();
    }

    /// Opens `file`'s card, reading its diff if that wasn't done yet.
    pub(super) fn open_card(&mut self, file: &ChangedFile, cx: &mut Context<Self>) {
        let (Some(source), Some(base)) = (self.detail_source(), self.base(cx)) else {
            return;
        };
        if !self.cards.open(&file.path) {
            return;
        }
        if file.binary {
            let note = DiffBody::Note("Binary file: no lines to show.".into());
            self.cards.set(&file.path, note);
            return;
        }
        let on_disk = |path: &str| {
            let mut on_disk = base.clone();
            on_disk.extend(path.split('/'));
            on_disk
        };
        let path = file.path.clone();
        let old_rel = file.original_path.clone().unwrap_or_else(|| path.clone());
        let (new_disk, old_disk) = (on_disk(&path), on_disk(&old_rel));
        let language: SharedString = file_content::language_for(&new_disk).into_owned().into();
        let rel = path.clone();
        let read = cx.background_spawn(async move {
            let text = |path: &Path, version| -> Result<Option<Arc<str>>, String> {
                read_file_text(path, version, MAX_PREVIEW_BYTES)
                    .map(|text| text.map(Arc::from))
                    .map_err(|err| err.to_string())
            };
            let old = match source.old_version() {
                Some(version) => text(&old_disk, version)?,
                None => None,
            };
            let new = match source.new_version() {
                Some(version) => text(&new_disk, version)?,
                None => None,
            };
            PatchRead::parse(&patch_between(
                old.as_deref(),
                new.as_deref(),
                &old_rel,
                &rel,
            ))
        });
        let key = path.clone();
        let task = cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.card_reads.remove(&key);
                let body = DiffBody::new(read, language, cx);
                // A card folded meanwhile stays folded.
                if this.cards.holds(&key) {
                    this.cards.set(&key, body);
                }
                cx.notify();
            })
            .ok();
        });
        self.card_reads.insert(path, task);
    }

    /// Card `ix` for `file`.
    pub(super) fn file_card(
        &self,
        ix: usize,
        file: &ChangedFile,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let toggled = cx.weak_entity();
        let card = DiffCard::new(
            format!("history-file-{ix}"),
            &file.path,
            change_mark(file.change),
            &self.cards,
            move |_, cx| {
                toggled.update(cx, |this, cx| this.toggle_card(ix, cx)).ok();
            },
        )
        .renamed_from(file.original_path.clone())
        .action(
            ui::icon_button(
                ("history-file-open", ix),
                Lucide::ExternalLink,
                "Open in a diff tab",
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_file(ix, cx);
            })),
        );
        if file.binary {
            card.into_any_element()
        } else {
            card.counts(file.additions, file.deletions)
                .into_any_element()
        }
    }
}

/// How many cards a commit of `files` files draws, and how many it leaves
/// out.
pub(super) fn shown(files: usize) -> (usize, usize) {
    let drawn = files.min(MAX_CARDS);
    (drawn, files - drawn)
}
