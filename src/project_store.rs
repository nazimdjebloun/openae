//! The projects and how each one's windows were left, kept in memory for the
//! whole app.
//!
//! A change reaches memory at once and the database after that, through the
//! queue the chats use too: a project is stored before a chat in it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{AppContext, SharedString, Task};
use host::log::LogErr as _;
use projects::state::{CheckoutLayout, ProjectView, WindowBoundsState, WorkspaceState};
use projects::{Project, ProjectId, Registry, folder_name_problem};
use sessions::{SavedProjects, SessionError, SessionStore, Worktree, WorktreeSetup};

use crate::chat::Database;
use crate::when::unix_now_ms;

mod setup;
mod worktrees;
pub use setup::SetupEnd;
pub use worktrees::{Checkout, NewCheckout, NewWorktree};

/// How long opening a project waits for its folder to answer. A folder on
/// this computer takes microseconds; Windows needs 20 seconds to give up on a
/// network drive that isn't there.
const FOLDER_WAIT: Duration = Duration::from_millis(100);

/// What is known about a project's folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Folder {
    /// It was there when last looked at, or nobody has looked yet.
    #[default]
    There,
    /// It isn't there.
    Gone,
    /// It hasn't answered yet: a network drive that is asleep or out of reach.
    Silent,
}

/// What [`ProjectStore::create_project`] made.
pub struct Created {
    /// The new project.
    pub id: ProjectId,
    /// Set when the folder was made but `git init` failed.
    pub warning: Option<String>,
}

pub struct ProjectStore {
    db: Database,
    registry: Registry,
    /// The projects as they were last given to the database, with their place
    /// in the list: only those that changed since are stored.
    stored: HashMap<ProjectId, (i64, Project)>,
    views: HashMap<ProjectId, ProjectView>,
    /// The tabs of each checkout, by its id.
    layouts: HashMap<i64, CheckoutLayout>,
    /// The worktrees of every project, those that are gone too, oldest first.
    worktrees: Vec<Worktree>,
    /// What each project's new worktrees need, where the user chose.
    setups: HashMap<ProjectId, WorktreeSetup>,
    /// The commands that run in new worktrees, by their checkout.
    setting_up: HashMap<i64, setup::SetupRun>,
    /// The worktrees that are being deleted, by [`path_key`].
    removing: HashSet<String>,
    /// The worktrees whose folder wasn't there when last looked.
    gone: HashSet<i64>,
    /// Held while a worktree is being made.
    making: Arc<smol::lock::Mutex<()>>,
    /// What each project's folder was when last looked at. Drawing only reads
    /// this: asking the disk there would stop the window for as long as a
    /// lost network drive takes.
    folders: HashMap<ProjectId, Folder>,
    /// The looks at folders that haven't answered yet.
    looking: HashMap<ProjectId, Task<()>>,
    /// Resolved avatar images. A project missing here hasn't been looked up.
    icons: HashMap<ProjectId, Option<PathBuf>>,
    /// The background favicon lookup, while one runs.
    resolving: Option<Task<()>>,
    write_error: Option<SharedString>,
}

impl ProjectStore {
    /// The projects as `saved` in `db`.
    pub fn new(db: Database, saved: SavedProjects) -> Self {
        let SavedProjects {
            registry,
            views,
            layouts,
            worktrees,
            setups,
        } = saved;
        Self {
            db,
            stored: rows(&registry).collect(),
            registry,
            views,
            layouts,
            worktrees,
            setups,
            setting_up: HashMap::new(),
            removing: HashSet::new(),
            gone: HashSet::new(),
            making: Arc::default(),
            folders: HashMap::new(),
            looking: HashMap::new(),
            icons: HashMap::new(),
            resolving: None,
            write_error: None,
        }
    }

    /// An empty store on a database that is only in memory (tests).
    #[cfg(test)]
    pub fn in_memory() -> Self {
        let db = SessionStore::open_in_memory().expect("open");
        Self::new(Database::new(db), SavedProjects::default())
    }

