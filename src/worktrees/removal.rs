//! Removing a worktree: it is asked first, with what would be lost for good,
//! then all that runs in it ends, and only then is the folder deleted.
//!
//! The question can be asked in any window. Those that show the project leave
//! the folder before it goes.
//!
//! A program that isn't openAE's can still use the folder. Windows lets nobody
//! delete it then; elsewhere openAE itself doesn't, as the program would lose
//! its files without a word. The user is told which one, and can have openAE
//! delete the folder once it is free ([`finish_when_free`]), also after a
//! restart. Only what they agreed to lose goes that way: when there is more by
//! then, they are asked again.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use git::{AtStake, NotRemoved};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::{AnyWindowHandle, App, AsyncApp, Entity, Global, SharedString, Task, Window};
use host::holders::{self, Holder};
use host::log::LogErr as _;

use super::rows::count;
use crate::chat::at_work;
use crate::chat::store::{ChatStore, FolderChats};
use crate::project_store::{Checkout, ProjectStore};
use crate::workspace::Workspace;
use crate::{browser, terminals, ui, windows};

/// How often it is looked at whether a folder is free by now.
const LOOK_AGAIN: Duration = Duration::from_secs(10);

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

/// What is to be deleted, as it was read.
#[derive(Clone, Default)]
struct Read {
    at_stake: AtStake,
    /// Git has let go of it: a folder with what an earlier removal left.
    leftover: bool,
}

/// What came of deleting one.
enum Outcome {
    Gone,
    /// There is more in it than the user was told. Nothing was deleted.
    More(Read),
    /// These use the folder. Nothing was deleted.
    InUse(Vec<Holder>),
    Failed(String),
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
    let read = cx.background_spawn(async move { read(&folder) });
    cx.spawn(async move |cx| match read.await {
        Ok(read) => cx.update(|cx| removal.confirm(read, None, cx)),
        Err(error) => removal.say(cx, move |window, cx| {
            let title = "Couldn't look at the worktree";
            ui::alert_error(window, cx, title, error.to_string(), "OK");
        }),
    })
    .detach();
}

/// Asks once whether all the worktrees at `paths` go, whose work is somewhere
/// else, and has them go one after the other.
pub(crate) fn ask_all(
    paths: Vec<PathBuf>,
    projects: &Entity<ProjectStore>,
    window: AnyWindowHandle,
    cx: &mut App,
) {
    if let [path] = &paths[..] {
        return ask(path, projects, window, cx);
    }
    let removals: Vec<Removal> = paths
        .iter()
        .filter(|path| !projects.read(cx).is_removing(path))
        .map(|path| Removal::of(path, projects, window, cx))
        .filter(|removal| removal.main.as_ref() != Some(&removal.path))
        .collect();
    let read = cx.background_spawn(async move {
        removals
            .into_iter()
            .filter_map(|removal| {
                let read = read(&removal.path).ok()?;
                // Something came into it since the list was read.
                let safe = read.at_stake.changed.is_empty() && read.at_stake.loose_commits == 0;
                (safe && !read.leftover).then_some((removal, read))
            })
            .collect::<Vec<_>>()
    });
    cx.spawn(async move |cx| {
        let going = read.await;
        window
            .update(cx, |_, window, cx| confirm_all(going, window, cx))
            .log_err("worktrees", "ask whether worktrees go");
    })
    .detach();
}

fn confirm_all(going: Vec<(Removal, Read)>, window: &mut Window, cx: &mut App) {
    if going.is_empty() {
        let why = "Something changed in each of them. The list shows what.";
        return ui::alert(window, cx, "None of them is safe to remove now", why, "OK");
    }
    let mut words = String::from("This deletes the folders of:");
    for (removal, read) in &going {
        let _ = write!(words, "\n• {}", removal.name());
        if !read.at_stake.ignored.is_empty() {
            let _ = write!(words, ", with {}", named(&read.at_stake.ignored));
        }
    }
    words.push_str(
        "\n\nTheir work is saved elsewhere. Their branches, what is committed on them and their \
         chats stay. What Git ignores there is lost for good.",
    );
    let title = format!("Remove {}?", count(going.len(), "worktree"));
    ui::confirm(
        window,
        cx,
        title,
        words,
        "Remove all",
        true,
        move |_, cx| {
            let going = going.clone();
            cx.spawn(async move |cx| {
                let mut gone = Vec::new();
                for (removal, read) in going {
                    match removal.go(&read.at_stake, cx).await {
                        Outcome::Gone => gone.push(removal),
                        other => removal.tell(other, read.at_stake, cx),
                    }
                }
                if let Some(first) = gone.first() {
                    let title = format!("{} removed", count(gone.len(), "worktree"));
                    first.notice(title, "Their branches and chats are still there.", cx);
                }
            })
            .detach();
        },
    );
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
                git::remove_worktree(&main, &folder, false).ok();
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
            removal.in_workspaces(cx, |workspace, _, cx| workspace.refresh_repos(cx));
        });
    })
    .detach();
}

