//! The Worktrees page: where new worktrees go, and all there are with the
//! space they take, in the place that is used now and in earlier ones.
//!
//! openAE never deletes a worktree on its own, so this is where the user sees
//! what has piled up. Everything is read in the background, sizes last.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use git::WorktreeState;
use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Div, Entity, EventEmitter, PathPromptOptions, SharedString, Subscription,
    Window, div,
};
use projects::folder_name;

use super::SettingsWindow;
use super::controls::{Setting, group, stacked_row};
use crate::chat::at_work;
use crate::chat::store::FolderChats;
use crate::project_store::ProjectStore;
use crate::settings_store::SettingsStore;
use crate::ui::{self, Button, color, space, text};
use crate::worktrees::overview::{self, OnFolder, OnRow, ProjectLines, Section};
use crate::worktrees::places::{Found, Place, PlaceKind, Step, Wanted};
use crate::worktrees::rows::{Line, RowAction, count, disk_size};
use crate::worktrees::{self, removal};

/// The user wants to work in a worktree, maybe in a window of its own.
pub(super) struct OpenWorktree {
    path: PathBuf,
    new_window: bool,
}

/// All worktrees there are, as the page lists them.
pub(super) struct WorktreesPage {
    settings: Entity<SettingsStore>,
    projects: Entity<ProjectStore>,
    /// The settings window, where the user is asked before one goes.
    window: AnyWindowHandle,
    /// Once they were read.
    places: Option<Vec<Place>>,
    unknown: Vec<PathBuf>,
    states: HashMap<PathBuf, Option<WorktreeState>>,
    /// The folders that were left behind when Git let go of their worktree.
    leftovers: HashSet<PathBuf>,
    sizes: HashMap<PathBuf, u64>,
    /// Sizes are still being added up.
    reading: bool,
    /// Set to stop the reading that goes on.
    stop: Arc<AtomicBool>,
    /// What was last seen of what decides which there are.
    seen: Seen,
    _subscriptions: Vec<Subscription>,
}

/// The worktrees openAE knows, how many are being deleted, and the places.
type Seen = (Vec<i64>, usize, String, Vec<String>);

impl EventEmitter<OpenWorktree> for WorktreesPage {}

