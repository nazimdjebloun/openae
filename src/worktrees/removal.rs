//! Removing a worktree: it is asked first, with what would be lost for good,
//! then all that runs in it ends, and only then is the folder deleted.
//!
//! The question can be asked in any window. The one that shows the project,
//! if one does, leaves the folder before it goes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use git::AtStake;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::{AnyWindowHandle, App, AsyncApp, Entity, SharedString, Window};
use host::log::LogErr as _;

use crate::chat::at_work;
use crate::chat::store::{ChatStore, FolderChats};
use crate::project_store::{Checkout, ProjectStore};
use crate::workspace::Workspace;
use crate::{browser, terminals, ui, windows};

/// A worktree that may go.
#[derive(Clone)]
struct Removal {
    /// Its folder, as openAE writes it.
    path: PathBuf,
    /// What openAE knows of it, if anything.
    checkout: Option<Checkout>,
    /// The main folder of its project. One openAE doesn't know has none.
    main: Option<PathBuf>,
    projects: Entity<ProjectStore>,
    /// Where the user is asked and told.
    window: AnyWindowHandle,
}

/// Asks in `window` whether the worktree at `path` goes, and has it go.
pub(crate) fn ask(
    path: &Path,
    projects: &Entity<ProjectStore>,
    window: AnyWindowHandle,
    cx: &mut App,
) {
    let known = projects.read(cx);
    if known.is_removing(path) {
        return;
    }
    let removal = Removal::of(path, projects, window, cx);
    if removal.main.as_ref() == Some(&removal.path) {
        return;
    }
    let folder = removal.path.clone();
    let read = cx.background_spawn(async move { git::worktree_at_stake(&folder) });
    cx.spawn(async move |cx| match read.await {
        Ok(at_stake) => cx.update(|cx| removal.confirm(at_stake, None, cx)),
        Err(error) => removal.say(cx, move |window, cx| {
            let title = "Couldn't look at the worktree";
            ui::alert_error(window, cx, title, error.to_string(), "OK");
        }),
    })
    .detach();
}

/// Forgets the worktree at `path`, whose folder is gone. Its chats stay.
pub(crate) fn clean_up(
    path: &Path,
    projects: &Entity<ProjectStore>,
    window: AnyWindowHandle,
    cx: &mut App,
) {
    let removal = Removal::of(path, projects, window, cx);
    let (folder, main) = (removal.path.clone(), removal.main.clone());
    cx.spawn(async move |cx| {
        let there = smol::unblock(move || {
            let there = folder.exists();
            if let Some(main) = main.filter(|_| !there) {
                // Git may have forgotten it already.
                git::remove_worktree(&main, &folder).ok();
            }
            there
        })
        .await;
        if there {
            return removal.say(cx, |window, cx| {
                let why = "The folder is there again.";
                ui::alert_error(window, cx, "Couldn't clean up", why, "OK");
            });
        }
        cx.update(|cx| {
            removal.forget(cx);
            removal.in_workspace(cx, |workspace, _, cx| workspace.refresh_repos(cx));
        });
    })
    .detach();
}

impl Removal {
    fn of(path: &Path, projects: &Entity<ProjectStore>, window: AnyWindowHandle, cx: &App) -> Self {
        let known = projects.read(cx);
        // The views that read Git may spell it differently.
        let checkout = known.worktree_at(path);
        Self {
            path: checkout.as_ref().map_or_else(
                || projects::normalize_path(path),
                |checkout| checkout.path.clone(),
            ),
            main: checkout
                .as_ref()
                .and_then(|checkout| known.listed_or_removed(&checkout.project))
                .map(|project| project.path),
            checkout,
            projects: projects.clone(),
            window,
        }
    }

    fn name(&self) -> SharedString {
        projects::folder_name(&self.path).into()
    }

    /// Does `what` in the window the user is asked in, unless it is closed.
    fn say(&self, cx: &mut AsyncApp, what: impl FnOnce(&mut Window, &mut App)) {
        self.window
            .update(cx, |_, window, cx| what(window, cx))
            .log_err("worktrees", "say how removing a worktree went");
    }

    /// The chats of its project, while they are in memory.
    fn chats(&self, cx: &App) -> Option<Entity<ChatStore>> {
        at_work::store_of(self.main.as_ref()?, cx)
    }

    /// Does `what` in the workspace that shows its project, if one does. Not
    /// from inside that window.
    fn in_workspace<R>(
        &self,
        cx: &mut App,
        what: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
    ) -> Option<R> {
        let project = &self.checkout.as_ref()?.project;
        let window = windows::window_showing(project, None, cx)?;
        let workspace = windows::workspace_in(window, cx)?;
        window
            .update(cx, |_, window, cx| {
                workspace.update(cx, |workspace, cx| what(workspace, window, cx))
            })
            .ok()?
            .ok()
    }

    /// Asks whether it goes. `at_stake` is what the words name of its files,
    /// and `first` what they begin with.
    fn confirm(&self, at_stake: AtStake, first: Option<&str>, cx: &mut App) {
        let ends = self.ends(cx);
        let words = words_of_loss(&self.path, &at_stake, &ends);
        let words = first.map_or_else(|| words.clone(), |first| format!("{first}\n\n{words}"));
        let title = format!("Remove {}?", self.name());
        let removal = self.clone();
        self.window
            .update(cx, |_, window, cx| {
                ui::confirm(window, cx, title, words, "Remove", true, move |_, cx| {
                    let (removal, shown) = (removal.clone(), at_stake.clone());
                    cx.spawn(async move |cx| removal.go(shown, cx).await)
                        .detach();
                });
            })
            .log_err("worktrees", "ask whether a worktree goes");
    }

