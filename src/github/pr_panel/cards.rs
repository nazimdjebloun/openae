//! The changed files' cards: opening them, their diffs and the commit
//! whose files they show.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use files_core::file_content;
use forge::PrFile;
use gpui_kit::{Context, SharedString};

use super::{Part, PullRequestEvent, PullRequestPanel};
use crate::github::panel::{Need, explain};
use crate::github::pr_file_diff::{PrDiffSource, full_patch};
use crate::ui::{DiffBody, DiffCards, MAX_EXPANDED, PatchRead};

impl PullRequestPanel {
    /// The diff of one file's card, built at once from the patch GitHub
    /// already sent.
    fn card_body(file: &PrFile, cx: &mut Context<Self>) -> DiffBody {
        let Some(patch) = full_patch(file) else {
            return DiffBody::Note(
                "No diff to show: binary, or too large for GitHub to send.".into(),
            );
        };
        let language = file_content::language_for(Path::new(&file.path)).into_owned();
        DiffBody::new(PatchRead::parse(&patch), language.into(), cx)
    }

    /// Opens a file's card in `cards`, building its diff the first time.
    fn open_in(cards: &mut DiffCards, file: &PrFile, cx: &mut Context<Self>) {
        if cards.open(&file.path) {
            cards.set(&file.path, Self::card_body(file, cx));
        }
    }

    /// Opens every card in `cards` (up to [`MAX_EXPANDED`]), or folds them
    /// all when any is open.
    fn toggle_all_in(cards: &mut DiffCards, files: &[PrFile], cx: &mut Context<Self>) {
        if cards.any_open() {
            return cards.fold_all();
        }
        for file in files.iter().take(MAX_EXPANDED) {
            Self::open_in(cards, file, cx);
        }
    }

    /// Opens or folds a file's card.
    pub(super) fn toggle_card(&mut self, file: &PrFile, cx: &mut Context<Self>) {
        if self.cards.is_open(&file.path) {
            self.cards.fold(&file.path);
        } else {
            Self::open_in(&mut self.cards, file, cx);
            self.patches.insert(file.path.clone(), file.patch.clone());
        }
        cx.notify();
    }

    pub(super) fn toggle_all_cards(&mut self, cx: &mut Context<Self>) {
        let files = self.read.as_ref().and_then(|read| read.files.value());
        let files = files.cloned().unwrap_or_default();
        Self::toggle_all_in(&mut self.cards, &files, cx);
        for file in files.iter().take(MAX_EXPANDED) {
            self.patches.insert(file.path.clone(), file.patch.clone());
        }
        cx.notify();
    }

    /// Drops the cards of files the latest read no longer names, and
    /// rebuilds the ones whose patch changed. Everything else keeps its
    /// card, so a re-read doesn't move an open diff.
    pub(super) fn reconcile_files(&mut self, cx: &mut Context<Self>) {
        let files = match self.read.as_ref().and_then(|read| read.files.value()) {
            Some(files) => files,
            None => return,
        };
        let paths: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
        self.cards.retain(|path| paths.contains(path));
        self.patches.retain(|path, _| paths.contains(path.as_str()));
        for file in files {
            if !self.cards.holds(&file.path) || self.patches.get(&file.path) == Some(&file.patch) {
                continue;
            }
            self.cards.set(&file.path, Self::card_body(file, cx));
            self.patches.insert(file.path.clone(), file.patch.clone());
        }
    }

    /// Opens a changed file's diff: as a tab, or split right of this one.
    /// The source carries what the diff tab labels and finds the file by.
    pub(super) fn open_diff(&self, file: &PrFile, side: bool, cx: &mut Context<Self>) {
        let source = Arc::new(PrDiffSource {
            store: self.store.clone(),
            number: self.number,
            base: self
                .read
                .as_ref()
                .map(|read| read.pull.base.clone())
                .unwrap_or_default(),
            head: self
                .read
                .as_ref()
                .map(|read| read.pull.head.clone())
                .unwrap_or_default(),
            file: Arc::new(file.clone()),
        });
        cx.emit(if side {
            PullRequestEvent::OpenDiffSide(source)
        } else {
            PullRequestEvent::OpenDiffTab(source)
        });
    }

    // Commits ------------------------------------------------------------------

    /// Shows a commit's detail beside the list: its message, who wrote it,
    /// and its files as cards.
    pub(super) fn select_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        if self.selected_commit.as_deref() == Some(sha) {
            return;
        }
        self.selected_commit = Some(sha.to_owned());
        self.commit_cards.clear();
        self.read_commit(sha.to_owned(), cx);
    }

    /// Reads the detail of `sha`, the commit picked.
    pub(super) fn read_commit(&mut self, sha: String, cx: &mut Context<Self>) {
        self.commit_detail = Part::Waiting;
        let forge = self.store.read(cx).forge(cx);
        let repo = self.store.read(cx).remote().cloned().map(|(_, repo)| repo);
        let (Some(forge), Some(repo)) = (forge, repo) else {
            self.commit_detail = Part::Failed("Not signed in to GitHub".into());
            cx.notify();
            return;
        };
        let selected = sha.clone();
        cx.spawn(async move |this, cx| {
            let detail = smol::unblock(move || forge.commit(&repo, &sha))
                .await
                .map_err(|error| SharedString::from(explain(&error, Need::PullRequests)));
            this.update(cx, |this, cx| {
                // Another commit was picked meanwhile.
                if this.selected_commit.as_deref() != Some(selected.as_str()) {
                    return;
                }
                this.commit_detail = match detail {
                    Ok(detail) => Part::Ready(Arc::new(detail)),
                    Err(message) => Part::Failed(message),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Opens or folds a commit detail file's card.
    pub(super) fn toggle_commit_card(&mut self, file: &PrFile, cx: &mut Context<Self>) {
        if self.commit_cards.is_open(&file.path) {
            self.commit_cards.fold(&file.path);
        } else {
            Self::open_in(&mut self.commit_cards, file, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_all_commit_cards(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = self.commit_detail.value().cloned() {
            Self::toggle_all_in(&mut self.commit_cards, &detail.files, cx);
            cx.notify();
        }
    }
}
