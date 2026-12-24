//! The project registry and each project's saved workspace, kept in memory
//! for the whole app: one owner of `projects.json` and `projects/<id>.json`.
//!
//! Registry changes reach memory at once and are written in the background
//! in order, only the newest content of each file. A project's saved layout
//! is cached here once read and written atomically when it changes. A newer
//! `projects.json` is never overwritten (the registry starts empty and says
//! why). A corrupt per-project layout is set aside and a newer one left alone
//! and never written over, either way leaving every other project alone.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{AppContext, SharedString, Task};
use persist::{LoadProblem, unix_now};
use projects::state::{WindowBoundsState, WorkspaceState};
use projects::{
    PROJECTS_FILE, Project, ProjectId, ProjectsFile, folder_name_problem, load_project_state,
    load_projects, project_state_path, save_project_state, save_projects,
};

use crate::background_write::{BackgroundWrite, WriteDriver};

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

/// One write waiting for the background writer, oldest first.
enum Op {
    Registry(ProjectsFile),
    State(ProjectId, WorkspaceState),
    /// A removed project's saved layout, deleted in order with the writes so
    /// a layout write queued before the removal can't bring it back.
    DeleteState(ProjectId),
}

impl Op {
    /// Whether this op writes the same file as `other`, so `other` (queued
    /// later) makes it pointless.
    fn superseded_by(&self, other: &Op) -> bool {
        match (self, other) {
            (Op::Registry(_), Op::Registry(_)) => true,
            (Op::State(a, _) | Op::DeleteState(a), Op::State(b, _) | Op::DeleteState(b)) => a == b,
            _ => false,
        }
    }
}

/// The queue drops an older pending op when a newer one writes the same file.
fn op_superseded_by(older: &Op, newer: &Op) -> bool {
    older.superseded_by(newer)
}

/// What [`ProjectStore::create_project`] made.
pub struct Created {
    /// The new project.
    pub id: ProjectId,
    /// Set when the folder was made but `git init` failed.
    pub warning: Option<String>,
}

pub struct ProjectStore {
    /// The config folder holding `projects.json` and `projects/`; `None`
    /// keeps everything in memory (tests).
    dir: Option<PathBuf>,
    registry: ProjectsFile,
    /// Set when a newer openAE wrote `projects.json`: the file is left alone.
    locked: bool,
    /// Saved layouts read or written this run.
    states: HashMap<ProjectId, WorkspaceState>,
    /// Projects whose layout file a newer openAE wrote: never written over.
    locked_states: HashSet<ProjectId>,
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
    launch_note: Option<SharedString>,
    state_notes: HashMap<ProjectId, SharedString>,
    writer: WriteDriver<Op>,
    write_error: Option<SharedString>,
}

impl ProjectStore {
    /// Loads the registry from `dir` (`projects.json`) when one is given, or
    /// starts empty in memory.
    pub fn load(dir: Option<PathBuf>) -> Self {
        let (registry, problem) = match &dir {
            Some(dir) => load_projects(&dir.join(PROJECTS_FILE)),
            None => (ProjectsFile::default(), None),
        };
        let locked = matches!(problem, Some(LoadProblem::UnknownVersion(_)));
        let launch_note = problem.and_then(|problem| {
            let dir = dir.as_ref()?;
            let file = dir.join(PROJECTS_FILE);
            Some(match problem {
                LoadProblem::Partial(names) => format!(
                    "Some of the project list couldn't be read: {}.",
                    names.join(", ")
                ),
                LoadProblem::Corrupt(err) => format!(
                    "openAE started with an empty project list: the project file couldn't be read \
                     ({err}). The old file was kept as {}.",
                    persist::backup_path(&file).display()
                ),
                LoadProblem::UnknownVersion(version) => format!(
                    "openAE started with an empty project list: a newer openAE saved the project file \
                     (version {version}). The file was left untouched at {}.",
                    file.display()
                ),
            }
            .into())
        });
        let target = dir.clone();
        let writer = WriteDriver::new(op_superseded_by, move |op| match &target {
            Some(dir) => perform(dir, op).map_err(|err| err.to_string()),
            None => Ok(()),
        });
        Self {
            dir,
            registry,
            locked,
            states: HashMap::new(),
            locked_states: HashSet::new(),
            folders: HashMap::new(),
            looking: HashMap::new(),
            icons: HashMap::new(),
            resolving: None,
            launch_note,
            state_notes: HashMap::new(),
            writer,
            write_error: None,
        }
    }

