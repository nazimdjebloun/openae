//! What rows do to their files: stage, unstage and discard (asking first),
//! and each row's menu.

use std::path::Path;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::list::ListState;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, Entity, SharedString, WeakEntity, Window};

use super::rows::file_row;
use super::{FileRow, Group, Row, Rows, SourceControl, SourceControlEvent};
use crate::git::diff_panel::{DiffSource, DiffTarget};
use crate::git::repo_store::GitWrite;

/// What a row's buttons (and its menu) do to its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    Stage,
    Unstage,
    /// Back to what is staged; an untracked file goes to the Recycle Bin.
    Discard,
}

/// The files an action is for: one row's, or a whole group's (collapsed or
/// not).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Row(usize),
    Group(Group),
}

/// The write that discards `files`: untracked files go to the Recycle Bin,
/// tracked ones lose their changes.
fn discard_write(files: &[FileRow]) -> GitWrite {
    if files[0].group == Group::Untracked {
        GitWrite::Trash(files.iter().map(|file| file.path.clone()).collect())
    } else {
        GitWrite::Discard(files.iter().map(|file| file.repo_path.clone()).collect())
    }
}

/// Where untracked files go when discarded, as the platform calls it.
pub(super) const BIN: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

impl Group {
    /// What its files can have done to them, in button order.
    pub(super) fn actions(self) -> &'static [FileAction] {
        match self {
            Self::Conflicts => &[FileAction::Stage],
            Self::Staged => &[FileAction::Unstage],
            // The safe, common action first; discard trails it.
            Self::Changes | Self::Untracked => &[FileAction::Stage, FileAction::Discard],
            _ => &[],
        }
    }

    pub(super) fn action_icon(self, action: FileAction) -> Lucide {
        match (action, self) {
            (FileAction::Stage, _) => Lucide::Plus,
            (FileAction::Unstage, _) => Lucide::Minus,
            (FileAction::Discard, Self::Untracked) => Lucide::Trash,
            (FileAction::Discard, _) => Lucide::Undo2,
        }
    }

    /// The action's words, for one file or for all of the group.
    pub(super) fn action_label(self, action: FileAction, all: bool) -> String {
        let label = match (action, self) {
            (FileAction::Stage, Self::Conflicts) => "Mark as resolved".to_owned(),
            (FileAction::Stage, _) => "Stage".to_owned(),
            (FileAction::Unstage, _) => "Unstage".to_owned(),
            (FileAction::Discard, Self::Untracked) => format!("Move to {BIN}"),
            (FileAction::Discard, _) => "Discard changes".to_owned(),
        };
        if all {
            match action {
                FileAction::Discard if self == Self::Untracked => format!("Move all to {BIN}"),
                FileAction::Discard => "Discard all changes".to_owned(),
                _ if self == Self::Conflicts => "Mark all as resolved".to_owned(),
                _ => format!("{label} all"),
            }
        } else {
            label
        }
    }
}

pub(super) fn action_id(action: FileAction) -> &'static str {
    match action {
        FileAction::Stage => "scm-stage",
        FileAction::Unstage => "scm-unstage",
        FileAction::Discard => "scm-discard",
    }
}

/// What discarding `files` asks first: a title, what happens, and the
/// button that does it.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscardPrompt {
    pub title: SharedString,
    pub body: SharedString,
    pub ok: SharedString,
}

impl DiscardPrompt {
    fn new(files: &[FileRow]) -> Self {
        let untracked = files
            .first()
            .is_some_and(|file| file.group == Group::Untracked);
        let what = match files {
            [file] => file.name.to_string(),
            files => format!("{} files", files.len()),
        };
        if untracked {
            let it = if files.len() == 1 {
                "It isn't"
            } else {
                "They aren't"
            };
            Self {
                title: format!("Move {what} to the {BIN}?").into(),
                body: format!(
                    "{it} in git, so git can't bring {} back. The {BIN} can.",
                    if files.len() == 1 { "it" } else { "them" }
                )
                .into(),
                ok: format!("Move to {BIN}").into(),
            }
        } else {
            let these = if files.len() == 1 {
                "this file"
            } else {
                "these files"
            };
            Self {
                title: format!("Discard changes to {what}?").into(),
                body: format!(
                    "Your unstaged changes to {these} will be lost. This can't be undone."
                )
                .into(),
                ok: "Discard".into(),
            }
        }
    }
}

/// One side deleted the file and the other changed or kept it: there are no
/// markers, only the choice of keeping the file or not.
pub(crate) fn is_delete_conflict(conflict: git::Conflict) -> bool {
    use git::Conflict;
    matches!(
        conflict,
        Conflict::DeletedByUs | Conflict::DeletedByThem | Conflict::BothDeleted
    )
}