    /// The database they are stored in, with the chats.
    pub fn database(&self) -> Database {
        self.db.clone()
    }

    /// The registry as loaded and changed.
    #[cfg(test)]
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Projects in rail order: pinned first, then the user's own order.
    pub fn ordered(&self) -> Vec<Project> {
        self.registry.ordered().into_iter().cloned().collect()
    }

    /// A project by id.
    pub fn project(&self, id: &ProjectId) -> Option<Project> {
        self.registry.get(id).cloned()
    }

    /// The project to open on launch: the one opened last.
    pub fn last_opened(&self) -> Option<Project> {
        self.registry.last_opened().cloned()
    }

    /// Every project, most recently opened first.
    pub fn recent_first(&self) -> Vec<Project> {
        let mut projects = self.registry.projects.clone();
        projects.sort_by_key(|project| std::cmp::Reverse(project.opened_at));
        projects
    }

    /// The image to draw for `id`'s avatar, once the background lookup has
    /// found one.
    pub fn icon_for(&self, id: &ProjectId) -> Option<PathBuf> {
        self.icons.get(id).cloned().flatten()
    }

    /// What is known about `id`'s folder.
    pub fn folder(&self, id: &ProjectId) -> Folder {
        self.folders.get(id).copied().unwrap_or_default()
    }

    /// Looks at every project's folder again, in the background and each on
    /// its own, so one that doesn't answer holds up no other.
    pub fn look_at_folders(&mut self, cx: &mut Context<Self>) {
        for project in self.registry.projects.clone() {
            self.look_at_folder(&project, cx);
        }
        self.look_at_worktrees(cx);
    }

    fn look_at_folder(&mut self, project: &Project, cx: &mut Context<Self>) {
        if self.looking.contains_key(&project.id) {
            return;
        }
        let path = project.path.clone();
        if cfg!(test) {
            // The test scheduler takes no wake-ups from other threads.
            self.folder_answered(&project.id, &project.path, path.is_dir(), cx);
        } else {
            let look = smol::unblock(move || path.is_dir());
            self.wait_for_folder(project, look, cx);
        }
    }

    /// Takes the answer of `look` once it is there.
    fn wait_for_folder(
        &mut self,
        project: &Project,
        look: impl Future<Output = bool> + 'static,
        cx: &mut Context<Self>,
    ) {
        let (id, path) = (project.id.clone(), project.path.clone());
        let task = cx.spawn(async move |this, cx| {
            let there = look.await;
            this.update(cx, |this, cx| {
                this.looking.remove(&id);
                this.folder_answered(&id, &path, there, cx);
            })
            .ok();
        });
        self.looking.insert(project.id.clone(), task);
    }

    fn folder_answered(
        &mut self,
        id: &ProjectId,
        path: &Path,
        there: bool,
        cx: &mut Context<Self>,
    ) {
        // Removed or relinked meanwhile: the answer is about another folder.
        if self.registry.get(id).is_none_or(|now| now.path != path) {
            return;
        }
        let folder = if there { Folder::There } else { Folder::Gone };
        if self.folders.insert(id.clone(), folder).unwrap_or_default() != folder {
            cx.notify();
        }
        self.resolve_icons(cx);
    }

    /// Looks at `id`'s folder now, to open it, and waits [`FOLDER_WAIT`] at
    /// most. One that needs longer is [`Folder::Silent`]; the store notifies
    /// once it answers.
    pub fn look_before_opening(&mut self, id: &ProjectId, cx: &mut Context<Self>) -> Folder {
        let Some(project) = self.project(id) else {
            return Folder::Gone;
        };
        if self.looking.contains_key(id) && self.folder(id) != Folder::There {
            return self.folder(id);
        }
        let path = project.path.clone();
        if cfg!(test) {
            self.folder_answered(id, &project.path, path.is_dir(), cx);
            return self.folder(id);
        }
        let mut look = smol::unblock(move || path.is_dir());
        match wait_a_moment(&mut look) {
            Some(there) => self.folder_answered(id, &project.path, there, cx),
            None => {
                self.folders.insert(id.clone(), Folder::Silent);
                self.wait_for_folder(&project, look, cx);
                cx.notify();
            }
        }
        self.folder(id)
    }

