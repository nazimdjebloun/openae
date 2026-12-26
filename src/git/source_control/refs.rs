//! What the panel does besides files: stashes, tags, the reflog and the
//! remotes. Each goes through the store; whatever loses work, or touches a
//! remote for everyone, asks first.
//!
//! Local and remote stay apart: deleting a tag here says it stays on the
//! remote, and deleting it on a remote is its own action.

use git::{BranchWrite, CommitId, RemoteWrite, StashWrite, SyncWrite, TagWrite, read_reflog};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, SharedString, WeakEntity, Window, div};

use super::rows::{StashRow, TagRow};
use super::{SourceControl, SourceControlEvent};
use crate::git::repo_store::GitWrite;
use crate::ui::InteractionExt as _;
use crate::ui::tokens;
use crate::ui::{self, PromptField, color, radius, space, text, tight};
use crate::when::{ago, unix_now};

/// Reflog entries shown.
const REFLOG_LIMIT: usize = 300;

impl SourceControl {
    fn git(&self, write: GitWrite, cx: &mut Context<Self>) {
        self.repo.update(cx, |repo, cx| repo.write(write, cx));
    }

    /// `origin` if there is one, else the first remote.
    fn default_remote(&self, cx: &App) -> Option<String> {
        let info = self.repo.read(cx).info()?;
        info.remotes
            .iter()
            .find(|remote| remote.name == "origin")
            .or_else(|| info.remotes.first())
            .map(|remote| remote.name.clone())
    }

    fn remote_names(&self, cx: &App) -> Vec<String> {
        self.repo.read(cx).info().map_or_else(Vec::new, |info| {
            info.remotes
                .iter()
                .map(|remote| remote.name.clone())
                .collect()
        })
    }

    // Stashes.

