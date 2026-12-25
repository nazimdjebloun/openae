//! Worktrees from the panel: open one in this window, remove, lock, unlock
//! and prune.
//!
//! Opening a worktree shows its folder in the window, with its own status,
//! tabs and layout. It stays the same project, with the same chats. The one
//! open here is never offered again.
//!
//! Making and removing one is the window's part, which knows the project and
//! what runs in the folder. Only for a repo inside the project, whose
//! worktrees are no folders of the project, is it asked and made here.

use std::path::PathBuf;

use git::WorktreeWrite;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, Task, WeakEntity, Window};

use super::rows::WorktreeRow;
use super::{SourceControl, SourceControlEvent};
use crate::git::repo_store::{GitWrite, WriteFinished};
use crate::ui::{self, PromptField};
use crate::worktrees::{folder_for, usual_folder};

impl SourceControl {
    fn write_worktree(&self, write: WorktreeWrite, cx: &mut Context<Self>) {
        self.repo
            .update(cx, |repo, cx| repo.write(GitWrite::Worktree(write), cx));
    }

    /// Switches the window to the worktree's folder.
    pub fn open_worktree(&mut self, worktree: &WorktreeRow, cx: &mut Context<Self>) {
        if worktree.is_current || worktree.prunable {
            return;
        }
        if let Some(path) = &worktree.path {
            cx.emit(SourceControlEvent::OpenFolder(path.clone()));
        }
    }

    /// The main worktree's folder, which new ones are named after.
    fn main_folder(&self, cx: &App) -> Option<PathBuf> {
        let store = self.repo.read(cx);
        store
            .worktrees()
            .iter()
            .find(|worktree| worktree.is_main)
            .and_then(|worktree| worktree.path.clone())
            .or_else(|| store.info().and_then(|info| info.workdir.clone()))
    }

    /// Asks for a branch and a folder, then adds the worktree. `branch`
    /// fills the branch in.
    pub fn add_worktree(
        &mut self,
        branch: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(main) = self.main_folder(cx) else {
            return;
        };
        let this = cx.weak_entity();
        let usual = usual_folder(&main, "branch", cx).display().to_string();
        ui::text_prompt(
            window,
            cx,
            "New worktree",
            "Create",
            vec![
                PromptField::new("Branch: an existing one, a remote one, or a new name")
                    .placeholder("feature/login")
                    .value(branch.unwrap_or_default()),
                PromptField::new("Folder (empty: the usual place)")
                    .placeholder(usual)
                    .optional(),
            ],
            move |values, _, cx| {
                let mut values = values.into_iter();
                let branch = values.next().unwrap_or_default();
                let folder = values.next().filter(|folder| !folder.is_empty());
                let path = match folder {
                    Some(folder) => Task::ready(PathBuf::from(folder)),
                    None => folder_for(&main, &branch, cx),
                };
                let this = this.clone();
                cx.spawn(async move |cx| {
                    let path = path.await;
                    this.update(cx, |this, cx| this.add_worktree_at(branch, path, cx))
                        .ok();
                })
                .detach();
            },
        );
    }

    /// Adds a worktree for `branch` at `path`: checks out the local branch
    /// of that name, else makes one tracking a remote branch of that name
    /// (`origin/x` or `x`), else makes a new branch from `HEAD`.
    fn add_worktree_at(&mut self, branch: String, path: PathBuf, cx: &mut Context<Self>) {
        let refs = self.repo.read(cx).refs().cloned();
        let local = refs
            .as_ref()
            .is_some_and(|refs| refs.branches.iter().any(|known| known.name == branch));
        let remote = refs.as_ref().and_then(|refs| {
            refs.remote_branches
                .iter()
                .find(|known| {
                    known.name == branch || format!("{}/{}", known.remote, known.name) == branch
                })
                .map(|known| known.name.clone())
        });
        let (branch, create) = match (local, remote) {
            (true, _) => (branch, false),
            (false, Some(name)) => (name, false),
            (false, None) => (branch, true),
        };
        self.write_worktree(
            WorktreeWrite::Add {
                path,
                branch,
                create,
                start: None,
            },
            cx,
        );
    }