    /// Looks up the avatar image of every project not looked up yet, off
    /// the main thread (a favicon search reads several paths per project).
    /// Folders that aren't there wait until they are.
    pub fn resolve_icons(&mut self, cx: &mut Context<Self>) {
        if self.resolving.is_some() {
            return;
        }
        let pending: Vec<Project> = self
            .registry
            .projects
            .iter()
            .filter(|project| !self.icons.contains_key(&project.id))
            .filter(|project| {
                matches!(project.icon, projects::ProjectIcon::Custom(_))
                    || self.folders.get(&project.id) == Some(&Folder::There)
            })
            .cloned()
            .collect();
        if pending.is_empty() {
            return;
        }
        let lookup = cx.background_spawn(async move {
            pending
                .into_iter()
                .map(|project| (project.id.clone(), project.icon_path()))
                .collect::<Vec<_>>()
        });
        self.resolving = Some(cx.spawn(async move |this, cx| {
            let found = lookup.await;
            this.update(cx, |this, cx| {
                this.resolving = None;
                for (id, icon) in found {
                    // A project removed meanwhile stays out.
                    if this.registry.get(&id).is_some() {
                        this.icons.insert(id, icon);
                    }
                }
                cx.notify();
                // Projects added or changed while this ran.
                this.resolve_icons(cx);
            })
            .ok();
        }));
    }

    /// Why the last change to the projects wasn't stored.
    pub fn problem(&self) -> Option<SharedString> {
        self.write_error.clone()
    }

    /// Hides [`Self::problem`] until something new fails.
    pub fn dismiss_problem(&mut self, cx: &mut Context<Self>) {
        if self.write_error.take().is_some() {
            cx.notify();
        }
    }

    /// Adds the folder at `path` to the registry unless it is already there,
    /// marks it opened and saves. A project that was removed comes back as it
    /// was. The folder of a worktree belongs to a project already, which is
    /// the one returned then. Fails when the folder doesn't exist.
    pub fn add_path(&mut self, path: &Path, cx: &mut Context<Self>) -> Result<ProjectId, String> {
        if !path.is_dir() {
            return Err(format!("{} is not a folder.", path.display()));
        }
        if let Some(worktree) = self.worktree_at(path) {
            let main = self
                .registry
                .projects
                .iter()
                .chain(&self.registry.removed)
                .find(|project| project.id == worktree.project)
                .map(|project| project.path.clone());
            if path.join(".git").is_file()
                && let Some(main) = main
            {
                return self.add_path(&main, cx);
            }
            // Something else is in the folder by now.
            self.forget_worktree(worktree.id, cx);
        }
        let db = &self.db;
        let id = self.registry.add(path, unix_now_ms(), || db.new_id());
        self.registry_changed(cx);
        Ok(id)
    }

    /// Creates a folder `name` under `parent`, optionally as a git
    /// repository, and adds it as a project. Once the folder exists the
    /// project is always added; a failed `git init` comes back as a warning.
    pub fn create_project(
        &mut self,
        parent: &Path,
        name: &str,
        init_git: bool,
        cx: &mut Context<Self>,
    ) -> Result<Created, String> {
        let name = name.trim();
        if let Some(problem) = folder_name_problem(name) {
            return Err(problem.into());
        }
        if !parent.is_dir() {
            return Err(format!("{} is not a folder.", parent.display()));
        }
        let path = parent.join(name);
        if path.exists() {
            return Err(format!("A folder named {name} already exists there."));
        }
        std::fs::create_dir(&path).map_err(|err| format!("Couldn't create the folder: {err}"))?;
        let warning = init_git.then(|| git_init(&path)).flatten();
        let id = self.add_path(&path, cx)?;
        Ok(Created { id, warning })
    }