/// The worktree at `path`, which was to go once it is free, stays.
pub(crate) fn stay(path: &Path, projects: &Entity<ProjectStore>, cx: &mut App) {
    projects.update(cx, |projects, cx| {
        if let Some(checkout) = projects.worktree_at(path) {
            projects.set_leaving(checkout.id, None, cx);
        }
    });
}

/// Whether what waits for its folder is being looked after.
#[derive(Default)]
struct Waiting(Option<Task<()>>);

impl Global for Waiting {}

/// Deletes the worktrees that are to go once no program uses them, as soon as
/// that is so. Does nothing while there are none.
pub(crate) fn finish_when_free(projects: &Entity<ProjectStore>, cx: &mut App) {
    if cx.default_global::<Waiting>().0.is_some() {
        return;
    }
    let projects = projects.clone();
    let look = cx.spawn(async move |cx| {
        loop {
            let leaving: Vec<Checkout> = cx.update(|cx| {
                let known = projects.read(cx).all_worktrees();
                known
                    .into_iter()
                    .filter(|checkout| checkout.leaving)
                    .collect()
            });
            if leaving.is_empty() {
                break;
            }
            cx.background_executor().timer(LOOK_AGAIN).await;
            for checkout in leaving {
                try_again(&checkout, &projects, cx).await;
            }
        }
        cx.update(|cx| cx.default_global::<Waiting>().0 = None);
    });
    cx.default_global::<Waiting>().0 = Some(look);
}

/// Deletes the worktree `checkout`, unless something still uses it.
async fn try_again(checkout: &Checkout, projects: &Entity<ProjectStore>, cx: &mut AsyncApp) {
    let found = cx.update(|cx| {
        let known = projects.read(cx);
        let agreed = known.agreed_loss(checkout.id)?;
        // The user went back into it, or works there with an agent.
        if known.is_removing(&checkout.path) || windows::window_on(checkout.id, None, cx).is_some()
        {
            return None;
        }
        let removal = Removal::of(&checkout.path, projects, windows::last(cx)?, cx);
        let ends = removal.ends(cx);
        let rests = ends.chats.working.is_empty()
            && ends.chats.waiting.is_empty()
            && ends.unfinished == 0
            && ends.running == 0;
        rests.then_some((removal, agreed))
    });
    let Some((removal, agreed)) = found else {
        return;
    };
    let folder = removal.path.clone();
    // On a drive that isn't connected it is not gone, only out of reach.
    let within_reach =
        smol::unblock(move || folder.exists() || folder.parent().is_some_and(Path::exists));
    if !within_reach.await {
        return;
    }
    match removal.go(&agreed, cx).await {
        Outcome::InUse(_) => {}
        other => {
            cx.update(|cx| {
                projects.update(cx, |projects, cx| {
                    projects.set_leaving(checkout.id, None, cx);
                });
            });
            removal.tell(other, agreed, cx);
        }
    }
}