    /// What ends when it goes.
    fn ends(&self, cx: &mut App) -> Ends {
        let chats = self
            .checkout
            .as_ref()
            .and_then(|checkout| Some(self.chats(cx)?.read(cx).chats_in(checkout.id)))
            .unwrap_or_default();
        Ends {
            chats,
            unfinished: self
                .in_workspace(cx, |workspace, _, cx| {
                    workspace.unfinished_in(&self.path, cx)
                })
                .unwrap_or(0),
            running: terminals::list::busy_in(|root| root == self.path, cx),
        }
    }

    /// Ends all that runs in it, then deletes it. What ran there may have
    /// written more than was `shown` to the user, who is asked again then.
    async fn go(self, shown: AtStake, cx: &mut AsyncApp) {
        let left = cx.update(|cx| {
            self.projects.update(cx, |projects, cx| {
                projects.set_removing(&self.path, true, cx);
            });
            self.in_workspace(cx, |workspace, window, cx| {
                workspace.leave_folder(&self.path, window, cx);
            });
            let left = self.checkout.as_ref().map(|checkout| {
                let agents = self.chats(cx).map(|chats| {
                    chats.update(cx, |store, cx| store.leave_checkout(checkout.id, cx))
                });
                let setup = self
                    .projects
                    .update(cx, |projects, cx| projects.stop_setup(checkout.id, cx));
                (agents, setup)
            });
            let folders = [self.path.clone()];
            terminals::list::close_of(&folders, cx);
            browser::list::close_of(&folders, cx);
            left
        });
        if let Some((agents, setup)) = left {
            if let Some(agents) = agents {
                agents.await;
            }
            setup.await;
        }
        let (folder, main) = (self.path.clone(), self.main.clone());
        let removed = smol::unblock(move || {
            // One without its folder has nothing to lose.
            if folder.exists() {
                let now = git::worktree_at_stake(&folder)?;
                if now.is_more_than(&shown) {
                    return Ok(Some(now));
                }
            }
            // It may be of a repo inside the project.
            let of = git::folders_of_worktree(&folder).into_iter().next();
            let of = of.or(main).unwrap_or_else(|| folder.clone());
            git::remove_worktree(&of, &folder).map(|()| None)
        })
        .await;
        cx.update(|cx| {
            if matches!(removed, Ok(None)) {
                self.forget(cx);
            }
            self.projects.update(cx, |projects, cx| {
                projects.set_removing(&self.path, false, cx);
            });
            self.in_workspace(cx, |workspace, _, cx| workspace.refresh_repos(cx));
        });
        let name = self.name();
        match removed {
            Ok(None) => self.say(cx, |window, cx| {
                let notice = Notification::success("Its branch and its chats are still there.")
                    .title(format!("{name} was removed"))
                    .autohide(true);
                window.push_notification(notice, cx);
            }),
            Ok(Some(now)) => cx.update(|cx| {
                let first = "More was written there since you were asked, so nothing was deleted \
                             yet.";
                self.confirm(now, Some(first), cx);
            }),
            Err(error) => self.say(cx, |window, cx| {
                let title = format!("Couldn't remove {name}");
                ui::alert_error(window, cx, title, error.to_string(), "OK");
            }),
        }
    }

    /// Takes it off the project's list. Its chats stay.
    fn forget(&self, cx: &mut App) {
        self.projects
            .update(cx, |projects, cx| match &self.checkout {
                Some(checkout) => projects.forget_worktree(checkout.id, cx),
                // The views read their lists again.
                None => cx.notify(),
            });
    }
}

/// What ends when a worktree goes.
struct Ends {
    chats: FolderChats,
    /// Tabs with something unfinished in them.
    unfinished: usize,
    /// Terminals a program runs in.
    running: usize,
}

fn words_of_loss(path: &Path, at_stake: &AtStake, ends: &Ends) -> String {
    let mut words = format!(
        "This deletes the folder:\n{}\n\nIts branch, what is committed on it and its chats stay.",
        path.display()
    );
    let AtStake {
        changed,
        ignored,
        loose_commits,
    } = at_stake;
    let mut lost = Vec::new();
    if !changed.is_empty() {
        lost.push(format!("changes that aren't committed: {}", named(changed)));
    }
    if !ignored.is_empty() {
        lost.push(format!("files Git ignores: {}", named(ignored)));
    }
    if *loose_commits > 0 {
        let what = if *loose_commits == 1 {
            "commit"
        } else {
            "commits"
        };
        lost.push(format!("{loose_commits} {what} on no branch"));
    }
    if ends.unfinished > 0 {
        lost.push("what you haven't finished in its tabs".to_owned());
    }
    if !lost.is_empty() {
        let _ = write!(words, "\n\nLost for good:\n• {}", lost.join("\n• "));
    }
    let agents = ends.chats.working.len() + ends.chats.waiting.len();
    let mut stops = Vec::new();
    match agents {
        0 => {}
        1 => stops.push("the agent at work there".to_owned()),
        _ => stops.push(format!("{agents} agents at work there")),
    }
    match ends.running {
        0 => {}
        1 => stops.push("what runs in a terminal there".to_owned()),
        many => stops.push(format!("what runs in {many} terminals there")),
    }
    if !stops.is_empty() {
        let _ = write!(words, "\n\nIt also stops {}.", stops.join(" and "));
    }
    words
}

/// The first few of `files`, and how many more there are.
fn named(files: &[String]) -> String {
    const NAMED: usize = 5;
    let shown = files[..files.len().min(NAMED)].join(", ");
    match files.len().saturating_sub(NAMED) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}