impl Drop for WorktreesPage {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl WorktreesPage {
    fn new(
        settings: Entity<SettingsStore>,
        projects: Entity<ProjectStore>,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&projects, |this, _, cx| this.changed(cx)),
            cx.observe(&settings, |this, _, cx| this.changed(cx)),
        ];
        let mut this = Self {
            settings,
            projects,
            window,
            places: None,
            unknown: Vec::new(),
            states: HashMap::new(),
            leftovers: HashSet::new(),
            sizes: HashMap::new(),
            reading: false,
            stop: Arc::default(),
            seen: Seen::default(),
            _subscriptions: subscriptions,
        };
        this.seen = this.look(cx);
        this.read(cx);
        this
    }

    fn look(&self, cx: &App) -> Seen {
        let projects = self.projects.read(cx);
        let settings = self.settings.read(cx).settings();
        (
            projects
                .all_worktrees()
                .iter()
                .map(|worktree| worktree.id)
                .collect(),
            projects.removing_count(),
            settings.worktree_folder.clone(),
            settings.former_worktree_folders.clone(),
        )
    }

    /// Reads again when a worktree came or went, or the place is another.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let now = self.look(cx);
        if now != self.seen {
            self.seen = now;
            self.read(cx);
        }
        cx.notify();
    }

    /// Reads all of it again. What is on show stays until then, and sizes
    /// that are known aren't added up again.
    fn read(&mut self, cx: &mut Context<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        self.reading = true;
        let wanted = Wanted::new(self.settings.read(cx).settings(), self.projects.read(cx));
        let measured: HashSet<PathBuf> = self.sizes.keys().cloned().collect();
        let (tell, told) = smol::channel::unbounded();
        let own = stop.clone();
        smol::unblock(move || {
            wanted.read(&measured, &own, |step| {
                tell.try_send(step).ok();
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = told.recv().await {
                let goes_on = this.update(cx, |this, cx| {
                    if stop.load(Ordering::Relaxed) {
                        return false;
                    }
                    this.take(step);
                    cx.notify();
                    true
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                if !stop.load(Ordering::Relaxed) {
                    this.reading = false;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn take(&mut self, step: Step) {
        match step {
            Step::Listed(places, unknown) => {
                // Another one may be made in the folder of one that is gone.
                let found = places.iter().flat_map(|place| &place.worktrees);
                let listed: HashSet<&PathBuf> =
                    found.map(|found| &found.path).chain(&unknown).collect();
                self.sizes.retain(|path, _| listed.contains(path));
                self.states.retain(|path, _| listed.contains(path));
                self.leftovers.retain(|path| listed.contains(path));
                self.places = Some(places);
                self.unknown = unknown;
            }
            Step::State(path, state, leftover) => {
                if leftover {
                    self.leftovers.insert(path.clone());
                } else {
                    self.leftovers.remove(&path);
                }
                self.states.insert(path, state);
            }
            Step::Size(path, size) => {
                self.sizes.insert(path, size);
            }
        }
    }

    fn act(&mut self, path: &Path, action: RowAction, cx: &mut Context<Self>) {
        match action {
            RowAction::Open | RowAction::OpenWindow => cx.emit(OpenWorktree {
                path: path.to_path_buf(),
                new_window: action == RowAction::OpenWindow,
            }),
            RowAction::Stay => removal::stay(path, &self.projects, cx),
            // These rows name neither.
            RowAction::OpenChat(_) | RowAction::OpenPull(_) => {}
            RowAction::Remove => removal::ask(path, &self.projects, self.window, cx),
            RowAction::CleanUp => removal::clean_up(path, &self.projects, self.window, cx),
        }
    }

    /// The space the folders of `found` take. `None` until one is known.
    fn size_of<'a>(&self, found: impl IntoIterator<Item = &'a Found>) -> Option<u64> {
        found
            .into_iter()
            .filter_map(|found| self.sizes.get(&found.path))
            .copied()
            .reduce(|all, size| all + size)
    }

    fn line(&self, found: &Found, cx: &App) -> Line {
        let state = self.states.get(&found.path);
        let known = state.cloned().flatten();
        let chats = found.checkout.as_ref().and_then(|checkout| {
            let store = at_work::store_of(&found.project.1, cx)?;
            Some(store.read(cx).chats_in(checkout.id))
        });
        // The chats themselves are for the project's own tab.
        let chats = chats.map(|chats| FolderChats {
            chats: Vec::new(),
            ..chats
        });
        let leftover = self.leftovers.contains(&found.path);
        Line {
            path: found.path.clone(),
            name: folder_name(&found.path).into(),
            there: found.there,
            locked: found.locked,
            ours: found.ours,
            leftover,
            leaving: found
                .checkout
                .as_ref()
                .is_some_and(|checkout| self.is_leaving(checkout.id, cx)),
            repo_gone: found.there && !found.repo_there && !leftover,
            unread: match (state, &known) {
                (_, Some(_)) => None,
                (None, None) => Some("Looking…"),
                (Some(_), None) => Some("Git can't read it"),
            },
            changed: known.as_ref().map_or(0, |state| state.changed),
            own_commits: known.as_ref().map_or(0, |state| state.own_commits),
            branch: known.and_then(|state| state.branch),
            size: self.sizes.get(&found.path).copied(),
            chats: chats.unwrap_or_default(),
            doing: worktrees::doing(self.projects.read(cx), &found.path, found.checkout.as_ref()),
            ..Line::default()
        }
    }

    fn is_leaving(&self, checkout: i64, cx: &App) -> bool {
        let checkout = self.projects.read(cx).checkout(checkout);
        checkout.is_some_and(|checkout| checkout.leaving)
    }

    fn section(&self, id: usize, place: &Place, cx: &App) -> Section {
        let (title, about) = match place.kind {
            PlaceKind::Current => ("Current place", None),
            PlaceKind::Old => ("Old place", None),
            PlaceKind::Elsewhere => ("In other folders", Some("Each in a folder you picked.")),
            PlaceKind::Foreign => (
                "Not made by openAE",
                Some("You or an agent did, or openAE can't tell. Removing them is left to you."),
            ),
        };
        let root = place.root.as_ref().map(|root| root.display().to_string());
        let note = if !place.there && !place.worktrees.is_empty() {
            Some("This folder isn't there right now. It may be on a drive that isn't connected.")
        } else if place.worktrees.is_empty() {
            Some("There are no worktrees here yet.")
        } else {
            None
        };
        let projects = place
            .worktrees
            .chunk_by(|one, next| one.project.1 == next.project.1)
            .map(|found| ProjectLines {
                name: found[0].project.0.clone().into(),
                path: found[0].project.1.display().to_string().into(),
                size: self.size_of(found),
                lines: found.iter().map(|found| self.line(found, cx)).collect(),
            })
            .collect();
        Section {
            id,
            title: title.into(),
            about: about.map_or_else(|| root.unwrap_or_default().into(), SharedString::from),
            size: self.size_of(&place.worktrees),
            note: note.map(SharedString::from),
            projects,
        }
    }

    /// How many there are and what they take, of those openAE made.
    fn total(&self) -> String {
        let ours: Vec<&Found> = self
            .places
            .iter()
            .flatten()
            .filter(|place| place.kind != PlaceKind::Foreign)
            .flat_map(|place| &place.worktrees)
            .collect();
        let projects: HashSet<&PathBuf> = ours.iter().map(|found| &found.project.1).collect();
        let mut words = format!(
            "{} · {}",
            count(projects.len(), "project"),
            count(ours.len(), "worktree")
        );
        if let Some(size) = self.size_of(ours.iter().copied()) {
            words.push_str(&format!(" · {}", disk_size(size)));
        }
        if self.reading && !ours.is_empty() {
            words.push_str(" so far…");
        }
        words
    }
}

impl Render for WorktreesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(places) = &self.places else {
            return v_flex().w_full().child(ui::note("Looking for worktrees…"));
        };
        let view = cx.weak_entity();
        let on: OnRow = Rc::new(move |path, action, cx| {
            view.update(cx, |this, cx| this.act(path, action, cx)).ok();
        });
        let sections: Vec<_> = places
            .iter()
            .enumerate()
            .map(|(id, place)| overview::section(&self.section(id, place, cx), &on))
            .collect();
        let unknown: Vec<_> = self
            .unknown
            .iter()
            .map(|folder| (folder.clone(), self.sizes.get(folder).copied()))
            .collect();
        let show: OnFolder = Rc::new(|path, cx| cx.reveal_path(path));
        v_flex()
            .w_full()
            .gap(space::s6())
            .child(
                h_flex()
                    .w_full()
                    .gap(space::s2())
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(text::lg())
                            .child(self.total()),
                    )
                    .child(
                        ui::icon_button(
                            "worktrees-page-refresh",
                            IconName::RefreshCw,
                            "Look again",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sizes.clear();
                            this.states.clear();
                            this.read(cx);
                            cx.notify();
                        })),
                    ),
            )
            .children(sections)
            .when(!unknown.is_empty(), |page| {
                page.child(overview::unknown(&unknown, &show))
            })
    }
}

impl SettingsWindow {
    /// Starts reading the worktrees, once the page shows for the first time.
    pub(super) fn load_worktrees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.worktrees.is_some() {
            return;
        }
        let Some((_, workspace)) = self.workspace(cx) else {
            return;
        };
        let projects = workspace.read(cx).project_store().clone();
        let (settings, handle) = (self.settings.clone(), window.window_handle());
        let page = cx.new(|cx| WorktreesPage::new(settings, projects, handle, cx));
        cx.subscribe_in(&page, window, |this, _, open: &OpenWorktree, window, cx| {
            let (path, new_window) = (open.path.clone(), open.new_window);
            if let Some((target, workspace)) = this.workspace(cx) {
                this.close(window, cx);
                cx.defer(move |cx| {
                    target
                        .update(cx, |_, window, cx| {
                            window.activate_window();
                            workspace.update(cx, |workspace, cx| {
                                if new_window {
                                    workspace.open_path_window(path, window, cx);
                                } else {
                                    workspace.open_path(path, window, cx);
                                }
                            });
                        })
                        .ok();
                });
            }
        })
        .detach();
        self.worktrees = Some(page);
    }

    /// The window these settings were opened over, with its workspace.
    fn workspace(
        &self,
        cx: &App,
    ) -> Option<(AnyWindowHandle, Entity<crate::workspace::Workspace>)> {
        let window = self.over?;
        Some((window, crate::windows::workspace_in(window, cx)?.upgrade()?))
    }

    pub(super) fn worktrees_page(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        vec![
            group("New worktrees", vec![self.worktree_folder_row(cx)]),
            div().w_full().children(self.worktrees.clone()),
        ]
    }

    /// Where new worktrees go, picked as a folder.
    fn worktree_folder_row(&self, cx: &mut Context<Self>) -> Div {
        let folder = Setting {
            id: "worktree-folder",
            title: "Folder for worktrees",
            about: "openAE keeps them in a folder of its own, openAE-worktrees, sorted by project. Another place is for new ones only: the ones you have stay where they are, and are listed here until you remove them.",
            get: |settings| settings.worktree_folder.clone(),
            set: |settings, folder| settings.choose_worktree_folder(folder),
        };
        let chosen = self.settings.read(cx).settings().chosen_worktree_folder();
        let words = worktrees::root(chosen.as_deref()).map_or_else(
            || "Beside each project".to_owned(),
            |root| root.display().to_string(),
        );
        let control = h_flex()
            .w_full()
            .min_w_0()
            .gap(space::s3())
            .items_center()
            .child(
                Button::new("worktree-folder-pick")
                    .label("Choose…")
                    .secondary()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.pick_worktree_folder(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_start()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(words),
            );
        stacked_row(
            folder.title,
            folder.about,
            control,
            self.reset_setting(&folder, cx),
        )
    }

    fn pick_worktree_folder(&self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Put worktrees here".into()),
        });
        let settings = self.settings.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| {
                    settings.choose_worktree_folder(folder.to_string_lossy().into_owned());
                });
            });
        })
        .detach();
    }
}