    /// Takes `id` off the list. Its chats and its tabs come back with it when
    /// its folder is added again.
    pub fn remove(&mut self, id: &ProjectId, cx: &mut Context<Self>) {
        if !self.registry.remove(id, unix_now_ms()) {
            return;
        }
        self.forget_folder(id);
        self.registry_changed(cx);
    }

    /// Takes `id` off the list and deletes its chats. Its agents must have
    /// ended. The chats go one after the other in the background; the project
    /// itself is gone right away, and its folder can be added as a new one.
    pub fn remove_with_chats(&mut self, id: &ProjectId, cx: &mut Context<Self>) {
        let Some(project) = self.registry.forget(id) else {
            return;
        };
        self.views.remove(id);
        self.layouts.remove(&project.main_checkout);
        self.setups.remove(id);
        for worktree in self.worktrees.extract_if(.., |tree| &tree.project == id) {
            self.layouts.remove(&worktree.id);
        }
        self.forget_folder(id);
        self.store(cx, move |db| db.give_up_project(&project.id));
        self.db.clear_away();
        self.registry_changed(cx);
    }

    /// How many chats `id` has, once the database has counted them.
    pub fn count_chats(&self, id: &ProjectId) -> smol::channel::Receiver<Option<usize>> {
        let id = id.clone();
        self.db
            .ask(move |db| db.count_chats(&id).log_err("projects", "count the chats"))
    }

    fn forget_folder(&mut self, id: &ProjectId) {
        self.folders.remove(id);
        self.looking.remove(id);
        self.icons.remove(id);
    }