impl SourceControl {
    /// Updates one submodule (or all of them): clones it if needed and
    /// checks out the commit the repo records.
    pub(super) fn update_submodule(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let write = match path {
            Some(path) => git::ModuleWrite::UpdateSubmodule { path },
            None => git::ModuleWrite::UpdateAllSubmodules,
        };
        self.repo
            .update(cx, |repo, cx| repo.write(GitWrite::Module(write), cx));
    }

    /// Downloads the LFS files the checkout has only pointers for.
    pub(super) fn pull_lfs(&mut self, cx: &mut Context<Self>) {
        self.repo.update(cx, |repo, cx| {
            repo.write(GitWrite::Module(git::ModuleWrite::LfsPull), cx);
        });
    }

    /// The last discard prompt, for tests.
    #[cfg(test)]
    pub fn asked(&self) -> Option<&DiscardPrompt> {
        self.asked.as_ref()
    }

    /// The files `target` stands for.
    pub(super) fn target_files(&self, target: Target, cx: &App) -> Vec<FileRow> {
        match target {
            Target::Row(ix) => match self.list.read(cx).delegate().rows.get(ix) {
                Some(Row::File(file)) => vec![file.clone()],
                _ => Vec::new(),
            },
            Target::Group(group) => {
                let store = self.repo.read(cx);
                let (Some(status), Some((_, base))) = (store.status(), &self.base) else {
                    return Vec::new();
                };
                status
                    .files
                    .iter()
                    .filter_map(|entry| file_row(entry, group, base, None))
                    .collect()
            }
        }
    }

    /// Does `action` to `target`'s files; discarding asks first.
    pub fn act(
        &mut self,
        target: Target,
        action: FileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = self.target_files(target, cx);
        if files.is_empty() {
            return;
        }
        let write = match action {
            FileAction::Stage => {
                GitWrite::Stage(files.iter().map(|file| file.repo_path.clone()).collect())
            }
            // A rename unstages whole: where it went and where it came from.
            FileAction::Unstage => GitWrite::Unstage(
                files
                    .iter()
                    .flat_map(|file| {
                        std::iter::once(file.repo_path.clone()).chain(file.repo_original.clone())
                    })
                    .collect(),
            ),
            FileAction::Discard if self.confirm_discard => {
                return self.confirm_discard(files, window, cx);
            }
            // Discarding without asking (the setting is off): untracked
            // files go to the trash, tracked ones lose their changes.
            FileAction::Discard => discard_write(&files),
        };
        if action != FileAction::Discard {
            self.list.update(cx, |list, cx| {
                list.delegate_mut()
                    .staging
                    .extend(files.iter().map(|file| file.repo_path.clone()));
                cx.notify();
            });
        }
        self.repo.update(cx, |repo, cx| repo.write(write, cx));
    }

    /// Asks before discarding `files`, then does it.
    pub(super) fn confirm_discard(
        &mut self,
        files: Vec<FileRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = DiscardPrompt::new(&files);
        let write = discard_write(&files);
        #[cfg(test)]
        {
            let _ = window;
            self.asked = Some(prompt);
            self.repo.update(cx, |repo, cx| repo.write(write, cx));
        }
        #[cfg(not(test))]
        {
            let repo = self.repo.downgrade();
            let write = write.clone();
            crate::ui::confirm(
                window,
                cx,
                prompt.title.clone(),
                prompt.body.clone(),
                prompt.ok.clone(),
                true,
                move |_, cx| {
                    repo.update(cx, |repo, cx| repo.write(write.clone(), cx))
                        .ok();
                },
            );
        }
    }

    /// A click or Enter on row `ix`.
    pub(super) fn confirm(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.list.read(cx).delegate().rows.get(ix).cloned() else {
            return;
        };
        match row {
            Row::Header { group, .. } => {
                if !self.collapsed.remove(&group) {
                    self.collapsed.insert(group);
                }
                self.rebuild(window, cx);
            }
            Row::File(file) => cx.emit(match file.group.diff_source() {
                Some(source) => SourceControlEvent::OpenDiff(
                    DiffTarget::new(file.path, source).renamed_from(file.original),
                ),
                // Both sides' lines are in the file: the merge editor shows
                // them side by side. A side that deleted the file left no
                // markers, so that opens there too, for its two buttons.
                None if file.group == Group::Conflicts => SourceControlEvent::OpenMerge(file.path),
                None => SourceControlEvent::OpenFile(file.path),
            }),
            Row::Stash(stash) => cx.emit(SourceControlEvent::ShowCommit(stash.commit)),
            Row::Tag(tag) => {
                if let Some(commit) = tag.commit {
                    cx.emit(SourceControlEvent::ShowCommit(commit));
                }
            }
            Row::Worktree(worktree) => self.open_worktree(&worktree, cx),
            Row::Submodule(module) => {
                if module.needs_update {
                    self.update_submodule(Some(module.path), cx);
                }
            }
            Row::Lfs(lfs) => {
                if lfs.installed && lfs.missing > 0 {
                    self.pull_lfs(cx);
                }
            }
        }
    }

