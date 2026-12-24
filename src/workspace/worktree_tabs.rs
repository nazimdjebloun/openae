//! The folders of a project in its window: which one is on show, the
//! Worktrees tab, and making and removing worktrees.
//!
//! A chat belongs to one of the folders, so opening one shows that folder.
//! Removing one is [`removal`]'s part.

use std::path::Path;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dock::PanelId;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window};
use sessions::WorktreeSetup;

use super::Workspace;
use crate::chat::ChatPanel;
use crate::project_store::{Checkout, ProjectStore, SetupEnd};
use crate::ui::{self, PromptField};
use crate::worktrees::{WorktreesEvent, WorktreesPanel, removal};

impl Workspace {
    // Which folder is on show --------------------------------------------------

    /// A chat is to be opened: its tab, in the folder it works in. One whose
    /// folder is gone opens here, to be read.
    pub(super) fn chat_opened(
        &mut self,
        conversation_id: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let elsewhere = self
            .folder_of_chat(conversation_id, cx)
            .filter(ProjectStore::is_there);
        if let Some(checkout) = elsewhere {
            self.chat_to_open = Some((checkout.project.clone(), conversation_id.to_owned()));
            self.open_checkout(checkout, window, cx);
            return;
        }
        self.open_chat_tab(conversation_id.to_owned(), title.to_owned(), window, cx);
    }

    /// The folder a chat works in, when that isn't the one on show.
    fn folder_of_chat(&self, conversation_id: &str, cx: &App) -> Option<Checkout> {
        let shown = self.checkout.as_ref()?.id;
        let checkout = self.chats.read(cx).checkout_of(conversation_id)?;
        self.projects
            .read(cx)
            .checkout(checkout)
            .filter(|checkout| checkout.id != shown && !checkout.removed)
    }

    /// A chat got another folder. The window goes along when the user is on
    /// its tab; otherwise they stay where they are.
    pub(super) fn chat_moved(
        &mut self,
        conversation_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.find_tab(cx, |chat: &ChatPanel| {
            chat.conversation_id() == conversation_id
        });
        let (Some(tab), Some(checkout)) = (tab, self.folder_of_chat(conversation_id, cx)) else {
            return cx.notify();
        };
        if self.active_panel != Some(tab) {
            return cx.notify();
        }
        self.take_chat_along(tab, window, cx);
        self.chat_to_open = Some((checkout.project.clone(), conversation_id.to_owned()));
        self.open_checkout(checkout, window, cx);
    }

    /// Takes a chat's tab out of this folder. The chat goes on.
    fn take_chat_along(&mut self, tab: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panel(tab, cx) else {
            return;
        };
        if let Some(chat) = view.as_any().downcast_ref::<Entity<ChatPanel>>() {
            chat.update(cx, |chat, cx| chat.go_along(cx));
        }
        self.dock
            .update(cx, |dock, cx| crate::tab::remove(&view, dock, window, cx));
        self.active_panel = None;
    }

    /// Whether the worktree on show was removed.
    pub(super) fn worktree_is_gone(&self, cx: &App) -> bool {
        self.checkout.as_ref().is_some_and(|shown| {
            let now = self.projects.read(cx).checkout(shown.id);
            !shown.is_main && now.is_none_or(|now| now.removed)
        })
    }