    /// Changes one project's name, color, icon or pin.
    pub fn update_project(
        &mut self,
        id: &ProjectId,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Project),
    ) {
        if let Some(project) = self.registry.get_mut(id) {
            let before = project.icon.clone();
            change(project);
            if project.icon != before {
                self.icons.remove(id);
            }
            self.registry_changed(cx);
        }
    }

    /// Moves `id` to where `target` is on the rail.
    pub fn move_project(&mut self, id: &ProjectId, target: &ProjectId, cx: &mut Context<Self>) {
        if self.registry.move_to(id, target) {
            self.registry_changed(cx);
        }
    }

    /// Points a project at a new folder, keeping its id, name and state.
    /// Refuses a folder that another project already uses.
    pub fn relink(
        &mut self,
        id: &ProjectId,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !path.is_dir() {
            return Err(format!("{} is not a folder.", path.display()));
        }
        if self.registry.get(id).is_none() {
            return Err("That project is no longer in the list.".into());
        }
        if let Some(other) = self.registry.find_by_path(path)
            && &other.id != id
        {
            return Err(format!(
                "{} is already in the list as {}.",
                path.display(),
                other.name
            ));
        }
        if let Some(removed) = self.registry.removed_by_path(path) {
            return Err(format!(
                "{} is the folder of {}, which you removed. Add it as a project to bring that one \
                 back.",
                path.display(),
                removed.name
            ));
        }
        if let Some(worktree) = self.worktree_at(path) {
            return Err(format!(
                "{} is a worktree, not a project's own folder.",
                worktree.path.display()
            ));
        }
        self.registry.relink(id, path);
        self.folders.remove(id);
        self.looking.remove(id);
        self.icons.remove(id);
        self.registry_changed(cx);
        Ok(())
    }

    /// Marks `id` opened now and as the project to reopen on launch.
    pub fn touch_opened(&mut self, id: &ProjectId, cx: &mut Context<Self>) {
        if self.registry.get(id).is_none() {
            return;
        }
        self.registry.touch_opened(id, unix_now_ms());
        self.registry_changed(cx);
    }

    /// Where the window used last was.
    pub fn last_window(&self) -> Option<WindowBoundsState> {
        self.registry.last_window
    }

    /// Keeps where a window is now, for the next launch.
    pub fn keep_window(&mut self, bounds: WindowBoundsState, cx: &mut Context<Self>) {
        if self.registry.last_window == Some(bounds) {
            return;
        }
        self.registry.last_window = Some(bounds);
        self.store(cx, move |db| db.save_last_window(&bounds));
    }

    /// How `id`'s window was left, with the checkout it showed, unless it
    /// never had one.
    pub fn load_state(&self, id: &ProjectId) -> Option<WorkspaceState> {
        self.load_checkout(&self.last_checkout(id)?)
    }

    /// Keeps how `id`'s window is left, what changed of it. The tabs are
    /// those of the checkout it shows.
    pub fn save_state(&mut self, id: &ProjectId, state: WorkspaceState, cx: &mut Context<Self>) {
        // A project removed meanwhile (its window saving as it rebuilds) keeps
        // what it had.
        let Some(checkout) = self.registry.get(id).map(|project| project.main_checkout) else {
            return;
        };
        let WorkspaceState { view, layout } = state;
        let checkout = view.checkout.unwrap_or(checkout);
        if self.views.get(id) != Some(&view) {
            self.views.insert(id.clone(), view.clone());
            let id = id.clone();
            self.store(cx, move |db| db.save_view(&id, &view));
        }
        if self.layouts.get(&checkout) != Some(&layout) {
            self.layouts.insert(checkout, layout.clone());
            self.store(cx, move |db| db.save_layout(checkout, &layout));
        }
    }

    /// Waits until everything is stored, for the app closing.
    pub fn flush_blocking(&self) {
        self.db.finish();
    }

    fn registry_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let new: Vec<Project> = self
            .registry
            .projects
            .iter()
            .filter(|project| !self.folders.contains_key(&project.id))
            .cloned()
            .collect();
        for project in new {
            self.look_at_folder(&project, cx);
        }
        self.resolve_icons(cx);
        let rows: HashMap<_, _> = rows(&self.registry).collect();
        let changed: Vec<_> = rows
            .iter()
            .filter(|(id, row)| self.stored.get(*id) != Some(*row))
            .map(|(_, row)| row.clone())
            .collect();
        self.stored = rows;
        if !changed.is_empty() {
            self.store(cx, move |db| db.save_projects(&changed));
        }
    }

    /// Stores something, and shows it when that fails.
    fn store(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&SessionStore) -> Result<(), SessionError> + Send + 'static,
    ) {
        let done = self.db.ask(move |db| {
            job(db).map_err(|error| {
                host::log::error("projects", format_args!("couldn't save: {error}"));
                error.to_string()
            })
        });
        cx.spawn(async move |this, cx| {
            if let Ok(result) = done.recv().await {
                this.update(cx, |this, cx| this.set_write_result(result, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn set_write_result(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        if result.is_err() {
            // The next change stores them all.
            self.stored.clear();
        }
        let error = result.err().map(|err| {
            SharedString::from(format!(
                "Couldn't save projects: {err}. openAE tries again on the next change."
            ))
        });
        if error != self.write_error {
            self.write_error = error;
            cx.notify();
        }
    }
}

/// What `look` says, unless it needs longer than [`FOLDER_WAIT`].
fn answers_in_time(look: impl FnOnce() -> bool + Send + 'static) -> Option<bool> {
    if cfg!(test) {
        return Some(look());
    }
    wait_a_moment(smol::unblock(look))
}

fn wait_a_moment(look: impl Future<Output = bool>) -> Option<bool> {
    smol::block_on(smol::future::or(async { Some(look.await) }, async {
        smol::Timer::after(FOLDER_WAIT).await;
        None
    }))
}

/// Every project with its place in the list, by its id.
fn rows(registry: &Registry) -> impl Iterator<Item = (ProjectId, (i64, Project))> {
    registry
        .projects
        .iter()
        .chain(&registry.removed)
        .zip(0..)
        .map(|(project, place)| (project.id.clone(), (place, project.clone())))
}

/// Runs `git init` in `path`; what went wrong, if it failed.
fn git_init(path: &Path) -> Option<String> {
    git::cli::run_git(path, &["init", "-q"], None)
        .err()
        .map(|err| format!("The project was created, but git init failed: {err}"))
}

#[cfg(test)]
mod tests {
    use assert_fs::TempDir;
    use assert_fs::prelude::*;
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{Folder, ProjectStore};
    use projects::state::{CheckoutLayout, ProjectView, WindowBoundsState, WorkspaceState};

    #[gpui_kit::test]
    fn projects_and_their_windows_are_stored(cx: &mut TestAppContext) {
        let work = TempDir::new().expect("temp dir");
        let store = cx.new(|_| ProjectStore::in_memory());
        let bounds = WindowBoundsState {
            x: 1.,
            y: 2.,
            width: 800.,
            height: 600.,
            maximized: true,
        };
        let state = WorkspaceState {
            view: ProjectView {
                sidebar_width: Some(321),
                ..ProjectView::default()
            },
            layout: CheckoutLayout {
                expanded: vec!["src".into()],
                ..CheckoutLayout::default()
            },
        };
        let (first, second) = store.update(cx, |store, cx| {
            let first = store.add_path(work.path(), cx).expect("add");
            let second = store
                .create_project(work.path(), "fresh", false, cx)
                .expect("create")
                .id;
            store.move_project(&second, &first, cx);
            store.save_state(&first, state.clone(), cx);
            store.keep_window(bounds, cx);
            // Its tabs come back with it.
            store.remove(&first, cx);
            (first, second)
        });
        assert!(work.child("fresh").path().is_dir());

        let again = |cx: &mut TestAppContext| {
            let db = store.read_with(cx, |store, _| store.database());
            let saved = db.direct().projects().expect("read");
            ProjectStore::new(db, saved)
        };
        let reopened = again(cx);
        assert_eq!(
            reopened.last_opened().map(|project| project.id),
            Some(second)
        );
        assert!(reopened.project(&first).is_none());
        assert_eq!(reopened.last_window(), Some(bounds));
        store.update(cx, |store, cx| {
            assert_eq!(store.add_path(work.path(), cx), Ok(first.clone()));
        });
        let reopened = again(cx);
        let kept = store.read_with(cx, |store, _| store.registry().clone());
        assert_eq!(reopened.registry(), &kept);
        assert_eq!(reopened.load_state(&first), Some(state));
        assert!(store.read_with(cx, |store, _| store.problem().is_none()));
    }

    #[gpui_kit::test]
    fn a_folder_that_goes_and_comes_back_is_noticed(cx: &mut TestAppContext) {
        let work = TempDir::new().expect("temp dir");
        let folder = work.child("project");
        folder.create_dir_all().expect("mkdir");
        let store = cx.new(|_| ProjectStore::in_memory());
        let id = store
            .update(cx, |store, cx| store.add_path(folder.path(), cx))
            .expect("add");
        let look = |cx: &mut TestAppContext| {
            store.update(cx, |store, cx| {
                store.look_at_folders(cx);
                store.folder(&id)
            })
        };
        assert_eq!(look(cx), Folder::There);
        std::fs::remove_dir(folder.path()).expect("rmdir");
        assert_eq!(look(cx), Folder::Gone);
        folder.create_dir_all().expect("mkdir");
        let opened = store.update(cx, |store, cx| store.look_before_opening(&id, cx));
        assert_eq!(opened, Folder::There);
    }
}