    /// Has the window ask, then remove the worktree and delete its folder.
    pub fn remove_worktree(&mut self, worktree: &WorktreeRow, cx: &mut Context<Self>) {
        if let Some(path) = worktree.path.clone() {
            cx.emit(SourceControlEvent::RemoveWorktree(path));
        }
    }

    /// Asks for an optional reason, then locks the worktree against pruning.
    pub fn lock_worktree(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        ui::text_prompt(
            window,
            cx,
            "Lock the worktree",
            "Lock",
            vec![
                PromptField::new("Why (optional)")
                    .placeholder("On a drive that isn't always plugged in")
                    .optional(),
            ],
            move |values, _, cx| {
                let reason = values
                    .into_iter()
                    .next()
                    .filter(|reason| !reason.is_empty());
                let write = WorktreeWrite::Lock {
                    path: path.clone(),
                    reason,
                };
                this.update(cx, |this, cx| this.write_worktree(write, cx))
                    .ok();
            },
        );
    }

    /// Forgets worktrees whose folders are gone.
    pub fn prune_worktrees(&mut self, cx: &mut Context<Self>) {
        self.write_worktree(WorktreeWrite::Prune, cx);
    }

    /// After a worktree write: offers to open a new worktree.
    pub(super) fn worktree_written(
        &mut self,
        event: &WriteFinished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let GitWrite::Worktree(WorktreeWrite::Add { path, .. }) = &event.write else {
            return;
        };
        if event.error.is_some() {
            return;
        }
        let made = path.clone();
        cx.background_spawn(async move { git::mark_made(&made) })
            .detach();
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let (this, path) = (cx.weak_entity(), path.clone());
        ui::confirm(
            window,
            cx,
            format!("Open {name}?"),
            format!("The worktree is ready at {}.", path.display()),
            "Open",
            false,
            move |_, cx| {
                this.update(cx, |_, cx| {
                    cx.emit(SourceControlEvent::OpenFolder(path.clone()));
                })
                .ok();
            },
        );
    }

    pub(super) fn worktree_menu(
        this: &WeakEntity<Self>,
        worktree: &WorktreeRow,
        menu: PopupMenu,
    ) -> PopupMenu {
        let mut menu = menu;
        if worktree.path.is_some() && !worktree.is_current && !worktree.prunable {
            let (open, row) = (this.clone(), worktree.clone());
            menu = menu.item(PopupMenuItem::new("Open here").on_click(move |_, _, cx| {
                open.update(cx, |this, cx| this.open_worktree(&row, cx))
                    .ok();
            }));
        }
        if let Some(path) = worktree.path.clone() {
            let copied = path.display().to_string();
            menu = menu.item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            }));
            if !worktree.is_main {
                menu = menu.separator().label("Manage");
                if worktree.locked {
                    let (unlock, path) = (this.clone(), path.clone());
                    menu = menu.item(PopupMenuItem::new("Unlock").on_click(move |_, _, cx| {
                        unlock
                            .update(cx, |this, cx| {
                                this.write_worktree(
                                    WorktreeWrite::Unlock { path: path.clone() },
                                    cx,
                                );
                            })
                            .ok();
                    }));
                } else {
                    let (lock, path) = (this.clone(), path.clone());
                    menu = menu.item(PopupMenuItem::new("Lock…").on_click(move |_, window, cx| {
                        lock.update(cx, |this, cx| this.lock_worktree(path.clone(), window, cx))
                            .ok();
                    }));
                }
            }
        }
        if worktree.prunable {
            let prune = this.clone();
            menu = menu.item(PopupMenuItem::new("Prune missing worktrees").on_click(
                move |_, _, cx| {
                    prune.update(cx, |this, cx| this.prune_worktrees(cx)).ok();
                },
            ));
        }
        if worktree.ours && !worktree.is_current && !worktree.prunable {
            let (remove, row) = (this.clone(), worktree.clone());
            menu = menu.item(PopupMenuItem::new("Remove…").on_click(move |_, _, cx| {
                remove
                    .update(cx, |this, cx| this.remove_worktree(&row, cx))
                    .ok();
            }));
        }
        menu
    }
}
