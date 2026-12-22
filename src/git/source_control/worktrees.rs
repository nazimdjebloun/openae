//! Worktrees from the panel: open one in this window, add one for a
//! branch, remove, lock, unlock and prune.
//!
//! Opening a worktree switches the window to its folder, as the project
//! switcher would: each worktree is its own project, with its own status,
//! tabs and layout. The one open here is never offered again.
//!
//! Adding asks for a branch (an existing one, a remote one, or a new name)
//! and a folder (beside the repo by default), then offers to open it.
//! Removing deletes the folder and always asks; a worktree with changes
//! asks a second time before they are thrown away.

use std::path::PathBuf;

use git::{WorktreeWrite, default_worktree_path, is_dirty_worktree};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, WeakEntity, Window};

use super::rows::WorktreeRow;
use super::{SourceControl, SourceControlEvent};
use crate::git::repo_store::{GitWrite, WriteFinished};
use crate::ui::{self, PromptField};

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

    /// The main worktree's folder, which new ones go beside.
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
        ui::text_prompt(
            window,
            cx,
            "Add a worktree",
            "Add worktree",
            vec![
                PromptField::new("Branch: an existing one, a remote one, or a new name")
                    .placeholder("feature/login")
                    .value(branch.unwrap_or_default()),
                PromptField::new("Folder (empty: beside the repo)")
                    .placeholder(default_worktree_path(&main, "branch").display().to_string())
                    .optional(),
            ],
            move |values, _, cx| {
                let mut values = values.into_iter();
                let branch = values.next().unwrap_or_default();
                let folder = values.next().filter(|folder| !folder.is_empty());
                let path =
                    folder.map_or_else(|| default_worktree_path(&main, &branch), PathBuf::from);
                this.update(cx, |this, cx| this.add_worktree_at(branch, path, cx))
                    .ok();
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

    /// Asks, then removes the worktree and deletes its folder; `force`
    /// throws its changes away too.
    pub fn remove_worktree(
        &mut self,
        worktree: &WorktreeRow,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = worktree.path.clone() else {
            return;
        };
        let name = worktree.name.clone();
        let (title, body, ok) = if force {
            (
                format!("Remove {name} and its changes?"),
                format!(
                    "{name} has uncommitted changes or untracked files. They are deleted with \
                     the folder and can't be brought back."
                ),
                "Remove anyway",
            )
        } else {
            (
                format!("Remove the worktree {name}?"),
                format!(
                    "This deletes the folder {}. The branch it has checked out stays.",
                    path.display()
                ),
                "Remove",
            )
        };
        let this = cx.weak_entity();
        ui::confirm(window, cx, title, body, ok, true, move |_, cx| {
            let write = WorktreeWrite::Remove {
                path: path.clone(),
                force,
            };
            this.update(cx, |this, cx| this.write_worktree(write, cx))
                .ok();
        });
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

    /// After a worktree write: offers to open a new worktree, and to force a
    /// remove refused for the worktree's changes.
    pub(super) fn worktree_written(
        &mut self,
        event: &WriteFinished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let GitWrite::Worktree(write) = &event.write else {
            return;
        };
        match (write, &event.error) {
            (WorktreeWrite::Add { path, .. }, None) => {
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
            (WorktreeWrite::Remove { path, force: false }, Some(error))
                if is_dirty_worktree(error) =>
            {
                let row = self.rows_worktree(path, cx);
                if let Some(row) = row {
                    self.repo
                        .update(cx, |repo, cx| repo.dismiss_write_error(cx));
                    self.remove_worktree(&row, true, window, cx);
                }
            }
            _ => {}
        }
    }

    /// The worktree row for `path`, as last built.
    fn rows_worktree(&self, path: &PathBuf, cx: &App) -> Option<WorktreeRow> {
        let rows = &self.list.read(cx).delegate().rows;
        rows.iter()
            .find_map(|row| match row {
                super::Row::Worktree(worktree) if worktree.path.as_ref() == Some(path) => {
                    Some(worktree.clone())
                }
                _ => None,
            })
            .or_else(|| {
                // Collapsed: build what removing needs from the path alone.
                Some(WorktreeRow {
                    path: Some(path.clone()),
                    name: path
                        .file_name()
                        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
                        .into(),
                    detail: Default::default(),
                    is_main: false,
                    is_current: false,
                    locked: false,
                    prunable: false,
                })
            })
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
        if !worktree.is_main && !worktree.is_current {
            let (remove, row) = (this.clone(), worktree.clone());
            menu = menu.item(
                PopupMenuItem::new("Remove…").on_click(move |_, window, cx| {
                    remove
                        .update(cx, |this, cx| this.remove_worktree(&row, false, window, cx))
                        .ok();
                }),
            );
        }
        menu
    }
}
