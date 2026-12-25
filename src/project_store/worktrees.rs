//! The folders a project is worked on in: its own, and Git worktrees of it.
//! All of them share the project's tile and its chats.
//!
//! Git knows which worktrees there are. What is kept here is what it doesn't:
//! the ones chats work in, what they were made from, and whether openAE made
//! them, which is the only kind it offers to delete.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, Task};
use host::log::LogErr as _;
use projects::state::{CheckoutLayout, WorkspaceState};
use projects::{Project, ProjectId, folder_name, path_key};
use sessions::{Worktree, WorktreeSetup};

use super::{ProjectStore, answers_in_time};
use crate::when::unix_now_ms;

/// One folder a project is worked on in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkout {
    pub id: i64,
    pub project: ProjectId,
    pub path: PathBuf,
    /// The project's own folder, not a worktree.
    pub is_main: bool,
    /// openAE made it, and so may delete it.
    pub ours: bool,
    /// The branch it was made from.
    pub base_branch: Option<String>,
    /// The branch checked out there, as far as openAE knows.
    pub branch: Option<String>,
    /// It goes as soon as no program uses its folder.
    pub leaving: bool,
    /// It was removed; its chats can still be read.
    pub removed: bool,
}

impl Checkout {
    /// What it is called: a worktree's folder, which is named after the work.
    pub fn name(&self) -> SharedString {
        if self.is_main {
            "Project folder".into()
        } else {
            folder_name(&self.path).into()
        }
    }

    fn of_worktree(worktree: &Worktree) -> Self {
        Self {
            id: worktree.id,
            project: worktree.project.clone(),
            path: worktree.path.clone(),
            is_main: false,
            ours: worktree.ours,
            base_branch: worktree.base_branch.clone(),
            branch: worktree.branch.clone(),
            leaving: worktree.removal.is_some(),
            removed: worktree.removed_at.is_some(),
        }
    }

    /// The branch it had. openAE names a worktree's folder after its branch,
    /// which is what is left of those made before branches were kept.
    pub fn branch_name(&self) -> String {
        self.branch
            .clone()
            .unwrap_or_else(|| folder_name(&self.path))
    }
}

/// What a new worktree is to have checked out.
#[derive(Clone, Debug)]
pub enum NewWorktree {
    /// A new branch, named after the work these words ask for.
    Work(String),
    /// What the user typed: a branch that is there already, or the name of a
    /// new one, or words about the work. In a folder of theirs, if they gave
    /// one.
    Typed {
        text: String,
        folder: Option<PathBuf>,
    },
    /// A branch that is there already, in this folder if it is free.
    Branch { name: String, folder: PathBuf },
}

impl NewWorktree {
    /// Makes it for the repo at `main`. Blocking.
    fn make(
        &self,
        main: &Path,
        root: &Path,
        copy: &[String],
    ) -> Result<git::MadeWorktree, git::GitError> {
        match self {
            Self::Work(words) => {
                git::make_worktree(main, root, &git::worktree_name(words), None, copy)
            }
            Self::Branch { name, folder } => {
                git::make_worktree_of(main, root, name, Some(folder), copy)
            }
            Self::Typed { text, folder } => {
                let (text, folder) = (text.trim(), folder.as_deref());
                if git::find_branch(main, text).is_some() {
                    return git::make_worktree_of(main, root, text, folder, copy);
                }
                // One word is a name to take as it is: `feature/login`.
                let is_name =
                    !text.contains(char::is_whitespace) && git::branch_name_problem(text).is_none();
                let name = if is_name {
                    text.to_owned()
                } else {
                    git::worktree_name(text)
                };
                git::make_worktree(main, root, &name, folder, copy)
            }
        }
    }
}

/// A worktree that was just made for a chat.
#[derive(Clone, Debug)]
pub struct NewCheckout {
    pub checkout: Checkout,
    /// The files that were to be copied into it and couldn't be, with why.
    pub not_copied: Vec<String>,
}

impl ProjectStore {
    /// The folders `project` is worked on in: its own first, then its
    /// worktrees, oldest first.
    pub fn checkouts(&self, project: &ProjectId) -> Vec<Checkout> {
        let main = self.main_checkout(project);
        let worktrees = self
            .worktrees
            .iter()
            .filter(|worktree| &worktree.project == project && worktree.removed_at.is_none())
            .map(Checkout::of_worktree);
        main.into_iter().chain(worktrees).collect()
    }

    /// The ones of [`Self::checkouts`] that can be gone to: a folder may have
    /// been deleted behind openAE's back.
    pub fn checkouts_there(&self, project: &ProjectId) -> Vec<Checkout> {
        let mut found = self.checkouts(project);
        found.retain(|checkout| !self.gone.contains(&checkout.id));
        found
    }