    /// Asks for an optional message, then stashes every change, untracked
    /// files too.
    pub fn stash_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_repo(cx) {
            return;
        }
        let this = cx.weak_entity();
        ui::text_prompt(
            window,
            cx,
            "Stash all changes",
            "Stash",
            vec![
                PromptField::new("Message (optional)")
                    .placeholder("What you were doing")
                    .optional(),
            ],
            move |values, _, cx| {
                let message = values.into_iter().next().filter(|value| !value.is_empty());
                this.update(cx, |this, cx| {
                    this.git(
                        GitWrite::Stash(StashWrite::Push {
                            message,
                            include_untracked: true,
                        }),
                        cx,
                    );
                })
                .ok();
            },
        );
    }

    /// Puts a stash's changes back; `pop` drops it once that worked.
    pub fn apply_stash(&mut self, commit: CommitId, pop: bool, cx: &mut Context<Self>) {
        self.git(GitWrite::Stash(StashWrite::Apply { commit, pop }), cx);
    }

    /// Asks, then pops: applying can conflict with uncommitted work, and
    /// the stash is dropped as soon as the apply succeeds.
    pub fn pop_stash(&mut self, commit: CommitId, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        ui::confirm(
            window,
            cx,
            "Pop this stash?",
            "Its changes are applied to your working tree like Apply, and \
             the stash is then dropped. If your uncommitted changes \
             conflict with it, git will say so.",
            "Pop",
            false,
            move |_, cx| {
                this.update(cx, |this, cx| this.apply_stash(commit, true, cx))
                    .ok();
            },
        );
    }

    /// Asks, then throws a stash away.
    pub fn drop_stash(&mut self, commit: CommitId, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        ui::confirm(
            window,
            cx,
            "Drop this stash?",
            "Its changes are lost. This can't be undone.",
            "Drop",
            true,
            move |_, cx| {
                this.update(cx, |this, cx| {
                    this.git(GitWrite::Stash(StashWrite::Drop { commit }), cx);
                })
                .ok();
            },
        );
    }

    pub(super) fn stash_menu(
        this: &WeakEntity<Self>,
        stash: &StashRow,
        menu: PopupMenu,
    ) -> PopupMenu {
        let commit = stash.commit;
        let (apply, pop, show, drop) = (this.clone(), this.clone(), this.clone(), this.clone());
        menu.item(PopupMenuItem::new("Apply").on_click(move |_, _, cx| {
            apply
                .update(cx, |this, cx| this.apply_stash(commit, false, cx))
                .ok();
        }))
        .item(
            PopupMenuItem::new("Pop (apply and drop)…").on_click(move |_, window, cx| {
                pop.update(cx, |this, cx| this.pop_stash(commit, window, cx))
                    .ok();
            }),
        )
        .item(
            PopupMenuItem::new("Show changes").on_click(move |_, _, cx| {
                show.update(cx, |_, cx| cx.emit(SourceControlEvent::ShowCommit(commit)))
                    .ok();
            }),
        )
        .label("Remove")
        .item(PopupMenuItem::new("Drop…").on_click(move |_, window, cx| {
            drop.update(cx, |this, cx| this.drop_stash(commit, window, cx))
                .ok();
        }))
    }

    // Tags.

    /// Asks for a name and an optional message (which makes it annotated),
    /// then tags `target` (`HEAD` when `None`).
    pub fn create_tag(
        &mut self,
        target: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.has_repo(cx) {
            return;
        }
        let this = cx.weak_entity();
        let title = match &target {
            Some(target) => format!("Tag {}", short(target)),
            None => "Tag HEAD".to_owned(),
        };
        ui::text_prompt(
            window,
            cx,
            title,
            "Create tag",
            vec![
                PromptField::new("Name").placeholder("v1.0.0"),
                PromptField::new("Message (makes an annotated tag)")
                    .placeholder("Leave empty for a lightweight tag")
                    .optional(),
            ],
            move |values, _, cx| {
                let mut values = values.into_iter();
                let name = values.next().unwrap_or_default();
                let message = values.next().filter(|value| !value.is_empty());
                let write = TagWrite::Create {
                    name,
                    target: target.clone(),
                    message,
                };
                this.update(cx, |this, cx| this.git(GitWrite::Tag(write), cx))
                    .ok();
            },
        );
    }

    /// Pushes one tag, or all of them, to the default remote.
    pub fn push_tags(&mut self, tag: Option<String>, cx: &mut Context<Self>) {
        let Some(remote) = self.default_remote(cx) else {
            return;
        };
        self.repo.update(cx, |repo, cx| {
            repo.sync(SyncWrite::PushTags { remote, tag }, cx);
        });
    }

    /// Asks, then deletes the local tag only.
    pub fn delete_tag(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (this, name) = (cx.weak_entity(), name.to_owned());
        ui::confirm(
            window,
            cx,
            format!("Delete the tag {name}?"),
            "This deletes it here only. If it was pushed, it stays on the remote: delete it \
             there separately.",
            "Delete",
            true,
            move |_, cx| {
                let write = TagWrite::Delete { name: name.clone() };
                this.update(cx, |this, cx| this.git(GitWrite::Tag(write), cx))
                    .ok();
            },
        );
    }

    /// Asks, then deletes the tag on the default remote; the local one
    /// stays.
    pub fn delete_remote_tag(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self.default_remote(cx) else {
            return;
        };
        let (repo, name) = (self.repo.downgrade(), name.to_owned());
        ui::confirm(
            window,
            cx,
            format!("Delete the tag {name} on {remote}?"),
            format!("This deletes it on {remote} for everyone who uses it. Your local tag stays."),
            "Delete on remote",
            true,
            move |_, cx| {
                let write = SyncWrite::DeleteRemote {
                    remote: remote.clone(),
                    name: name.clone(),
                    tag: true,
                };
                repo.update(cx, |repo, cx| {
                    repo.sync(write, cx);
                })
                .ok();
            },
        );
    }

    pub(super) fn tag_menu(this: &WeakEntity<Self>, tag: &TagRow, menu: PopupMenu) -> PopupMenu {
        let name = tag.name.to_string();
        let mut menu = menu;
        if let Some(commit) = tag.commit {
            let show = this.clone();
            menu = menu.item(PopupMenuItem::new("Show commit").on_click(move |_, _, cx| {
                show.update(cx, |_, cx| cx.emit(SourceControlEvent::ShowCommit(commit)))
                    .ok();
            }));
        }
        let (push, delete, delete_remote) = (this.clone(), this.clone(), this.clone());
        let (push_name, delete_name, remote_name) = (name.clone(), name.clone(), name);
        menu.item(PopupMenuItem::new("Push tag").on_click(move |_, _, cx| {
            push.update(cx, |this, cx| this.push_tags(Some(push_name.clone()), cx))
                .ok();
        }))
        .label("Delete")
        .item(
            PopupMenuItem::new("Delete locally…").on_click(move |_, window, cx| {
                delete
                    .update(cx, |this, cx| this.delete_tag(&delete_name, window, cx))
                    .ok();
            }),
        )
        .item(
            PopupMenuItem::new("Delete on the remote…").on_click(move |_, window, cx| {
                delete_remote
                    .update(cx, |this, cx| {
                        this.delete_remote_tag(&remote_name, window, cx)
                    })
                    .ok();
            }),
        )
    }

    // The reflog.

    /// Reads `HEAD`'s reflog, then shows it in a dialog: a click on an entry
    /// shows its commit; each can get a branch, to bring lost work back.
    pub fn show_reflog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.repo.read(cx).info().cloned() else {
            return;
        };
        let read = cx.background_spawn(async move { read_reflog(&info, REFLOG_LIMIT) });
        let this = cx.weak_entity();
        let window_handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let entries = read.await;
            window_handle
                .update(cx, |_, window, cx| {
                    open_reflog(this, entries, window, cx);
                })
                .ok();
        })
        .detach();
    }

    /// Asks for a name, then makes a branch at `commit` (without switching).
    pub fn branch_at(&mut self, commit: CommitId, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        ui::text_prompt(
            window,
            cx,
            format!("Branch at {}", commit.short()),
            "Create branch",
            vec![PromptField::new("Name").placeholder("recovered")],
            move |values, _, cx| {
                let name = values.into_iter().next().unwrap_or_default();
                let write = BranchWrite::Create {
                    name,
                    start: Some(commit.hex()),
                    switch: false,
                };
                this.update(cx, |this, cx| this.git(GitWrite::Branch(write), cx))
                    .ok();
            },
        );
    }

    // Remotes.

    /// Asks for a name and URL, then adds the remote.
    pub fn add_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let name = if self.remote_names(cx).is_empty() {
            "origin"
        } else {
            ""
        };
        ui::text_prompt(
            window,
            cx,
            "Add a remote",
            "Add remote",
            vec![
                PromptField::new("Name").placeholder("upstream").value(name),
                PromptField::new("URL").placeholder("https://github.com/owner/repo.git"),
            ],
            move |values, _, cx| {
                let mut values = values.into_iter();
                let (name, url) = (
                    values.next().unwrap_or_default(),
                    values.next().unwrap_or_default(),
                );
                this.update(cx, |this, cx| {
                    this.git(GitWrite::Remote(RemoteWrite::Add { name, url }), cx);
                })
                .ok();
            },
        );
    }

    /// Asks for `name`'s new name and URL, then changes what changed.
    pub fn edit_remote(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = self
            .repo
            .read(cx)
            .info()
            .and_then(|info| info.remotes.iter().find(|remote| remote.name == name))
            .and_then(|remote| remote.fetch.as_ref())
            .map(|url| url.url.clone())
            .unwrap_or_default();
        let (this, old_name, old_url) = (cx.weak_entity(), name.to_owned(), url.clone());
        ui::text_prompt(
            window,
            cx,
            format!("Edit the remote {name}"),
            "Save",
            vec![
                PromptField::new("Name").value(name),
                PromptField::new("URL").value(url),
            ],
            move |values, _, cx| {
                let mut values = values.into_iter();
                let (name, url) = (
                    values.next().unwrap_or_default(),
                    values.next().unwrap_or_default(),
                );
                this.update(cx, |this, cx| {
                    if url != old_url {
                        let write = RemoteWrite::SetUrl {
                            name: old_name.clone(),
                            url,
                        };
                        this.git(GitWrite::Remote(write), cx);
                    }
                    if name != old_name {
                        let write = RemoteWrite::Rename {
                            from: old_name.clone(),
                            to: name,
                        };
                        this.git(GitWrite::Remote(write), cx);
                    }
                })
                .ok();
            },
        );
    }

    /// Asks, then removes the remote.
    pub fn remove_remote(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (this, name) = (cx.weak_entity(), name.to_owned());
        ui::confirm(
            window,
            cx,
            format!("Remove the remote {name}?"),
            format!(
                "openAE forgets {name} and its remote branches; branches that track it stop \
                 tracking anything. Nothing changes on {name} itself."
            ),
            "Remove",
            true,
            move |_, cx| {
                let write = RemoteWrite::Remove { name: name.clone() };
                this.update(cx, |this, cx| this.git(GitWrite::Remote(write), cx))
                    .ok();
            },
        );
    }

    /// The panel header's menu: what has no row of its own.
    pub fn header_menu(this: WeakEntity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let remotes = this
            .upgrade()
            .map(|panel| panel.read(cx).remote_names(cx))
            .unwrap_or_default();
        let item =
            |label: &'static str,
             act: fn(&mut SourceControl, &mut Window, &mut Context<SourceControl>)| {
                let this = this.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    this.update(cx, |panel, cx| act(panel, window, cx)).ok();
                })
            };
        let mut menu = menu
            .label("Repository")
            .item(item("Stash all changes…", |panel, window, cx| {
                panel.stash_changes(window, cx);
            }))
            .item(item("Create tag…", |panel, window, cx| {
                panel.create_tag(None, window, cx);
            }))
            .item(item("Reflog…", |panel, window, cx| {
                panel.show_reflog(window, cx)
            }))
            .separator()
            .label("Worktrees")
            .item(item("New worktree…", |_, _, cx| {
                cx.emit(SourceControlEvent::NewWorktree(None));
            }))
            .item(item("Prune missing worktrees", |panel, _, cx| {
                panel.prune_worktrees(cx)
            }))
            .separator()
            .label("Remotes")
            .item(item("Add remote…", |panel, window, cx| {
                panel.add_remote(window, cx)
            }));
        for remote in remotes {
            let (edit, remove) = (this.clone(), this.clone());
            let (edit_name, remove_name) = (remote.clone(), remote.clone());
            menu = menu
                .item(
                    PopupMenuItem::new(format!("Edit remote {remote}…")).on_click(
                        move |_, window, cx| {
                            edit.update(cx, |panel, cx| panel.edit_remote(&edit_name, window, cx))
                                .ok();
                        },
                    ),
                )
                .item(
                    PopupMenuItem::new(format!("Remove remote {remote}…")).on_click(
                        move |_, window, cx| {
                            remove
                                .update(cx, |panel, cx| {
                                    panel.remove_remote(&remove_name, window, cx);
                                })
                                .ok();
                        },
                    ),
                );
        }
        menu
    }
}