    /// The row menu: open, diff, copy path, reveal.
    pub(super) fn menu_for(
        this: &WeakEntity<Self>,
        list: &Entity<ListState<Rows>>,
        root: &Path,
        menu: gpui_kit::component::menu::PopupMenu,
        cx: &App,
    ) -> gpui_kit::component::menu::PopupMenu {
        let list = list.read(cx);
        let Some((ix, row)) = list
            .right_clicked_index()
            .and_then(|ix| Some((ix.row, list.delegate().rows.get(ix.row)?)))
        else {
            return menu;
        };
        let file = match row {
            Row::File(file) => file,
            Row::Stash(stash) => return Self::stash_menu(this, stash, menu),
            Row::Tag(tag) => return Self::tag_menu(this, tag, menu),
            Row::Worktree(worktree) => return Self::worktree_menu(this, worktree, menu),
            Row::Submodule(module) => {
                let (this, path) = (this.clone(), module.path.clone());
                return menu.item(PopupMenuItem::new("Update submodule").on_click(
                    move |_, _, cx| {
                        this.update(cx, |this, cx| this.update_submodule(Some(path.clone()), cx))
                            .ok();
                    },
                ));
            }
            Row::Lfs(_) => {
                let this = this.clone();
                return menu.item(PopupMenuItem::new("Pull LFS files").on_click(
                    move |_, _, cx| {
                        this.update(cx, |this, cx| this.pull_lfs(cx)).ok();
                    },
                ));
            }
            Row::Header { .. } => return menu,
        };
        let mut menu = menu;
        if file.group == Group::Conflicts {
            let (open, path) = (this.clone(), file.path.clone());
            menu = menu.item(PopupMenuItem::new("Open in merge editor").on_click(
                move |_, _, cx| {
                    open.update(cx, |_, cx| {
                        cx.emit(SourceControlEvent::OpenMerge(path.clone()));
                    })
                    .ok();
                },
            ));
            if file.conflict.is_some_and(is_delete_conflict) {
                for (label, keep) in [("Keep the file", true), ("Delete the file", false)] {
                    let (this, path) = (this.clone(), file.repo_path.clone());
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| {
                            let write = GitWrite::ResolveByFile {
                                path: path.clone(),
                                keep,
                            };
                            this.repo.update(cx, |repo, cx| repo.write(write, cx));
                        })
                        .ok();
                    }));
                }
            }
        }
        for &action in file.group.actions() {
            let this = this.clone();
            menu = menu.item(
                PopupMenuItem::new(file.group.action_label(action, false)).on_click(
                    move |_, window, cx| {
                        this.update(cx, |this, cx| this.act(Target::Row(ix), action, window, cx))
                            .ok();
                    },
                ),
            );
        }
        menu = menu.separator().label("File");
        let item = |label: &'static str, event: SourceControlEvent| {
            let this = this.clone();
            PopupMenuItem::new(label).on_click(move |_, _, cx| {
                this.update(cx, |_, cx| cx.emit(event.clone())).ok();
            })
        };
        let path = file.path.clone();
        menu = menu.item(item(
            "Open file",
            SourceControlEvent::OpenFile(path.clone()),
        ));
        if let Some(source) = file.group.diff_source() {
            menu = menu.item(item(
                "Open diff",
                SourceControlEvent::OpenDiff(
                    DiffTarget::new(path.clone(), source).renamed_from(file.original.clone()),
                ),
            ));
        }
        menu = menu.item(item(
            "Compare with HEAD",
            SourceControlEvent::OpenDiff(
                DiffTarget::new(path.clone(), DiffSource::Head).renamed_from(file.original.clone()),
            ),
        ));
        menu = menu.item(item(
            "File history",
            SourceControlEvent::FileHistory(path.clone()),
        ));
        let copied = path.display().to_string();
        menu = menu.item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
        }));
        if path.starts_with(root) {
            menu = menu.item(item("Reveal in explorer", SourceControlEvent::Reveal(path)));
        }
        menu
    }
}