    /// Looks which worktrees still have their folder, in the background.
    pub(super) fn look_at_worktrees(&mut self, cx: &mut Context<Self>) {
        let folders: Vec<(i64, PathBuf)> = self
            .worktrees
            .iter()
            .filter(|worktree| worktree.removed_at.is_none())
            .map(|worktree| (worktree.id, worktree.path.clone()))
            .collect();
        if folders.is_empty() {
            return;
        }
        let look = cx.background_spawn(async move {
            folders
                .into_iter()
                .filter(|(_, folder)| !folder.is_dir())
                .map(|(id, _)| id)
                .collect()
        });
        cx.spawn(async move |this, cx| {
            let gone = look.await;
            this.update(cx, |this, cx| {
                if this.gone != gone {
                    this.gone = gone;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The project's own folder.
    pub fn main_checkout(&self, project: &ProjectId) -> Option<Checkout> {
        self.registry.get(project).map(|project| Checkout {
            id: project.main_checkout,
            project: project.id.clone(),
            path: project.path.clone(),
            is_main: true,
            ours: false,
            base_branch: None,
            branch: None,
            leaving: false,
            removed: false,
        })
    }

    /// A checkout of a project in the list, one that was removed too.
    pub fn checkout(&self, id: i64) -> Option<Checkout> {
        if let Some(worktree) = self.worktrees.iter().find(|worktree| worktree.id == id) {
            return Some(Checkout::of_worktree(worktree));
        }
        let project = self
            .registry
            .projects
            .iter()
            .find(|project| project.main_checkout == id)?;
        self.main_checkout(&project.id)
    }

    /// The worktrees of `project` that were removed, which chats may still
    /// name.
    pub fn removed_checkouts(&self, project: &ProjectId) -> HashSet<i64> {
        self.worktrees
            .iter()
            .filter(|worktree| &worktree.project == project && worktree.removed_at.is_some())
            .map(|worktree| worktree.id)
            .collect()
    }

    /// A project in the list, or one that was taken off it and kept.
    pub fn listed_or_removed(&self, id: &ProjectId) -> Option<Project> {
        let all = self.registry.projects.iter().chain(&self.registry.removed);
        all.into_iter().find(|project| &project.id == id).cloned()
    }

    /// The worktrees of every project, those taken off the list too, without
    /// the ones that were removed.
    pub fn all_worktrees(&self) -> Vec<Checkout> {
        self.worktrees
            .iter()
            .filter(|worktree| worktree.removed_at.is_none())
            .map(Checkout::of_worktree)
            .collect()
    }

    /// How many worktrees are being deleted.
    pub fn removing_count(&self) -> usize {
        self.removing.len()
    }

    /// The worktree in the folder at `path`, whichever project it is of.
    pub fn worktree_at(&self, path: &Path) -> Option<Checkout> {
        let key = path_key(path);
        self.worktrees
            .iter()
            .find(|worktree| worktree.removed_at.is_none() && path_key(&worktree.path) == key)
            .map(Checkout::of_worktree)
    }

    /// The checkout the project's window showed last, its own folder if that
    /// one is gone.
    pub fn last_checkout(&self, project: &ProjectId) -> Option<Checkout> {
        self.views
            .get(project)
            .and_then(|view| self.checkout(view.checkout?))
            .filter(|checkout| &checkout.project == project && !checkout.removed)
            .filter(Self::is_there)
            .or_else(|| self.main_checkout(project))
    }

    /// Whether a checkout's folder is there and answers in time.
    pub fn is_there(checkout: &Checkout) -> bool {
        let folder = checkout.path.clone();
        !checkout.removed && answers_in_time(move || folder.is_dir()) == Some(true)
    }

    /// Every folder `project` is worked on in, also when it was just taken
    /// off the list.
    pub fn folders_of(&self, project: &ProjectId) -> Vec<PathBuf> {
        let removed = self
            .registry
            .removed
            .iter()
            .find(|removed| &removed.id == project)
            .map(|removed| removed.path.clone());
        self.checkouts(project)
            .into_iter()
            .map(|checkout| checkout.path)
            .chain(removed)
            .collect()
    }

    /// Whether the folder at `path` is a listed project's, or a worktree of
    /// one.
    pub fn works_in(&self, path: &Path) -> bool {
        self.registry
            .projects
            .iter()
            .any(|project| project.path == path)
            || self.worktrees.iter().any(|worktree| {
                worktree.path == path
                    && worktree.removed_at.is_none()
                    && self.registry.get(&worktree.project).is_some()
            })
    }

    /// Whether the folder at `path` is a project's or a worktree of one, as
    /// far as openAE knows. For any other, Git has to be asked first.
    pub fn knows_folder(&self, path: &Path) -> bool {
        self.is_project_folder(path) || self.worktree_at(path).is_some()
    }

    fn is_project_folder(&self, path: &Path) -> bool {
        self.registry.find_by_path(path).is_some() || self.registry.removed_by_path(path).is_some()
    }

    /// Opens the folder at `path`: a worktree as one of the project its repo
    /// is, anything else as a project of its own ([`Self::add_path`]). `repo`
    /// is what [`git::folders_of_worktree`] says of a folder openAE doesn't
    /// know.
    pub fn open_folder(
        &mut self,
        path: &Path,
        repo: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> Result<Checkout, String> {
        let is_project = self.is_project_folder(path);
        if !self.knows_folder(path) {
            let project = repo
                .iter()
                .find_map(|folder| self.registry.find_by_path(folder))
                .map(|project| project.id.clone());
            if let Some(project) = project {
                return Ok(self.adopt_worktree(&project, path, cx));
            }
        }
        let id = self.add_path(path, cx)?;
        self.worktree_at(path)
            .filter(|worktree| !is_project && worktree.project == id)
            .or_else(|| self.main_checkout(&id))
            .ok_or_else(|| "That project is no longer in the list.".to_owned())
    }

    /// Has the next window on the project show `checkout`.
    pub fn show_next(&mut self, checkout: &Checkout, cx: &mut Context<Self>) {
        if let Some(state) = self.load_checkout(checkout) {
            self.save_state(&checkout.project, state, cx);
        }
    }

    /// How the window looked when it last showed `checkout`: what goes for
    /// the whole project, and that folder's own tabs.
    pub fn load_checkout(&self, checkout: &Checkout) -> Option<WorkspaceState> {
        let view = self.views.get(&checkout.project);
        let layout = self.layouts.get(&checkout.id);
        if view.is_none() && layout.is_none() && checkout.is_main {
            return None;
        }
        let mut view = view.cloned().unwrap_or_default();
        view.checkout = (!checkout.is_main).then_some(checkout.id);
        // A worktree nobody looked at yet starts without tabs.
        let layout = layout.cloned().unwrap_or_else(CheckoutLayout::default);
        Some(WorkspaceState { view, layout })
    }

    /// Takes the worktree at `path`, which openAE didn't make, as one of
    /// `project`'s. One that is known already is returned as it is.
    pub fn adopt_worktree(
        &mut self,
        project: &ProjectId,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Checkout {
        if let Some(known) = self.worktree_at(path) {
            return known;
        }
        self.keep_found(project, path, false, cx)
    }

    /// Takes the worktree at `path`, which openAE just made for the user in
    /// some other way than [`Self::make_worktree`].
    pub fn take_made(
        &mut self,
        project: &ProjectId,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Checkout {
        // An older one was in the same folder.
        if let Some(before) = self.worktree_at(path) {
            self.forget_worktree(before.id, cx);
        }
        let folder = path.to_path_buf();
        cx.background_spawn(async move { git::mark_made(&folder) })
            .detach();
        self.keep_found(project, path, true, cx)
    }

    fn keep_found(
        &mut self,
        project: &ProjectId,
        path: &Path,
        ours: bool,
        cx: &mut Context<Self>,
    ) -> Checkout {
        self.keep_worktree(
            Worktree {
                id: self.db.new_id(),
                project: project.clone(),
                path: projects::normalize_path(path),
                base_branch: None,
                base_commit: None,
                branch: None,
                ours,
                removal: None,
                created_at: unix_now_ms(),
                removed_at: None,
            },
            cx,
        )
    }

    /// Copies what the project's new worktrees need into `checkout`. Gives
    /// what couldn't be copied, with why.
    pub fn copy_into(&self, checkout: &Checkout, cx: &Context<Self>) -> Task<Vec<String>> {
        let Some(main) = self.main_checkout(&checkout.project) else {
            return Task::ready(Vec::new());
        };
        let copy = self.worktree_setup(&checkout.project).copy;
        let folder = checkout.path.clone();
        cx.background_spawn(async move { git::copy_files(&main.path, &folder, &copy) })
    }

    /// Whether the worktree at `path` is being deleted.
    pub fn is_removing(&self, path: &Path) -> bool {
        self.removing.contains(&path_key(path))
    }

    pub fn set_removing(&mut self, path: &Path, removing: bool, cx: &mut Context<Self>) {
        if removing {
            self.removing.insert(path_key(path));
        } else {
            self.removing.remove(&path_key(path));
        }
        cx.notify();
    }

    /// What the user was told would be lost with the worktree `id`, which goes
    /// as soon as its folder is free.
    pub fn agreed_loss(&self, id: i64) -> Option<git::AtStake> {
        let worktree = self.worktrees.iter().find(|worktree| worktree.id == id)?;
        serde_json::from_str(worktree.removal.as_deref()?)
            .log_err("worktrees", "read what a worktree's removal was agreed on")
    }

    /// Has the worktree `id` go once its folder is free, with what the user
    /// was told would be lost, or has it stay after all.
    pub fn set_leaving(&mut self, id: i64, agreed: Option<&git::AtStake>, cx: &mut Context<Self>) {
        let agreed = agreed.and_then(|agreed| {
            serde_json::to_string(agreed).log_err("worktrees", "keep what a removal was agreed on")
        });
        let Some(worktree) = self
            .worktrees
            .iter_mut()
            .find(|worktree| worktree.id == id && worktree.removal != agreed)
        else {
            return;
        };
        worktree.removal.clone_from(&agreed);
        self.store(cx, move |db| db.set_worktree_removal(id, agreed.as_deref()));
        cx.notify();
    }

    /// Keeps which branch is checked out in the worktree `id`, for when it is
    /// gone and a chat wants it back.
    pub fn keep_branch(&mut self, id: i64, branch: &str, cx: &mut Context<Self>) {
        let Some(worktree) = self
            .worktrees
            .iter_mut()
            .find(|worktree| worktree.id == id && worktree.branch.as_deref() != Some(branch))
        else {
            return;
        };
        worktree.branch = Some(branch.to_owned());
        let branch = branch.to_owned();
        self.store(cx, move |db| db.set_worktree_branch(id, &branch));
    }

    /// Makes a worktree of `project` with `what` checked out. A new branch
    /// starts from the last commit in the project's folder. `chosen` is the
    /// place the settings name.
    /// The project's files come along as set up; its command is not run.
    pub fn make_worktree(
        &mut self,
        project: &ProjectId,
        what: NewWorktree,
        chosen: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Task<Result<NewCheckout, String>> {
        let Some(main) = self.main_checkout(project) else {
            return Task::ready(Err("That project is no longer in the list.".to_owned()));
        };
        let copy = self.worktree_setup(project).copy;
        let project = project.clone();
        // One after the other: two at once could pick the same name.
        let turn = Arc::clone(&self.making);
        let made = cx.background_spawn(async move {
            let _turn = turn.lock().await;
            let root = crate::worktrees::root_for(&main.path, chosen.as_deref());
            what.make(&main.path, &root, &copy)
        });
        cx.spawn(async move |this, cx| {
            let made = made.await.map_err(|error| error.to_string())?;
            this.update(cx, |this, cx| {
                // An older one was in the same folder and went without
                // openAE hearing of it.
                if let Some(before) = this.worktree_at(&made.path) {
                    this.forget_worktree(before.id, cx);
                }
                let checkout = this.keep_worktree(
                    Worktree {
                        id: this.db.new_id(),
                        project,
                        path: projects::normalize_path(&made.path),
                        base_branch: made.base_branch,
                        base_commit: Some(made.base_commit),
                        branch: Some(made.branch),
                        ours: true,
                        removal: None,
                        created_at: unix_now_ms(),
                        removed_at: None,
                    },
                    cx,
                );
                NewCheckout {
                    checkout,
                    not_copied: made.not_copied,
                }
            })
            .map_err(|_| "openAE is closing".to_owned())
        })
    }

    fn keep_worktree(&mut self, worktree: Worktree, cx: &mut Context<Self>) -> Checkout {
        let checkout = Checkout::of_worktree(&worktree);
        self.worktrees.push(worktree.clone());
        self.store(cx, move |db| db.add_worktree(&worktree));
        cx.notify();
        checkout
    }

    /// Marks a worktree as gone. Its chats stay.
    pub fn forget_worktree(&mut self, id: i64, cx: &mut Context<Self>) {
        let now = unix_now_ms();
        let Some(worktree) = self
            .worktrees
            .iter_mut()
            .find(|worktree| worktree.id == id && worktree.removed_at.is_none())
        else {
            return;
        };
        worktree.removed_at = Some(now);
        worktree.removal = None;
        self.layouts.remove(&id);
        self.store(cx, move |db| db.remove_worktree(id, now).map(drop));
        cx.notify();
    }

    /// What new worktrees of `project` need.
    pub fn worktree_setup(&self, project: &ProjectId) -> WorktreeSetup {
        self.setups.get(project).cloned().unwrap_or_default()
    }

    /// Changes what new worktrees of `project` need.
    pub fn set_worktree_setup(
        &mut self,
        project: &ProjectId,
        setup: WorktreeSetup,
        cx: &mut Context<Self>,
    ) {
        if self.worktree_setup(project) == setup {
            return;
        }
        self.setups.insert(project.clone(), setup.clone());
        let project = project.clone();
        self.store(cx, move |db| db.save_worktree_setup(&project, &setup));
        cx.notify();
    }
}