    /// An empty store that keeps everything in memory (tests).
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::load(None)
    }

    /// The registry as loaded and changed.
    #[cfg(test)]
    pub fn registry(&self) -> &ProjectsFile {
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

    /// The project to open on launch: the last one, or else the most
    /// recently opened.
    pub fn last_or_recent(&self) -> Option<Project> {
        self.registry.last_or_recent().cloned()
    }

    /// Every project, most recently opened first.
    pub fn recent_first(&self) -> Vec<Project> {
        let mut projects = self.registry.projects.clone();
        projects.sort_by_key(|project| std::cmp::Reverse(project.last_opened_at));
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
        let answer = smol::block_on(smol::future::or(async { Some((&mut look).await) }, async {
            smol::Timer::after(FOLDER_WAIT).await;
            None
        }));
        match answer {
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

    /// Everything the user should know about the project registry: a launch
    /// problem or the last write's failure.
    pub fn problem(&self) -> Option<SharedString> {
        self.write_error
            .clone()
            .or_else(|| self.launch_note.clone())
    }

    /// What went wrong loading `id`'s saved layout, if anything.
    pub fn state_problem(&self, id: &ProjectId) -> Option<SharedString> {
        self.state_notes.get(id).cloned()
    }

    /// Hides [`Self::problem`] and any layout note until something new fails.
    pub fn dismiss_problem(&mut self, cx: &mut Context<Self>) {
        let had_problem = self.write_error.take().is_some()
            | self.launch_note.take().is_some()
            | !self.state_notes.is_empty();
        self.state_notes.clear();
        if had_problem {
            cx.notify();
        }
    }

    /// Also shows `note` about how the app started.
    pub fn add_note(&mut self, note: &str, cx: &mut Context<Self>) {
        self.launch_note = Some(match self.launch_note.take() {
            Some(first) => format!("{first}\n{note}").into(),
            None => note.to_owned().into(),
        });
        cx.notify();
    }

    fn note_state_problem(
        &mut self,
        id: &ProjectId,
        file: &Path,
        problem: LoadProblem,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .registry
            .get(id)
            .map(|project| project.name.clone())
            .unwrap_or_else(|| "this project".into());
        let message = match problem {
            LoadProblem::Partial(names) => format!(
                "Couldn't restore all of {name}'s open tabs: {}.",
                names.join(", ")
            ),
            LoadProblem::Corrupt(err) => format!(
                "Couldn't restore {name}'s open tabs ({err}). The old layout was kept as {}; \
                 the project's files are untouched.",
                persist::backup_path(file).display()
            ),
            LoadProblem::UnknownVersion(version) => {
                // Never write over what the newer openAE saved.
                self.locked_states.insert(id.clone());
                format!(
                    "Couldn't restore {name}'s open tabs: a newer openAE saved them (version \
                     {version}). The file was left untouched at {}, and this run won't save \
                     over it.",
                    file.display()
                )
            }
        };
        self.state_notes.insert(id.clone(), message.into());
        cx.notify();
    }

    /// Adds the folder at `path` to the registry unless it is already there,
    /// marks it opened and saves. Fails when the folder doesn't exist.
    pub fn add_path(&mut self, path: &Path, cx: &mut Context<Self>) -> Result<ProjectId, String> {
        if !path.is_dir() {
            return Err(format!("{} is not a folder.", path.display()));
        }
        let (id, _) = self.registry.add(path, unix_now());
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

    /// Removes `id` from the registry and deletes its saved layout: a layout
    /// is keyed by the project's id, so nothing could ever reopen it.
    pub fn remove(&mut self, id: &ProjectId, cx: &mut Context<Self>) {
        if self.registry.remove(id).is_none() {
            return;
        }
        self.states.remove(id);
        self.folders.remove(id);
        self.looking.remove(id);
        self.icons.remove(id);
        self.state_notes.remove(id);
        let keep_file = self.locked_states.remove(id);
        if self.dir.is_some() && !keep_file {
            self.queue_op(Op::DeleteState(id.clone()), cx);
        }
        self.registry_changed(cx);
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
        self.registry.touch_opened(id, unix_now());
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
        if self.dir.is_some() && !self.locked {
            self.queue_op(Op::Registry(self.registry.clone()), cx);
        }
    }

    /// `id`'s saved layout: from memory if seen this run, otherwise read from
    /// its own file. A corrupt file is set aside and noted; a newer one is
    /// noted and left alone.
    pub fn load_state(&mut self, id: &ProjectId, cx: &mut Context<Self>) -> Option<WorkspaceState> {
        if let Some(state) = self.states.get(id) {
            return Some(state.clone());
        }
        let dir = self.dir.clone()?;
        let path = project_state_path(&dir, id);
        let (state, problem) = load_project_state(&path);
        if let Some(problem) = problem {
            self.note_state_problem(id, &path, problem, cx);
        }
        if let Some(state) = &state {
            self.states.insert(id.clone(), state.clone());
        }
        state
    }

    /// Saves `id`'s layout in memory now and on disk in the background.
    pub fn save_state(&mut self, id: &ProjectId, state: WorkspaceState, cx: &mut Context<Self>) {
        // A project removed meanwhile (its window saving as it rebuilds) gets
        // no file.
        if self.registry.get(id).is_none() {
            return;
        }
        self.states.insert(id.clone(), state.clone());
        if self.dir.is_some() && !self.locked_states.contains(id) {
            self.queue_op(Op::State(id.clone(), state), cx);
        }
    }

    /// Writes everything queued now, on this thread, for the app closing.
    pub fn flush_blocking(&mut self) {
        if self.dir.is_none() {
            return;
        }
        if let Err(err) = self.writer.flush_blocking() {
            host::log::error("projects", format_args!("couldn't save: {err}"));
        }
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
        if self.dir.is_none() || self.locked {
            return;
        }
        self.queue_op(Op::Registry(self.registry.clone()), cx);
    }

    /// Queues `op`, dropping any queued op for the same file: only the
    /// newest content of each file needs writing.
    fn queue_op(&mut self, op: Op, cx: &mut Context<Self>) {
        self.writer.queue(op);
        self.write_soon(cx);
    }

    fn set_write_result(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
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

impl BackgroundWrite<Op> for ProjectStore {
    fn driver(&mut self) -> &mut WriteDriver<Op> {
        &mut self.writer
    }

    fn on_write_finished(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.set_write_result(result, cx);
    }
}

/// Runs `git init` in `path`; what went wrong, if it failed.
fn git_init(path: &Path) -> Option<String> {
    git::cli::run_git(path, &["init", "-q"], None)
        .err()
        .map(|err| format!("The project was created, but git init failed: {err}"))
}

/// Performs one queued op.
fn perform(dir: &Path, op: &Op) -> std::io::Result<()> {
    match op {
        Op::Registry(registry) => save_projects(&dir.join(PROJECTS_FILE), registry),
        Op::State(id, state) => save_project_state(&project_state_path(dir, id), state),
        Op::DeleteState(id) => match std::fs::remove_file(project_state_path(dir, id)) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        },
    }
}

#[cfg(test)]
mod tests {
    use assert_fs::TempDir;
    use assert_fs::prelude::*;
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{Folder, ProjectStore};
    use projects::state::WorkspaceState;
    use projects::{PROJECTS_FILE, load_projects, project_state_path};

    #[gpui_kit::test]
    fn adding_creating_and_switching_persist(cx: &mut TestAppContext) {
        let state_dir = TempDir::new().expect("temp dir");
        let work = TempDir::new().expect("temp dir");
        let store = cx.new(|_| ProjectStore::load(Some(state_dir.path().to_path_buf())));
        let id = store
            .update(cx, |store, cx| store.add_path(work.path(), cx))
            .expect("add");
        cx.run_until_parked();

        let created = store
            .update(cx, |store, cx| {
                store.create_project(work.path(), "fresh", false, cx)
            })
            .expect("create")
            .id;
        assert!(work.child("fresh").path().is_dir());
        cx.run_until_parked();
        assert_eq!(
            load_projects(state_dir.child(PROJECTS_FILE).path())
                .0
                .last_project,
            Some(created.clone())
        );

        store.update(cx, |store, cx| {
            store.save_state(&id, WorkspaceState::default(), cx);
            store.flush_blocking();
        });
        let state_file = project_state_path(state_dir.path(), &id);
        assert!(state_file.is_file());
        assert!(work.path().is_dir());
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

    #[gpui_kit::test]
    fn corrupt_project_state_only_sets_that_file_aside(cx: &mut TestAppContext) {
        let state_dir = TempDir::new().expect("temp dir");
        let work = TempDir::new().expect("temp dir");
        let store = cx.new(|_| ProjectStore::load(Some(state_dir.path().to_path_buf())));
        let id = store
            .update(cx, |store, cx| store.add_path(work.path(), cx))
            .expect("add");
        cx.run_until_parked();
        let path = project_state_path(state_dir.path(), &id);
        std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
        std::fs::write(&path, "{ broken").expect("write");
        let loaded = store.update(cx, |store, cx| store.load_state(&id, cx));
        assert!(loaded.is_none());
        assert!(store.read_with(cx, |store, _| store.state_problem(&id).is_some()));
        assert!(!path.exists());
        assert!(path.with_extension("json.bak").exists());
        // The registry is untouched.
        assert!(store.read_with(cx, |store, _| store.project(&id).is_some()));
    }
}
