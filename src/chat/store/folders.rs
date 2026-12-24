//! Where a chat's agent works: in the project's own folder, or in a Git
//! worktree of it.
//!
//! That is picked before the first message. A new worktree is made as that
//! message is sent, which waits until its folder is ready. After that an
//! agent's session belongs to its folder. A chat whose worktree was removed
//! can still be read; to go on somewhere else it is handed over like to
//! another provider, with what was said so far.

use projects::folder_name;
use settings::Settings;

use super::handoff::Destination;
use super::*;
use crate::chat::drafts;
use crate::project_store::{Checkout, NewCheckout, ProjectStore, SetupEnd};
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
}

/// What a message waits for while its chat gets a worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Making {
    /// Git makes the folder, and the project's files are copied.
    Worktree,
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
            self.removed = removed;
            self.changed(cx);
        }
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
    pub fn place_choice(&self, conversation_id: &str) -> Option<PlaceChoice> {
        let free = self.can_have_worktrees()
            && self.is_draft_conversation(conversation_id)
            && self.lost_folder(conversation_id).is_none();
        let chat = self.chats.get(conversation_id)?;
        (free && !chat.sending()).then(|| PlaceChoice {
            here: name_of(self.folder_of(conversation_id), &self.root),
            new_worktree: chat.new_worktree,
        })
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

    /// Starts making a worktree for the chat, named after what it is about.
    fn begin_worktree(
        &mut self,
        conversation_id: &str,
        words: &str,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<NewCheckout, String>>> {
        let folders = self.folders.clone()?;
        let chosen = folders.settings(cx).chosen_worktree_folder();
        let project = self.project.clone();
        let made = folders.projects.update(cx, |projects, cx| {
            projects.make_worktree(&project, words, chosen, cx)
        });
        let chat = self.chats.entry(conversation_id);
        chat.creating = true;
        chat.making = Some(Making::Worktree);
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
        let Some(made) = self.begin_worktree(conversation_id, &words, cx) else {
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
                then(this, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Has a chat whose folder is gone go on in the project's own one, or in
    /// a new worktree.
    pub fn go_on_in(&mut self, conversation_id: &str, new_worktree: bool, cx: &mut Context<Self>) {
        if self.lost_folder(conversation_id).is_none()
            || self.chats.get(conversation_id).is_some_and(Chat::sending)
        {
            return;
        }
        let Some(folders) = self.folders.clone() else {
            return;
        };
        let main = folders.projects.read(cx).main_checkout(&self.project);
        if self.is_draft_conversation(conversation_id) {
            if let Some(main) = main {
                self.move_draft(conversation_id, &main, cx);
                self.want_worktree(conversation_id, new_worktree, cx);
            }
            return;
        }
        // Before a worktree is made that nothing would use.
        if let Some(why) = self.cant_hand_over(conversation_id) {
            return self.report(conversation_id, "Couldn't go on there", why, cx);
        }
        if !new_worktree {
            if let Some(main) = main {
                self.hand_over_to(conversation_id, &main, cx);
            }
            return;
        }
        let words = self.work_of_chat(conversation_id, "");
        let Some(made) = self.begin_worktree(conversation_id, &words, cx) else {
            return;
        };
        let id = conversation_id.to_owned();
        cx.spawn(async move |this, cx| {
            let made = match made.await {
                Ok(made) => made,
                Err(error) => {
                    this.update(cx, |this, cx| this.no_worktree(&id, error, cx))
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
                this.hand_over_to(&id, &made.checkout, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Prepares the chat's own provider to go on in `checkout`, with what
    /// was said so far.
    fn hand_over_to(&mut self, conversation_id: &str, checkout: &Checkout, cx: &mut Context<Self>) {
        if let Some(why) = self.cant_hand_over(conversation_id) {
            return self.report(conversation_id, "Couldn't go on there", why, cx);
        }
        let kind = self.harness_of_conversation(conversation_id);
        let to = Destination {
            checkout: checkout.id,
            folder: checkout.path.clone(),
        };
        self.chats.entry(conversation_id).going_to = Some(to.clone());
        if !self.start_handoff(conversation_id, kind, None, Some(to), cx) {
            self.report(conversation_id, "Couldn't go on there", BUSY, cx);
        }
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
            if self
                .chats
                .live(id)
                .is_some_and(|live| !live.held.is_empty())
            {
                chats.waiting.push(kind);
            } else if self.stops_work(id) {
                chats.working.push(kind);
            }
        }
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
            let targets = this.read_with(cx, |this, _| {
                ids.iter()
                    .filter_map(|id| this.send_target(id))
                    .collect::<Vec<_>>()
            });
            smol::unblock(move || {
                for target in targets.unwrap_or_default() {
                    target.harness.release(&target.session);
                }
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