    /// Looks whether the worktree on show is still there. The project's own
    /// folder has [`ProjectStore::look_at_folders`].
    pub(super) fn look_at_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.checkout.clone().filter(|shown| !shown.is_main) else {
            return;
        };
        let folder = shown.path.clone();
        let there = cx.background_spawn(async move { folder.is_dir() });
        cx.spawn_in(window, async move |this, cx| {
            if there.await {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                if this.checkout.as_ref().map(|now| now.id) != Some(shown.id) {
                    return;
                }
                this.show_project_folder(window, cx);
                let words = format!(
                    "The worktree {} isn't there any more, so this is the project folder.",
                    shown.name()
                );
                window.push_notification(Notification::warning(words).autohide(true), cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows the project's own folder.
    pub(super) fn show_project_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let main = self
            .project_id
            .as_ref()
            .and_then(|id| self.projects.read(cx).main_checkout(id));
        if let Some(main) = main {
            self.show(&main, window, cx);
        }
    }

    // The tab --------------------------------------------------------------------

    /// Turns to the Worktrees tab, or opens it. There is only one.
    pub(super) fn open_worktrees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_id.is_none()
            || self.missing.is_some()
            || self.turn_to(window, cx, |_: &WorktreesPanel| true)
        {
            return;
        }
        let panel = self.worktrees_builder()(window, cx);
        self.watch_worktrees(&panel, window, cx);
        self.open_tab(panel, window, cx);
    }

    /// Makes the tab, now or when a saved layout has it.
    pub(super) fn worktrees_builder(
        &self,
    ) -> impl Fn(&mut Window, &mut App) -> Entity<WorktreesPanel> + use<> {
        let project = self
            .checkout
            .as_ref()
            .map(|checkout| checkout.project.clone());
        let shown = self.root.clone();
        let (projects, chats) = (self.projects.clone(), self.chats.clone());
        let forge = self.repos[0].forge.clone();
        move |window, cx| {
            cx.new(|cx| {
                WorktreesPanel::new(
                    project.clone(),
                    shown.clone(),
                    projects.clone(),
                    chats.clone(),
                    forge.clone(),
                    window,
                    cx,
                )
            })
        }
    }

    pub(super) fn watch_worktrees(
        &mut self,
        panel: &Entity<WorktreesPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.watch_panel(panel, cx);
        cx.subscribe_in(panel, window, |_, _, event: &WorktreesEvent, window, cx| {
            // After this event: showing another folder takes the tab away.
            let event = event.clone();
            cx.defer_in(window, move |this, window, cx| match event {
                WorktreesEvent::Open(path) => this.open_path(path, window, cx),
                WorktreesEvent::Remove(path) => this.ask_to_remove_worktree(&path, window, cx),
                WorktreesEvent::CleanUp(path) => {
                    removal::clean_up(&path, &this.projects, window.window_handle(), cx);
                }
                WorktreesEvent::New => this.new_worktree_dialog(window, cx),
                WorktreesEvent::Setup => this.worktree_setup_dialog(window, cx),
            });
        })
        .detach();
    }

    // Making one -----------------------------------------------------------------

    /// Asks what the worktree is for, then makes and shows it.
    pub(super) fn new_worktree_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        ui::text_prompt(
            window,
            cx,
            "New worktree",
            "Create",
            vec![
                PromptField::new("What it is for, which names its folder and branch")
                    .placeholder("fix login"),
            ],
            move |values, window, cx| {
                let words = values.into_iter().next().unwrap_or_default();
                this.update(cx, |this, cx| this.make_worktree(&words, window, cx))
                    .ok();
            },
        );
    }

    fn make_worktree(&mut self, words: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project_id.clone() else {
            return;
        };
        let chosen = self.settings.read(cx).settings().chosen_worktree_folder();
        let made = self.projects.update(cx, |projects, cx| {
            projects.make_worktree(&project, words, chosen, cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            this.update_in(cx, |this, window, cx| match made {
                Ok(made) => {
                    this.warn_not_copied(&made.not_copied, window, cx);
                    this.run_worktree_setup(&made.checkout, window, cx);
                    this.open_checkout(made.checkout, window, cx);
                }
                Err(error) => {
                    ui::alert_error(window, cx, "Couldn't make the worktree", error, "OK");
                }
            })
            .ok();
        })
        .detach();
    }

    /// One was made at `path` from the Git panel or for a pull request: it is
    /// openAE's own, and gets what the others get.
    pub(super) fn worktree_made(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project_id.clone() else {
            return;
        };
        let (checkout, copied) = self.projects.update(cx, |projects, cx| {
            let checkout = projects.take_made(&project, path, cx);
            let copied = projects.copy_into(&checkout, cx);
            (checkout, copied)
        });
        cx.spawn_in(window, async move |this, cx| {
            let not_copied = copied.await;
            this.update_in(cx, |this, window, cx| {
                this.warn_not_copied(&not_copied, window, cx);
                this.run_worktree_setup(&checkout, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn warn_not_copied(&self, files: &[String], window: &mut Window, cx: &mut Context<Self>) {
        if !files.is_empty() {
            let words = format!(
                "Not everything could be copied into the worktree: {}",
                files.join(", ")
            );
            window.push_notification(Notification::warning(words), cx);
        }
    }

    /// Runs the project's setup command in a new worktree. The Worktrees tab
    /// says so meanwhile; only a failure is worth a notice.
    fn run_worktree_setup(
        &mut self,
        checkout: &Checkout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ended = self
            .projects
            .update(cx, |projects, cx| projects.run_setup(checkout, cx));
        let Some(ended) = ended else {
            return;
        };
        let name = checkout.name();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(SetupEnd::Failed(said)) = ended.recv().await {
                this.update_in(cx, |_, window, cx| {
                    let notice = Notification::warning(said)
                        .title(format!("The setup command failed in {name}"));
                    window.push_notification(notice, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Asks what the project's new worktrees need.
    pub(super) fn worktree_setup_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project_id.clone() else {
            return;
        };
        let projects = self.projects.clone();
        let now = projects.read(cx).worktree_setup(&project);
        ui::text_prompt(
            window,
            cx,
            "What a new worktree gets",
            "Save",
            vec![
                PromptField::new("Files Git ignores to copy from the project folder")
                    .placeholder(".env*, config/local.json")
                    .value(now.copy.join(", "))
                    .optional(),
                PromptField::new("Command to run in it")
                    .placeholder("npm install")
                    .value(now.command)
                    .optional(),
            ],
            move |values, _, cx| {
                let mut values = values.into_iter();
                let copy = values
                    .next()
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect();
                let command = values.next().unwrap_or_default();
                projects.update(cx, |projects, cx| {
                    projects.set_worktree_setup(&project, WorktreeSetup { copy, command }, cx);
                });
            },
        );
    }

    // Removing one ---------------------------------------------------------------

    /// Asks whether the worktree at `path` goes, with what would be lost.
    pub(super) fn ask_to_remove_worktree(
        &mut self,
        path: &Path,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        removal::ask(path, &self.projects, window.window_handle(), cx);
    }

    /// How many tabs of the folder at `path` hold something unfinished. What
    /// runs in its terminals is counted apart.
    pub(crate) fn unfinished_in(&self, path: &Path, cx: &App) -> usize {
        if path == self.root {
            self.unfinished_tabs(cx)
        } else {
            self.kept.get(path).map_or(0, |kept| kept.tabs.len())
        }
    }

    /// The worktree at `path` is about to go, with its tabs.
    pub(crate) fn leave_folder(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if path == self.root {
            self.show_project_folder(window, cx);
        }
        self.kept.remove(path);
    }

    /// The projects of the whole app.
    pub(crate) fn project_store(&self) -> &Entity<ProjectStore> {
        &self.projects
    }
}
