//! Where a chat's agent works: in the project's own folder, or in a Git
//! worktree of it.
//!
//! That is picked before the first message. A new worktree is made as that
//! message is sent, which waits until its folder is ready. After that an
//! agent's session belongs to its folder. A chat whose worktree was removed
//! can still be read; to go on somewhere else it is handed over like to
//! another provider, with what was said so far.

use git::BranchLeft;
use projects::folder_name;
use settings::Settings;

use super::handoff::Destination;
use super::*;
use crate::chat::drafts;
use crate::project_store::{Checkout, NewCheckout, NewWorktree, ProjectStore, SetupEnd};
use crate::settings_store::SettingsStore;

const BUSY: &str = "The chat is still busy. Try again in a moment.";

/// What the store needs to know of a project's folders, and to make one.
#[derive(Clone)]
pub struct Folders {
    projects: Entity<ProjectStore>,
    settings: Entity<SettingsStore>,
}

impl Folders {
    pub fn new(projects: Entity<ProjectStore>, settings: Entity<SettingsStore>) -> Self {
        Self { projects, settings }
    }

    fn settings<'a>(&self, cx: &'a gpui_kit::App) -> &'a Settings {
        self.settings.read(cx).settings()
    }
}

/// Where a chat nothing was sent in will work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceChoice {
    /// What the folder it is in now is called.
    pub here: SharedString,
    /// A new worktree is made for it instead.
    pub new_worktree: bool,
    /// The project's other folders, by their checkout.
    pub others: Vec<(i64, SharedString)>,
}

/// Where a chat goes on whose folder is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoOn {
    /// In the worktree it had, made again from its branch.
    Back,
    /// In the project's own folder.
    Main,
    /// In a new worktree, on a branch of its own.
    New,
}

/// What became of the folder a chat worked in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost {
    /// What the folder was called.
    pub name: SharedString,
    /// The branch that was checked out there.
    pub branch: SharedString,
    /// What that one was made from.
    pub base: Option<SharedString>,
    /// How the branch stands, once that was read.
    pub left: Option<BranchLeft>,
    /// Another worktree has the branch now, so there is nothing to make.
    pub again: bool,
    /// Where the chat can go on, the best place first. It goes there when the
    /// user just sends something.
    pub ways: Vec<GoOn>,
}

/// How long making a worktree goes on before the chat says so. Most are there
/// sooner, and a line that comes and goes at once is only a flicker.
const SLOW: Duration = Duration::from_millis(700);

/// What a message waits for while its chat gets a worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Making {
    /// Git makes the folder, and the project's files are copied.
    Worktree {
        /// It takes long enough to be worth a word.
        slow: bool,
    },
    /// The project's setup command runs in it.
    Setup {
        checkout: i64,
        command: SharedString,
    },
}

/// What goes on in one folder of the project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderChats {
    /// The chats that work there, without those in the trash.
    pub count: usize,
    /// The agents at work there.
    pub working: Vec<HarnessKind>,
    /// Those that wait for the user.
    pub waiting: Vec<HarnessKind>,
    /// The chats by name: first those that wait for the user, then those at
    /// work, then the ones that rest, then the finished ones.
    pub chats: Vec<FolderChat>,
}

/// One chat of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderChat {
    pub id: String,
    pub title: SharedString,
    pub doing: ChatDoing,
}

/// What goes on in a chat, the most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChatDoing {
    /// Its agent waits for the user.
    Waiting,
    Working,
    Nothing,
    /// The user is done with it.
    Done,
}

/// What a folder is called in this project.
fn name_of(folder: &Path, root: &Path) -> SharedString {
    if folder == root {
        "Project folder".into()
    } else {
        folder_name(folder).into()
    }
}

impl ChatStore {
    /// Gives the store the project's folders. Without them every chat works
    /// in the project's own.
    pub fn set_folders(&mut self, folders: Folders, cx: &mut Context<Self>) {
        if self.folders.is_none() {
            cx.observe(&folders.projects, |this, _, cx| this.folders_changed(cx))
                .detach();
        }
        self.folders = Some(folders);
        self.folders_changed(cx);
        self.look_for_repo(cx);
    }

    /// The folder on show, which new chats work in.
    pub fn show_checkout(&mut self, checkout: Option<&Checkout>) {
        self.shown = checkout.map(|checkout| (checkout.id, checkout.path.clone()));
    }