/// A commit id, or the first 7 characters of one.
fn short(target: &str) -> &str {
    if target.len() == 40 && target.chars().all(|c| c.is_ascii_hexdigit()) {
        &target[..7]
    } else {
        target
    }
}

/// The reflog dialog.
fn open_reflog(
    panel: WeakEntity<SourceControl>,
    entries: Result<Vec<git::ReflogEntry>, git::GitError>,
    window: &mut Window,
    cx: &mut App,
) {
    let now = unix_now();
    let rows: std::rc::Rc<Vec<(CommitId, SharedString, SharedString, SharedString)>> =
        std::rc::Rc::new(match &entries {
            Ok(entries) => entries
                .iter()
                .map(|entry| {
                    (
                        entry.commit,
                        entry.commit.short().into(),
                        entry.message.clone().into(),
                        ago(now - entry.moved.seconds).into(),
                    )
                })
                .collect(),
            Err(_) => Vec::new(),
        });
    let problem: Option<SharedString> = entries.err().map(|err| err.to_string().into());
    window.open_dialog(cx, move |dialog, _, _| {
        let list = v_flex()
            .id("reflog-list")
            .max_h(tokens::git::REFLOG_HEIGHT)
            .overflow_y_scroll()
            .children(problem.clone().map(|problem| {
                div()
                    .text_size(text::sm())
                    .text_color(color::danger())
                    .child(problem)
            }))
            .when(rows.is_empty() && problem.is_none(), |list| {
                list.child(
                    div()
                        .text_size(text::sm())
                        .text_color(color::text_tertiary())
                        .child("HEAD hasn't moved yet."),
                )
            })
            .children(
                rows.iter()
                    .enumerate()
                    .map(|(ix, (commit, id, message, when))| {
                        let (show, branch, commit) = (panel.clone(), panel.clone(), *commit);
                        h_flex()
                            .id(("reflog-row", ix))
                            .group("reflog-row")
                            .gap(space::s2())
                            .px(space::s2())
                            .py(tight::XS)
                            .rounded(radius::SM)
                            .items_center()
                            .clickable_row()
                            .text_size(text::sm())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(color::text_tertiary())
                                    .child(id.clone()),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(message.clone()))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(text::xs())
                                    .text_color(color::text_tertiary())
                                    .child(when.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .invisible()
                                    .group_hover("reflog-row", |style| style.visible())
                                    .child(
                                        ui::icon_button(
                                            ("reflog-branch", ix),
                                            gpui_kit::assets::IconName::GitBranchPlus,
                                            "Create a branch here…",
                                        )
                                        .on_click(
                                            move |_, window, cx| {
                                                cx.stop_propagation();
                                                window.close_dialog(cx);
                                                branch
                                                    .update(cx, |panel, cx| {
                                                        panel.branch_at(commit, window, cx)
                                                    })
                                                    .ok();
                                            },
                                        ),
                                    ),
                            )
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                show.update(cx, |_, cx| {
                                    cx.emit(SourceControlEvent::ShowCommit(commit))
                                })
                                .ok();
                            })
                    }),
            );
        ui::styled_dialog(dialog, 560.).child(ui::dialog_frame(
            "Reflog: where HEAD has been".into(),
            Some("Every position HEAD has taken, newest first.".into()),
            list,
            ui::dialog_secondary_button("reflog-close", "Close", |_, window, cx| {
                window.close_dialog(cx);
            }),
            |_, window, cx| window.close_dialog(cx),
        ))
    });
}

impl SourceControl {
    /// Continues or skips the operation in progress; aborting asks first,
    /// since resolved conflicts are lost.
    pub fn step_operation(
        &mut self,
        operation: git::Operation,
        step: git::OperationStep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use git::{Operation, OperationStep};
        if step != OperationStep::Abort || operation == Operation::Bisect {
            self.git(GitWrite::Operation(operation, step), cx);
            return;
        }
        let what = match operation {
            Operation::Merge => "merge",
            Operation::Rebase { .. } => "rebase",
            Operation::CherryPick => "cherry-pick",
            Operation::Revert => "revert",
            Operation::ApplyMailbox => "patch series",
            Operation::Bisect => "bisect",
        };
        let this = cx.weak_entity();
        ui::confirm(
            window,
            cx,
            format!("Abort the {what}?"),
            format!(
                "The branch and files go back to how they were before the {what} started. \
                 Conflicts you resolved since are lost."
            ),
            "Abort",
            true,
            move |_, cx| {
                this.update(cx, |this, cx| {
                    this.git(GitWrite::Operation(operation, step), cx);
                })
                .ok();
            },
        );
    }
}
