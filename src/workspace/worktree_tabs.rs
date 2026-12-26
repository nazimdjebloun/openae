//! The folders of a project in its window: which one is on show, the
//! Worktrees tab, and making and removing worktrees.
//!
//! A chat belongs to one of the folders, so opening one shows that folder.
//! Removing one is [`removal`]'s part.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dock::BasePanelView;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window};
use sessions::WorktreeSetup;

use super::Workspace;
use crate::chat::ChatPanel;
use crate::project_store::{Checkout, NewWorktree, ProjectStore, SetupEnd};
use crate::ui::{self, PromptField};
use crate::worktrees::{self, WorktreesEvent, WorktreesPanel, removal};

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
        // The tab stays until its new folder is read, and then goes there in
        // the same step ([`Self::carry_chat`]).
        self.chat_along = Some((checkout.id, conversation_id.to_owned()));
        self.chat_to_open = Some((checkout.project.clone(), conversation_id.to_owned()));
        self.open_checkout(checkout, window, cx);
    }

    /// Takes the tab of the chat that moved to `checkout` out of this folder
    /// and sets it aside for that one, which is shown next. The user sees one
    /// and the same tab stay where it is.
    pub(super) fn carry_chat(
        &mut self,
        checkout: &Checkout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.take_chat_out(checkout, window, cx) {
            self.keep_for(checkout.path.clone(), view);
        }
    }

    /// Takes the tab of the chat that moved to `checkout` out of its pane.
    pub(super) fn take_chat_out(
        &mut self,
        checkout: &Checkout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Arc<dyn BasePanelView>> {
        let (_, conversation) = self
            .chat_along
            .take()
            .filter(|(to, _)| *to == checkout.id)?;
        let tab = self
            .find_tab(cx, |chat: &ChatPanel| {
                chat.conversation_id() == conversation
            })
            // The user turned to something else meanwhile.
            .filter(|tab| self.active_panel == Some(*tab));
        let view = self.panel(tab?, cx)?;
        let chat = view.as_any().downcast_ref::<Entity<ChatPanel>>().cloned();
        if let Some(chat) = &chat {
            chat.update(cx, |chat, cx| chat.go_along(cx));
        }
        self.dock
            .update(cx, |dock, cx| crate::tab::remove(&view, dock, window, cx));
        self.active_panel = None;
        if let Some(chat) = &chat {
            chat.update(cx, |chat, _| chat.arrive());
        }
        Some(view)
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

    /// Shows the project's own folder. When another window does already, this
    /// one takes a folder that still has unfinished tabs here, or closes. A
    /// chat the user looks at stays in front of them.
    pub(super) fn show_project_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = window.window_handle().window_id();
        let Some(project) = self.project_id.clone() else {
            return;
        };
        let folders = self.projects.read(cx).checkouts(&project);
        let free =
            |folder: &&Checkout| crate::windows::window_on(folder.id, Some(here), cx).is_none();
        let next = folders
            .iter()
            .filter(free)
            .find(|folder| folder.is_main || self.kept.contains_key(&folder.path))
            .cloned();
        let chat = self
            .active_panel
            .and_then(|tab| self.panel(tab, cx))
            .and_then(|tab| tab.as_any().downcast_ref::<Entity<ChatPanel>>().cloned())
            .map(|chat| chat.read(cx).conversation_id().to_owned());
        self.chat_to_open = chat.clone().map(|chat| (project.clone(), chat));
        if let Some(next) = next {
            self.chat_along = chat.map(|chat| (next.id, chat));
            return self.show(&next, window, cx);
        }
        let main = folders.iter().find(|folder| folder.is_main);
        let other = main.and_then(|main| crate::windows::window_on(main.id, Some(here), cx));
        if let Some(other) = other {
            self.hand_chat_to(other, cx);
        }
        self.closing = true;
        window.defer(cx, move |window, cx| {
            window.remove_window();
            if let Some(other) = other {
                crate::windows::focus(other, cx);
            }
        });
    }

    /// Shows the folder `checkout` in a window of its own, or brings the one
    /// that does to the front.
    pub(crate) fn open_checkout_window(&self, checkout: &Checkout, cx: &mut Context<Self>) {
        let (settings, projects) = (self.settings.clone(), self.projects.clone());
        let checkout = checkout.clone();
        cx.defer(move |cx| {
            if let Some(shown) = crate::windows::window_on(checkout.id, None, cx) {
                return crate::windows::focus(shown, cx);
            }
            crate::app::open_checkout_window(settings, projects, &checkout, cx)
                .detach_and_log_err(cx);
        });
    }

    /// The folder at `path` in a window of its own.
    pub(crate) fn open_path_window(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = path.clone();
        let repo = cx.background_spawn(async move { git::folders_of_worktree(&folder) });
        cx.spawn_in(window, async move |this, cx| {
            let repo = repo.await;
            this.update_in(cx, |this, window, cx| {
                let opened = this
                    .projects
                    .update(cx, |store, cx| store.open_folder(&path, &repo, cx));
                match opened {
                    Ok(checkout) => this.open_checkout_window(&checkout, cx),
                    Err(message) => {
                        ui::alert_error(window, cx, "Couldn't open the folder", message, "OK");
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Whether the user turned to this window last, of those on its project.
    pub(super) fn turned_to_last(&self, window: &Window, cx: &App) -> bool {
        let Some(project) = &self.project_id else {
            return true;
        };
        let here = window.window_handle().window_id();
        crate::windows::window_for(project, None, cx).is_none_or(|window| window == here)
    }

    /// Whether this window is the one that acts on what happens in the chat:
    /// more than one can show the project, and all of them hear of it.
    pub(super) fn acts_for(&self, conversation_id: &str, window: &Window, cx: &App) -> bool {
        let Some(project) = &self.project_id else {
            return true;
        };
        let checkout = self.chats.read(cx).checkout_of(conversation_id);
        let here = window.window_handle().window_id();
        crate::windows::window_for(project, checkout, cx).is_none_or(|window| window == here)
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
                WorktreesEvent::OpenWindow(path) => this.open_path_window(path, window, cx),
                WorktreesEvent::OpenChat(chat) => this
                    .chats
                    .update(cx, |store, cx| store.open_conversation(&chat, cx)),
                WorktreesEvent::OpenPull(number) => {
                    let forge = this.repos[0].forge.clone();
                    this.open_pull_request(&forge, number, window, cx);
                }
                WorktreesEvent::RemoveAll(paths) => {
                    removal::ask_all(paths, &this.projects, window.window_handle(), cx);
                }
                WorktreesEvent::Stay(path) => removal::stay(&path, &this.projects, cx),
                WorktreesEvent::Remove(path) => this.ask_to_remove_worktree(&path, window, cx),
                WorktreesEvent::CleanUp(path) => {
                    removal::clean_up(&path, &this.projects, window.window_handle(), cx);
                }
                WorktreesEvent::New => this.new_worktree_dialog(None, window, cx),
                WorktreesEvent::Setup => this.worktree_setup_dialog(window, cx),
            });
        })
        .detach();
    }

    // Making one -----------------------------------------------------------------

    /// Asks what the worktree is for, then makes and shows it. The one way to
    /// ask for it, wherever it is asked from. `branch` fills the words in.
    pub(super) fn new_worktree_dialog(
        &mut self,
        branch: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(main) = self.project(cx).map(|project| project.path) else {
            return;
        };
        if !git::open(&main).ok().flatten().is_some() {
            window.push_notification(
                Notification::warning(
                    "This folder isn't a Git repository, so it can't have worktrees.",
                )
                .autohide(true),
                cx,
            );
            return;
        }
        let this = cx.weak_entity();
        let usual = worktrees::usual_folder(&main, "fix-login", cx);
        ui::text_prompt(
            window,
            cx,
            "New worktree",
            "Create and open",
            vec![
                PromptField::new("What it is for, or a branch")
                    .placeholder("fix login, or feature/login")
                    .value(branch.unwrap_or_default()),
                PromptField::new("Folder")
                    .placeholder(usual.display().to_string())
                    .optional(),
            ],
            move |values, window, cx| {
                let mut values = values.into_iter();
                let text = values.next().unwrap_or_default();
                let folder = values
                    .next()
                    .filter(|folder| !folder.is_empty())
                    .map(PathBuf::from);
                let what = NewWorktree::Typed { text, folder };
                this.update(cx, |this, cx| this.make_worktree(what, window, cx))
                    .ok();
            },
        );
    }

    fn make_worktree(&mut self, what: NewWorktree, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project_id.clone() else {
            return;
        };
        let chosen = self.settings.read(cx).settings().chosen_worktree_folder();
        let made = self.projects.update(cx, |projects, cx| {
            projects.make_worktree(&project, what, chosen, cx)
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
        // Showing another folder keeps what was unfinished in this one.
        self.kept.remove(path);
    }

    /// The projects of the whole app.
    pub(crate) fn project_store(&self) -> &Entity<ProjectStore> {
        &self.projects
    }
}