    /// The worktrees of this project, without those that were removed.
    pub(crate) fn worktrees_here(&self, cx: &gpui_kit::App) -> Vec<Checkout> {
        let Some(folders) = &self.folders else {
            return Vec::new();
        };
        let mut known = folders.projects.read(cx).checkouts(&self.project);
        known.retain(|checkout| !checkout.is_main);
        known
    }

    /// An agent wants the user asked about removing the worktree at `path`.
    /// `false` when they are about to be asked already.
    pub(crate) fn ask_to_remove_later(&mut self, path: &Path) -> bool {
        self.to_remove.insert(path.to_path_buf())
    }

    /// The user is asked about it now, with these projects.
    pub(crate) fn asked_to_remove(
        &mut self,
        path: &Path,
    ) -> Option<gpui_kit::Entity<ProjectStore>> {
        self.to_remove.remove(path);
        Some(self.folders.as_ref()?.projects.clone())
    }

    /// Whether the project's folder is a Git repo, which can have worktrees.
    fn look_for_repo(&mut self, cx: &mut Context<Self>) {
        let git = self.root.join(".git");
        let there = cx.background_spawn(async move { git.exists() });
        cx.spawn(async move |this, cx| {
            let there = there.await;
            this.update(cx, |this, cx| {
                if this.is_repo != there {
                    this.is_repo = there;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn folders_changed(&mut self, cx: &mut Context<Self>) {
        let Some(folders) = &self.folders else {
            return;
        };
        let removed = folders.projects.read(cx).removed_checkouts(&self.project);
        if self.removed != removed {
            let gone: Vec<i64> = removed.difference(&self.removed).copied().collect();
            self.removed = removed;
            // Chats on show say how it goes on. The others ask as they open.
            let on_show: HashSet<i64> = self
                .chats
                .lives()
                .filter_map(|live| self.checkout_of(&live.conversation_id))
                .collect();
            for checkout in gone.into_iter().filter(|gone| on_show.contains(gone)) {
                self.look_at_branch(checkout, cx);
            }
            self.changed(cx);
        }
    }

    /// Reads how the branch of a worktree that is gone stands.
    fn look_at_branch(&mut self, checkout: i64, cx: &mut Context<Self>) {
        let Some(folders) = &self.folders else {
            return;
        };
        let Some(gone) = folders.projects.read(cx).checkout(checkout) else {
            return;
        };
        let main = self.root.clone();
        let read = cx.background_spawn(async move {
            git::branch_left(&main, &gone.branch_name(), gone.base_branch.as_deref())
        });
        cx.spawn(async move |this, cx| {
            let left = read.await;
            this.update(cx, |this, cx| {
                if this.branches_left.insert(checkout, left) != Some(left) {
                    this.changed(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The folder a chat's agent works in.
    pub fn folder_of(&self, conversation_id: &str) -> &Path {
        if self.folders.is_none() {
            return &self.root;
        }
        match self.chats.live(conversation_id) {
            Some(live) => &live.folder,
            None => self
                .row(conversation_id)
                .map_or(&self.root, |row| Path::new(&row.record.folder)),
        }
    }

    /// What the worktree a chat works in is called; `None` in the project's
    /// own folder.
    pub fn worktree_of(&self, conversation_id: &str) -> Option<SharedString> {
        let folder = self.folder_of(conversation_id);
        (folder != self.root).then(|| folder_name(folder).into())
    }

    /// The checkout a chat works in, once it is stored.
    pub fn checkout_of(&self, conversation_id: &str) -> Option<i64> {
        self.row(conversation_id).map(|row| row.record.checkout_id)
    }

    // Before the first message -----------------------------------------------

    /// Where the chat will work, while that can still be picked.
    pub fn place_choice(&self, conversation_id: &str, cx: &gpui_kit::App) -> Option<PlaceChoice> {
        let free = self.can_have_worktrees()
            && self.is_draft_conversation(conversation_id)
            && self.lost_folder(conversation_id).is_none();
        let chat = self.chats.get(conversation_id)?;
        if !free || chat.sending() {
            return None;
        }
        let here = self.folder_of(conversation_id);
        let projects = self.folders.as_ref()?.projects.read(cx);
        let others = projects
            .checkouts_there(&self.project)
            .into_iter()
            .filter(|checkout| checkout.path != here && !checkout.leaving)
            .filter(|checkout| !projects.is_removing(&checkout.path))
            .map(|checkout| (checkout.id, checkout.name()))
            .collect();
        Some(PlaceChoice {
            here: name_of(here, &self.root),
            new_worktree: chat.new_worktree,
            others,
        })
    }

    /// Has a chat nothing was said in work in another folder of the project.
    /// Its window goes along.
    pub fn work_in(&mut self, conversation_id: &str, checkout: i64, cx: &mut Context<Self>) {
        let free = self.is_draft_conversation(conversation_id)
            && !self.chats.get(conversation_id).is_some_and(Chat::sending);
        let there = self
            .folders
            .as_ref()
            .and_then(|folders| folders.projects.read(cx).checkout(checkout));
        if let Some(there) = there.filter(|there| free && !there.removed) {
            self.move_draft(conversation_id, &there, cx);
        }
    }

    /// Picks whether the chat gets a worktree of its own with its first
    /// message.
    pub fn want_worktree(&mut self, conversation_id: &str, want: bool, cx: &mut Context<Self>) {
        self.chats.entry(conversation_id).new_worktree = want;
        self.changed(cx);
    }

    /// Whether a chat of the project can get a worktree.
    pub(crate) fn can_have_worktrees(&self) -> bool {
        self.folders.is_some() && self.is_repo
    }

    /// What the chat's message waits for while its worktree is made.
    pub fn making(&self, conversation_id: &str) -> Option<&Making> {
        self.chats.get(conversation_id)?.making.as_ref()
    }

    /// Goes on without waiting for the setup command, which is ended.
    pub fn skip_setup(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let Some(Making::Setup { checkout, .. }) = self.making(conversation_id) else {
            return;
        };
        let checkout = *checkout;
        if let Some(folders) = self.folders.clone() {
            folders
                .projects
                .update(cx, |projects, cx| projects.stop_setup(checkout, cx))
                .detach();
        }
    }

    /// Starts making a worktree for the chat.
    fn begin_worktree(
        &mut self,
        conversation_id: &str,
        what: NewWorktree,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<NewCheckout, String>>> {
        let folders = self.folders.clone()?;
        let chosen = folders.settings(cx).chosen_worktree_folder();
        let project = self.project.clone();
        let made = folders.projects.update(cx, |projects, cx| {
            projects.make_worktree(&project, what, chosen, cx)
        });
        let chat = self.chats.entry(conversation_id);
        chat.creating = true;
        chat.making = Some(Making::Worktree { slow: false });
        let id = conversation_id.to_owned();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            this.update(cx, |this, cx| {
                let making = this
                    .chats
                    .get_mut(&id)
                    .and_then(|chat| chat.making.as_mut());
                if let Some(Making::Worktree { slow }) = making {
                    *slow = true;
                    this.changed(cx);
                }
            })
            .ok();
        })
        .detach();
        self.changed(cx);
        Some(made)
    }

    /// What a worktree for the chat is named after.
    fn work_of_chat(&self, conversation_id: &str, text: &str) -> String {
        self.title_of(conversation_id)
            .filter(|title| super::helpers::is_meaningful_title(title))
            .map_or_else(
                || crate::chat::ui::sent::headline(text).to_owned(),
                str::to_owned,
            )
    }

    /// Makes a worktree for a chat that starts, then sends its first message
    /// there. When there is none to be had the message goes back to the
    /// composer: it was not meant for the project's folder.
    pub(super) fn send_in_new_worktree(
        &mut self,
        conversation_id: &str,
        text: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let kind = self.harness_of_conversation(conversation_id);
        if self.harness_for(kind).is_none() {
            return self.queue_until_connected(conversation_id, kind, text, cx);
        }
        let words = self.work_of_chat(conversation_id, &text);
        let Some(made) = self.begin_worktree(conversation_id, NewWorktree::Work(words), cx) else {
            return false;
        };
        self.hold_message(conversation_id, &text, cx);
        let id = conversation_id.to_owned();
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let moved = this.update(cx, |this, cx| {
                let going = this
                    .chats
                    .get(&id)
                    .is_some_and(|chat| chat.making.is_some());
                match made {
                    // It was deleted meanwhile.
                    _ if !going => None,
                    Ok(made) => {
                        this.move_draft(&id, &made.checkout, cx);
                        Some((made.checkout, not_copied(&made.not_copied)))
                    }
                    Err(error) => {
                        this.no_worktree(&id, error, cx);
                        this.return_text(&id, text.clone(), cx);
                        None
                    }
                }
            });
            let Some((checkout, not_copied)) = moved.ok().flatten() else {
                return;
            };
            let setup = Self::set_up(&this, &id, &checkout, cx).await;
            this.update(cx, |this, cx| {
                let Some(chat) = this.chats.get_mut(&id).filter(|chat| chat.making.is_some())
                else {
                    return;
                };
                chat.making = None;
                chat.creating = false;
                chat.to_tell = not_copied.into_iter().chain(setup).collect();
                if !this.send(&id, text.clone(), cx) {
                    this.return_text(&id, text, cx);
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// Runs the project's setup command in `checkout` for a chat that waits
    /// for it. What to tell the user when it didn't work out.
    async fn set_up(
        this: &WeakEntity<Self>,
        conversation_id: &str,
        checkout: &Checkout,
        cx: &mut AsyncApp,
    ) -> Option<String> {
        let ended = this
            .update(cx, |this, cx| {
                let folders = this.folders.clone()?;
                // Nobody waits for it: it was deleted or its window closed.
                this.making(conversation_id)?;
                let (ended, command) = folders.projects.update(cx, |projects, cx| {
                    let ended = projects.run_setup(checkout, cx)?;
                    Some((ended, projects.setting_up(checkout.id)?))
                })?;
                if let Some(chat) = this.chats.get_mut(conversation_id) {
                    chat.making = Some(Making::Setup {
                        checkout: checkout.id,
                        command,
                    });
                }
                this.changed(cx);
                Some(ended)
            })
            .ok()??;
        match ended.recv().await {
            Ok(SetupEnd::Failed(said)) => {
                Some(format!("The worktree's setup command failed: {said}"))
            }
            Ok(SetupEnd::Stopped) => Some("The worktree's setup command was stopped.".to_owned()),
            Ok(SetupEnd::Done) | Err(_) => None,
        }
    }

    fn no_worktree(&mut self, conversation_id: &str, error: String, cx: &mut Context<Self>) {
        if let Some(chat) = self.chats.get_mut(conversation_id) {
            chat.making = None;
            chat.creating = false;
        }
        self.report(conversation_id, "Couldn't make the worktree", error, cx);
    }

    /// Has a chat nothing was said in work in `checkout`.
    fn move_draft(&mut self, conversation_id: &str, checkout: &Checkout, cx: &mut Context<Self>) {
        self.chats.entry(conversation_id).new_worktree = false;
        self.now_works_in(conversation_id, checkout.id, &checkout.path);
        if let Some(live) = self.chats.live_mut(conversation_id) {
            // One from before belongs to the other folder.
            live.native_session_id = None;
        }
        let (id, checkout) = (conversation_id.to_owned(), checkout.id);
        self.db.write("move the chat to its folder", move |db| {
            db.move_chat(&id, checkout).map(drop)
        });
        self.moved(conversation_id, cx);
    }

    /// Takes over the folder a chat works in from now on.
    pub(super) fn now_works_in(&mut self, conversation_id: &str, checkout: i64, folder: &Path) {
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.folder = folder.to_path_buf();
        }
        if let Some(row) = self.row_mut(conversation_id) {
            row.record.checkout_id = checkout;
            row.record.folder = folder.to_string_lossy().into_owned();
        }
    }

    /// Tells the window that a chat works in another folder now.
    pub(super) fn moved(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.reload_row(conversation_id, cx);
        self.changed(cx);
        cx.emit(ChatEvent::Moved {
            conversation_id: conversation_id.to_owned(),
        });
    }

    // When the folder is gone ------------------------------------------------

    /// What the folder of a chat was called, when it is gone and the chat
    /// can't go on there.
    pub fn lost_folder(&self, conversation_id: &str) -> Option<SharedString> {
        let checkout = self.checkout_of(conversation_id)?;
        let gone = self.removed.contains(&checkout) || self.missing.contains(&checkout);
        gone.then(|| name_of(self.folder_of(conversation_id), &self.root))
    }

    /// Looks whether a chat's worktree is there, then goes on with `then`.
    /// The project's own folder is watched by its window.
    pub(super) fn look_at_folder(
        &mut self,
        conversation_id: &str,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let folder = self.folder_of(conversation_id).to_path_buf();
        let checkout = self.checkout_of(conversation_id);
        let Some(checkout) = checkout.filter(|_| folder != self.root) else {
            return then(self, cx);
        };
        let there = cx.background_spawn(async move { folder.is_dir() });
        cx.spawn(async move |this, cx| {
            let there = there.await;
            this.update(cx, |this, cx| {
                let changed = if there {
                    this.missing.remove(&checkout)
                } else {
                    this.missing.insert(checkout)
                };
                if changed {
                    this.changed(cx);
                }
                if !there || this.removed.contains(&checkout) {
                    this.look_at_branch(checkout, cx);
                }
                then(this, cx);
            })
            .ok();
        })
        .detach();
    }

    /// What became of a chat's folder and where the chat can go on, when the
    /// folder is gone.
    pub fn lost(&self, conversation_id: &str, cx: &gpui_kit::App) -> Option<Lost> {
        let name = self.lost_folder(conversation_id)?;
        let checkout = self.checkout_of(conversation_id)?;
        let gone = self
            .folders
            .as_ref()
            .and_then(|folders| folders.projects.read(cx).checkout(checkout));
        let branch = gone
            .as_ref()
            .map_or_else(|| name.to_string(), Checkout::branch_name);
        let left = self.branches_left.get(&checkout).copied();
        let again = gone
            .as_ref()
            .is_some_and(|gone| self.back_already(gone, cx).is_some());
        let ways = if !self.can_have_worktrees() {
            vec![GoOn::Main]
        } else if again || matches!(left, Some(BranchLeft::Ahead(_))) {
            vec![GoOn::Back, GoOn::Main, GoOn::New]
        } else {
            vec![GoOn::Main, GoOn::New]
        };
        Some(Lost {
            name,
            branch: branch.into(),
            base: gone.and_then(|gone| gone.base_branch).map(Into::into),
            left,
            again,
            ways,
        })
    }

    /// The worktree that has the branch of `gone` now: another chat of that
    /// one brought it back.
    fn back_already(&self, gone: &Checkout, cx: &gpui_kit::App) -> Option<Checkout> {
        let projects = self.folders.as_ref()?.projects.read(cx);
        let branch = gone.branch_name();
        projects
            .checkouts(&self.project)
            .into_iter()
            .find(|checkout| {
                !checkout.is_main
                    && checkout.id != gone.id
                    && checkout.branch_name() == branch
                    && !self.missing.contains(&checkout.id)
                    && !projects.is_removing(&checkout.path)
            })
    }

    /// Has a chat whose folder is gone go on where `way` says, with `text` as
    /// what the user says next. `false` when it can't, and nothing was done
    /// with the text.
    pub fn go_on_in(
        &mut self,
        conversation_id: &str,
        way: GoOn,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.lost_folder(conversation_id).is_none()
            || self.chats.get(conversation_id).is_some_and(Chat::sending)
            || self.handoff_preparing(conversation_id)
        {
            return false;
        }
        let Some(folders) = self.folders.clone() else {
            return false;
        };
        let projects = folders.projects.read(cx);
        let main = projects.main_checkout(&self.project);
        let gone = self
            .checkout_of(conversation_id)
            .and_then(|checkout| projects.checkout(checkout));
        let draft = self.is_draft_conversation(conversation_id);
        // Before a worktree is made that nothing would use.
        if !draft && let Some(why) = self.cant_hand_over(conversation_id) {
            self.report(conversation_id, "Couldn't go on there", why, cx);
            return false;
        }
        let (there, what) = match way {
            GoOn::Main => (main, None),
            // Its first message makes that one, like for any new chat.
            GoOn::New if draft => (main, None),
            GoOn::New => {
                let words = self.work_of_chat(conversation_id, text.as_deref().unwrap_or(""));
                (None, Some(NewWorktree::Work(words)))
            }
            GoOn::Back => {
                let back = gone.as_ref().and_then(|gone| self.back_already(gone, cx));
                let what = gone.map(|gone| NewWorktree::Branch {
                    name: gone.branch_name(),
                    folder: gone.path,
                });
                (back, what)
            }
        };
        if let Some(there) = there {
            let accepted = self.settle_in(conversation_id, &there, way, text.clone(), cx);
            if draft && way == GoOn::New {
                self.want_worktree(conversation_id, true, cx);
            }
            return accepted && self.send_after(conversation_id, draft, text, cx);
        }
        let Some(made) = what.and_then(|what| self.begin_worktree(conversation_id, what, cx))
        else {
            return false;
        };
        if let Some(text) = &text {
            self.hold_message(conversation_id, text, cx);
        }
        let id = conversation_id.to_owned();
        cx.spawn(async move |this, cx| {
            let made = match made.await {
                Ok(made) => made,
                Err(error) => {
                    this.update(cx, |this, cx| {
                        this.no_worktree(&id, error, cx);
                        if let Some(text) = text {
                            this.return_text(&id, text, cx);
                        }
                    })
                    .ok();
                    return;
                }
            };
            let setup = Self::set_up(&this, &id, &made.checkout, cx).await;
            this.update(cx, |this, cx| {
                let Some(chat) = this.chats.get_mut(&id).filter(|chat| chat.making.is_some())
                else {
                    return;
                };
                chat.making = None;
                chat.creating = false;
                chat.to_tell = not_copied(&made.not_copied)
                    .into_iter()
                    .chain(setup)
                    .collect();
                let accepted = this.settle_in(&id, &made.checkout, way, text.clone(), cx)
                    && this.send_after(&id, draft, text.clone(), cx);
                if let Some(text) = text.filter(|_| !accepted) {
                    this.return_text(&id, text, cx);
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// Has a chat whose folder is gone work in `checkout`. One that was used
    /// before takes `text` along, and sends it once its agent is there.
    fn settle_in(
        &mut self,
        conversation_id: &str,
        checkout: &Checkout,
        way: GoOn,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_draft_conversation(conversation_id) {
            self.move_draft(conversation_id, checkout, cx);
            return true;
        }
        self.hand_over_to(conversation_id, checkout, way, text, cx)
    }

    /// Sends what was written in a chat nothing was said in before, which has
    /// its folder now.
    fn send_after(
        &mut self,
        conversation_id: &str,
        draft: bool,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        text.filter(|_| draft)
            .is_none_or(|text| self.send(conversation_id, text, cx))
    }

    /// Prepares the chat's own provider to go on in `checkout`, with what
    /// was said so far.
    fn hand_over_to(
        &mut self,
        conversation_id: &str,
        checkout: &Checkout,
        way: GoOn,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(why) = self.cant_hand_over(conversation_id) {
            self.report(conversation_id, "Couldn't go on there", why, cx);
            return false;
        }
        let kind = self.harness_of_conversation(conversation_id);
        let to = Destination {
            checkout: checkout.id,
            folder: checkout.path.clone(),
            about: self.about_the_move(conversation_id, way, cx),
        };
        self.chats.entry(conversation_id).going_to = Some(to.clone());
        let begun = self.start_handoff(conversation_id, kind, text, Some(to), cx);
        if !begun {
            self.report(conversation_id, "Couldn't go on there", BUSY, cx);
        }
        begun
    }

    /// What the agent has to know about the folder it worked in: what it
    /// remembers of the files there may not be so any more.
    fn about_the_move(&self, conversation_id: &str, way: GoOn, cx: &gpui_kit::App) -> String {
        let folder = self.folder_of(conversation_id).display();
        let Some(lost) = self.lost(conversation_id, cx) else {
            return String::new();
        };
        let branch = &lost.branch;
        if way == GoOn::Back {
            return format!(
                "The Git worktree this conversation worked in was deleted and is back now, with \
                 its branch `{branch}` checked out. What was never committed there is lost."
            );
        }
        let base = lost.base.as_deref().unwrap_or("the main branch");
        let work = match lost.left {
            Some(BranchLeft::Gone) => format!("Its branch `{branch}` was deleted too."),
            Some(BranchLeft::Merged) => format!("What was on its branch `{branch}` is in {base}."),
            Some(BranchLeft::Ahead(_)) | None => format!(
                "The commits made there are on its branch `{branch}`, which is not checked out \
                 here."
            ),
        };
        format!(
            "The Git worktree this conversation worked in, `{folder}`, was deleted. {work} You \
             work in the project folder named above from now on, so look at a file before you \
             rely on what was said about it."
        )
    }

    /// Why the chat's own provider can't take it to another folder now.
    fn cant_hand_over(&self, conversation_id: &str) -> Option<String> {
        let kind = self.harness_of_conversation(conversation_id);
        if !self.provider_enabled(kind) {
            return Some(format!("{} is switched off in settings.", kind.label()));
        }
        (self.too_busy_to_switch(conversation_id) || self.handoff_preparing(conversation_id))
            .then(|| BUSY.to_owned())
    }

    /// The chat doesn't wait for its worktree any longer. Its message goes
    /// back to the composer instead of out once the folder is ready.
    pub(super) fn give_up_worktree(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let waits = |chat: &&mut Chat| chat.making.is_some();
        let Some(chat) = self.chats.get_mut(conversation_id).filter(waits) else {
            return;
        };
        chat.making = None;
        chat.creating = false;
        if let Some(text) = drafts::waiting(conversation_id, cx) {
            self.return_text(conversation_id, text, cx);
        }
    }

    // All chats of a folder ----------------------------------------------------

    fn rows_in(&self, checkout: i64) -> impl Iterator<Item = &ConversationRow> {
        self.lists.conversations.iter().filter(move |row| {
            row.record.checkout_id == checkout && row.record.deleted_at.is_none()
        })
    }

    /// What goes on in `checkout`.
    pub fn chats_in(&self, checkout: i64) -> FolderChats {
        let mut chats = FolderChats::default();
        for row in self.rows_in(checkout) {
            chats.count += 1;
            let id = &row.record.id;
            let kind = self.harness_of_conversation(id);
            let doing = if self
                .chats
                .live(id)
                .is_some_and(|live| !live.held.is_empty())
            {
                chats.waiting.push(kind);
                ChatDoing::Waiting
            } else if self.stops_work(id) {
                chats.working.push(kind);
                ChatDoing::Working
            } else if row.record.done_at.is_some() {
                ChatDoing::Done
            } else {
                ChatDoing::Nothing
            };
            chats.chats.push(FolderChat {
                id: id.clone(),
                title: sessions::short_title(self.title_of(id).unwrap_or_default()).into(),
                doing,
            });
        }
        chats.chats.sort_by_key(|chat| chat.doing);
        chats
    }

    /// Stops the agents that work in `checkout` and lets go of their
    /// sessions, whose processes hold on to the folder. It is about to be
    /// deleted.
    pub fn leave_checkout(&mut self, checkout: i64, cx: &mut Context<Self>) -> Task<()> {
        /// How often it is looked at whether they stopped, and how many times.
        const LOOK: Duration = Duration::from_millis(100);
        const LOOKS: usize = 100;
        let ids: Vec<String> = self
            .rows_in(checkout)
            .map(|row| row.record.id.clone())
            .filter(|id| self.chats.is_loaded(id))
            .collect();
        // Before they are stopped, which may take it off the list of what goes
        // on.
        let background: HashMap<String, Vec<String>> = ids
            .iter()
            .filter_map(|id| {
                let live = self.chats.live(id)?;
                Some((id.clone(), connect::stop_handles(live)))
            })
            .collect();
        for id in &ids {
            self.stop_for_removal(id, cx);
        }
        cx.spawn(async move |this, cx| {
            for _ in 0..LOOKS {
                let busy = this.read_with(cx, |this, _| ids.iter().any(|id| this.turn_active(id)));
                if !busy.unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(LOOK).await;
            }
            let targets = this.update(cx, |this, _| {
                ids.iter()
                    .filter_map(|id| {
                        if let Some(chat) = this.chats.get_mut(id) {
                            chat.warmed = false;
                        }
                        let handles = background.get(id).cloned().unwrap_or_default();
                        Some((this.send_target(id)?, handles))
                    })
                    .collect::<Vec<_>>()
            });
            // At once: each may take a moment to end what it started.
            smol::unblock(move || {
                std::thread::scope(|scope| {
                    for (target, handles) in targets.iter().flatten() {
                        scope.spawn(|| target.harness.end_all(&target.session, handles));
                    }
                });
            })
            .await;
        })
    }
}

/// What to say about files that were to come along into a new worktree.
fn not_copied(files: &[String]) -> Option<String> {
    (!files.is_empty()).then(|| {
        format!(
            "Not everything could be copied into the worktree: {}",
            files.join(", ")
        )
    })
}