/// What would go with the folder at `path`. Blocking.
fn read(path: &Path) -> Result<Read, git::GitError> {
    Ok(Read {
        at_stake: git::worktree_at_stake(path)?,
        leftover: git::is_leftover(path),
    })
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

    /// The window the user is asked in, or another when that has closed: one
    /// that showed the folder may.
    fn window(&self, cx: &App) -> Option<AnyWindowHandle> {
        if cx.windows().contains(&self.window) {
            return Some(self.window);
        }
        let project = self.checkout.as_ref().map(|checkout| &checkout.project);
        project
            .and_then(|project| windows::window_showing(project, None, cx))
            .or_else(|| windows::last(cx))
    }

    /// Does `what` in the window the user is asked in.
    fn say(&self, cx: &mut AsyncApp, what: impl FnOnce(&mut Window, &mut App)) {
        cx.update(|cx| {
            if let Some(window) = self.window(cx) {
                window
                    .update(cx, |_, window, cx| what(window, cx))
                    .log_err("worktrees", "say how removing a worktree went");
            }
        });
    }

    fn notice(&self, title: String, words: impl Into<SharedString>, cx: &mut AsyncApp) {
        let notice = Notification::success(words.into())
            .title(title)
            .autohide(true);
        self.say(cx, |window, cx| window.push_notification(notice, cx));
    }

    /// The chats of its project, while they are in memory.
    fn chats(&self, cx: &App) -> Option<Entity<ChatStore>> {
        at_work::store_of(self.main.as_ref()?, cx)
    }

    /// Does `what` in the workspaces that show its project. Not from inside
    /// one of them.
    fn in_workspaces<R>(
        &self,
        cx: &mut App,
        what: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
    ) -> Vec<R> {
        let Some(checkout) = &self.checkout else {
            return Vec::new();
        };
        windows::all_on(&checkout.project, cx)
            .into_iter()
            .filter_map(|window| {
                let workspace = windows::workspace_in(window, cx)?;
                window
                    .update(cx, |_, window, cx| {
                        workspace.update(cx, |workspace, cx| what(workspace, window, cx))
                    })
                    .ok()?
                    .ok()
            })
            .collect()
    }

    /// Asks whether it goes. `read` is what the words name of its files, and
    /// `first` what they begin with.
    fn confirm(&self, read: Read, first: Option<&str>, cx: &mut App) {
        let ends = self.ends(cx);
        let words = words_of_loss(&self.path, &read, &ends);
        let words = first.map_or_else(|| words.clone(), |first| format!("{first}\n\n{words}"));
        let (title, button) = if read.leftover {
            (
                format!("Delete what is left of {}?", self.name()),
                "Delete folder",
            )
        } else {
            (format!("Remove {}?", self.name()), "Remove")
        };
        let removal = self.clone();
        let Some(window) = self.window(cx) else {
            return;
        };
        window
            .update(cx, |_, window, cx| {
                ui::confirm(window, cx, title, words, button, true, move |_, cx| {
                    removal.start(read.at_stake.clone(), cx);
                });
            })
            .log_err("worktrees", "ask whether a worktree goes");
    }

    /// Has it go, and tells the user what came of it. `shown` is what they
    /// agreed to lose.
    fn start(&self, shown: AtStake, cx: &mut App) {
        let removal = self.clone();
        cx.spawn(async move |cx| {
            let outcome = removal.go(&shown, cx).await;
            removal.tell(outcome, shown, cx);
        })
        .detach();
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
                .in_workspaces(cx, |workspace, _, cx| {
                    workspace.unfinished_in(&self.path, cx)
                })
                .into_iter()
                .sum(),
            running: terminals::list::busy_in(|root| root == self.path, cx),
        }
    }

    /// Ends all that runs in it, then deletes it. What ran there may have
    /// written more than was `shown` to the user, and then it stays.
    async fn go(&self, shown: &AtStake, cx: &mut AsyncApp) -> Outcome {
        let left = cx.update(|cx| {
            self.projects.update(cx, |projects, cx| {
                projects.set_removing(&self.path, true, cx);
            });
            self.in_workspaces(cx, |workspace, window, cx| {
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
        let (folder, main, shown) = (self.path.clone(), self.main.clone(), shown.clone());
        let ours = self.checkout.as_ref().is_some_and(|checkout| checkout.ours);
        let (branch, outcome) =
            smol::unblock(move || delete(&folder, main.as_deref(), &shown, ours)).await;
        cx.update(|cx| {
            // A chat that wants it back needs to know which it was.
            if let (Some(checkout), Some(branch)) = (&self.checkout, branch) {
                self.projects.update(cx, |projects, cx| {
                    projects.keep_branch(checkout.id, &branch, cx);
                });
            }
            if matches!(outcome, Outcome::Gone) {
                self.forget(cx);
            }
            self.projects.update(cx, |projects, cx| {
                projects.set_removing(&self.path, false, cx);
            });
            self.in_workspaces(cx, |workspace, _, cx| workspace.refresh_repos(cx));
        });
        outcome
    }

    /// Tells the user what came of it.
    fn tell(&self, outcome: Outcome, shown: AtStake, cx: &mut AsyncApp) {
        let name = self.name();
        match outcome {
            Outcome::Gone => self.notice(
                format!("{name} was removed"),
                "Its branch and its chats are still there.",
                cx,
            ),
            Outcome::More(now) => cx.update(|cx| {
                let first = "More was written there since you were asked, so nothing was deleted \
                             yet.";
                self.confirm(now, Some(first), cx);
            }),
            Outcome::InUse(holders) => self.offer_to_wait(&holders, shown, cx),
            Outcome::Failed(error) => self.say(cx, |window, cx| {
                let title = format!("Couldn't remove {name}");
                ui::alert_error(window, cx, title, error, "OK");
            }),
        }
    }

    /// Says which programs keep the folder from being deleted, and what can
    /// be done about it.
    fn offer_to_wait(&self, holders: &[Holder], shown: AtStake, cx: &mut AsyncApp) {
        /// OpenCode's service, which all its programs share. It watches the
        /// folders of its sessions without keeping them, so where another
        /// program has the same one open, it is that one.
        const WATCHES: &str = if cfg!(windows) {
            "opencode.exe"
        } else {
            "opencode"
        };
        let name = self.name();
        let mut keep: Vec<Holder> = holders.to_vec();
        if keep.iter().any(|holder| holder.name != WATCHES) {
            keep.retain(|holder| holder.name != WATCHES);
        }
        let who = match holders::names(&keep) {
            Some(names) => {
                format!("This folder is still used by {names}, so nothing was deleted yet:")
            }
            None => "A program still uses this folder, so nothing was deleted yet:".to_owned(),
        };
        let words = format!(
            "{who}\n{}\n\nClose it and try again, or let openAE delete the folder once nothing \
             uses it any more.",
            self.path.display()
        );
        let again: ui::Answer = {
            let (removal, shown) = (self.clone(), shown.clone());
            (
                "Try again".into(),
                Rc::new(move |_, cx| removal.start(shown.clone(), cx)),
            )
        };
        // Only of one openAE has in its list can it know that after a restart.
        let later = self.checkout.clone().map(|checkout| -> ui::Answer {
            let (projects, name) = (self.projects.clone(), name.clone());
            (
                "Finish when it's free".into(),
                Rc::new(move |window, cx| {
                    projects.update(cx, |projects, cx| {
                        projects.set_leaving(checkout.id, Some(&shown), cx);
                    });
                    finish_when_free(&projects, cx);
                    let notice = Notification::info("Nothing else is needed from you.")
                        .title(format!("{name} goes once its folder is free"))
                        .autohide(true);
                    window.push_notification(notice, cx);
                }),
            )
        });
        self.say(cx, |window, cx| {
            let title = format!("{name} is still in use");
            ui::decide(window, cx, title, words, again, later);
        });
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

/// Deletes the worktree at `folder`, unless there is more in it than was
/// `shown`. Gives the branch it had too. Blocking.
fn delete(
    folder: &Path,
    main: Option<&Path>,
    shown: &AtStake,
    ours: bool,
) -> (Option<String>, Outcome) {
    let state = (!git::is_leftover(folder)).then(|| git::worktree_state(folder, None));
    let branch = state.and_then(Result::ok).and_then(|state| state.branch);
    // One without its folder has nothing to lose.
    if folder.exists() {
        match read(folder) {
            Ok(now) if now.at_stake.is_more_than(shown) => return (branch, Outcome::More(now)),
            Ok(_) => {}
            Err(error) => return (branch, Outcome::Failed(error.to_string())),
        }
    }
    // It may be of a repo inside the project.
    let of = git::folders_of_worktree(folder).into_iter().next();
    let of = of
        .or_else(|| main.map(Path::to_path_buf))
        .unwrap_or_else(|| folder.to_path_buf());
    let outcome = match git::remove_worktree(&of, folder, ours) {
        Ok(()) => Outcome::Gone,
        Err(NotRemoved::InUse(holders)) => Outcome::InUse(holders),
        Err(NotRemoved::Git(error)) => Outcome::Failed(error.to_string()),
    };
    (branch, outcome)
}

/// What ends when a worktree goes.
struct Ends {
    chats: FolderChats,
    /// Tabs with something unfinished in them.
    unfinished: usize,
    /// Terminals a program runs in.
    running: usize,
}

fn words_of_loss(path: &Path, read: &Read, ends: &Ends) -> String {
    let path = path.display();
    let mut words = if read.leftover {
        format!(
            "Git has already let go of this worktree. Its folder was left behind:\n{path}\n\nIts \
             branch, what is committed on it and its chats stay."
        )
    } else {
        format!(
            "This deletes the folder:\n{path}\n\nIts branch, what is committed on it and its \
             chats stay."
        )
    };
    let AtStake {
        changed,
        ignored,
        loose_commits,
        left,
    } = &read.at_stake;
    let mut lost = Vec::new();
    if !changed.is_empty() {
        lost.push(format!("changes that aren't committed: {}", named(changed)));
    }
    if !ignored.is_empty() {
        lost.push(format!("files Git ignores: {}", named(ignored)));
    }
    if !left.is_empty() {
        lost.push(format!("what is still in the folder: {}", named(left)));
    }
    if *loose_commits > 0 {
        lost.push(format!("{} on no branch", count(*loose_commits, "commit")));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::store::{FolderChats, HarnessKind};

    fn read(leftover: bool, at_stake: AtStake) -> Read {
        Read { at_stake, leftover }
    }

    fn ends(
        unfinished: usize,
        running: usize,
        working: &[HarnessKind],
        waiting: &[HarnessKind],
    ) -> Ends {
        Ends {
            chats: FolderChats {
                count: working.len() + waiting.len(),
                working: working.to_vec(),
                waiting: waiting.to_vec(),
                chats: Vec::new(),
            },
            unfinished,
            running,
        }
    }

    #[test]
    fn named_lists_five_files_then_counts_the_rest() {
        let files =
            |count: usize| -> Vec<String> { (0..count).map(|at| format!("f{at}")).collect() };
        assert_eq!(named(&[]), "");
        assert_eq!(named(&files(1)), "f0");
        assert_eq!(named(&files(5)), "f0, f1, f2, f3, f4");
        assert_eq!(named(&files(6)), "f0, f1, f2, f3, f4 and 1 more");
        assert_eq!(named(&files(8)), "f0, f1, f2, f3, f4 and 3 more");
    }

    #[test]
    fn a_clean_removal_says_what_stays() {
        let path = Path::new("/w/feature");
        let words = words_of_loss(
            path,
            &read(false, AtStake::default()),
            &ends(0, 0, &[], &[]),
        );
        assert!(words.contains("This deletes the folder:"), "{words}");
        assert!(words.contains("/w/feature"), "{words}");
        assert!(
            words.contains("Its branch, what is committed on it and its chats stay."),
            "{words}"
        );
        assert!(!words.contains("Lost for good"), "{words}");
        assert!(!words.contains("It also stops"), "{words}");
    }

    #[test]
    fn a_leftover_folder_says_git_already_let_go() {
        let words = words_of_loss(
            Path::new("/w/f"),
            &read(true, AtStake::default()),
            &ends(0, 0, &[], &[]),
        );
        assert!(
            words.contains("Git has already let go of this worktree"),
            "{words}"
        );
        assert!(words.contains("Its folder was left behind"), "{words}");
        assert!(!words.contains("This deletes the folder:"), "{words}");
    }

    #[test]
    fn everything_lost_for_good_is_listed_with_its_names() {
        let at_stake = AtStake {
            changed: vec!["a.txt".to_owned(), "b.txt".to_owned(), "c.txt".to_owned()],
            ignored: vec![".env".to_owned()],
            left: vec!["old/".to_owned()],
            loose_commits: 2,
        };
        let words = words_of_loss(
            Path::new("/w/feature"),
            &read(false, at_stake),
            &ends(3, 0, &[], &[]),
        );
        assert!(words.contains("Lost for good:"), "{words}");
        assert!(
            words.contains("changes that aren't committed: a.txt, b.txt, c.txt"),
            "{words}"
        );
        assert!(words.contains("files Git ignores: .env"), "{words}");
        assert!(
            words.contains("what is still in the folder: old/"),
            "{words}"
        );
        assert!(words.contains("2 commits on no branch"), "{words}");
        assert!(
            words.contains("what you haven't finished in its tabs"),
            "{words}"
        );
    }

    #[test]
    fn what_is_stopped_is_written_in_plain_counts() {
        let none = words_of_loss(
            Path::new("/w/f"),
            &read(false, AtStake::default()),
            &ends(0, 0, &[], &[]),
        );
        assert!(!none.contains("It also stops"), "{none}");

        let one = words_of_loss(
            Path::new("/w/f"),
            &read(false, AtStake::default()),
            &ends(0, 1, &[HarnessKind::Claude], &[]),
        );
        assert!(
            one.contains(
                "It also stops the agent at work there and what runs in a terminal there."
            ),
            "{one}"
        );

        let many = words_of_loss(
            Path::new("/w/f"),
            &read(false, AtStake::default()),
            &ends(0, 2, &[HarnessKind::Claude], &[HarnessKind::Codex]),
        );
        assert!(
            many.contains(
                "It also stops 2 agents at work there and what runs in 2 terminals there."
            ),
            "{many}"
        );

        let waiting_only = words_of_loss(
            Path::new("/w/f"),
            &read(false, AtStake::default()),
            &ends(0, 1, &[], &[HarnessKind::Codex]),
        );
        assert!(
            waiting_only.contains(
                "It also stops the agent at work there and what runs in a terminal there."
            ),
            "{waiting_only}"
        );
    }
}
