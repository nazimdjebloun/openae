//! The Worktrees tab: every folder the project is worked on in, what is in
//! each, who works there, and a way to open, make and remove them.
//!
//! It reads Git itself, in the background, as it is about folders no other
//! view looks at. Those that agents or the user made in a terminal are listed
//! too; openAE only offers to remove the ones it made. What a click does is
//! the workspace's part (see `workspace::worktree_tabs`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use forge::PrState;
use gpui_kit::assets::IconName;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Global,
    SharedString, Subscription, Task, Window, div,
};
use projects::{ProjectId, folder_name, path_key};

use crate::chat::ChatStore;
use crate::chat::store::FolderChats;
use crate::github::forge_store::{ForgeChanged, ForgeStore};
use crate::project_store::{Checkout, ProjectStore};
use crate::tab::{self, TabActivated, TabPanel};
use crate::ui::tokens;
use crate::ui::{self, Button, color, size, space, text};

pub(crate) mod overview;
pub(crate) mod places;
pub(crate) mod removal;
pub(crate) mod rows;

use rows::{Line, RowAction, Standing, disk_size};

/// Where the folder of all worktrees is, when the settings name a place.
#[derive(Default)]
struct Chosen(Option<PathBuf>);

impl Global for Chosen {}

/// Takes over where the settings put new worktrees.
pub(crate) fn set_home(chosen: Option<PathBuf>, cx: &mut App) {
    cx.default_global::<Chosen>().0 = chosen;
}

/// The folder all worktrees go in, `chosen` being where the settings put it.
/// `None` when they don't and this system names no home folder.
pub(crate) fn root(chosen: Option<&Path>) -> Option<PathBuf> {
    // A test never writes in the user's home.
    let home = || (!cfg!(test)).then(dirs::home_dir).flatten();
    let within = chosen.map(Path::to_path_buf).or_else(home)?;
    Some(git::worktrees_root(&within))
}

/// The one new worktrees of the repo at `main` go in.
pub(crate) fn root_for(main: &Path, chosen: Option<&Path>) -> PathBuf {
    root(chosen).unwrap_or_else(|| git::worktrees_root(main.parent().unwrap_or(main)))
}

fn chosen(cx: &App) -> Option<PathBuf> {
    cx.try_global::<Chosen>()?.0.clone()
}

/// Where a worktree for `branch` of the repo at `main` usually goes, to show.
pub(crate) fn usual_folder(main: &Path, branch: &str, cx: &App) -> PathBuf {
    let home = root_for(main, chosen(cx).as_deref()).join(git::project_folder_name(main));
    git::worktree_folder(&home, branch)
}

/// Where the worktree for `branch` of the repo at `main` goes, which is about
/// to be made.
pub(crate) fn folder_for(main: &Path, branch: &str, cx: &App) -> Task<PathBuf> {
    let (main, branch) = (main.to_path_buf(), branch.to_owned());
    let root = root_for(&main, chosen(cx).as_deref());
    cx.background_spawn(async move {
        git::keep_out_of_git(&root);
        git::free_worktree_folder(&git::worktree_home(&root, &main), &branch)
    })
}

/// What openAE does with the worktree at `path` right now, in words.
pub(crate) fn doing(
    projects: &ProjectStore,
    path: &Path,
    checkout: Option<&Checkout>,
) -> Option<SharedString> {
    if projects.is_removing(path) {
        return Some("Removing…".into());
    }
    let command = projects.setting_up(checkout?.id)?;
    Some(format!("Running {command}").into())
}

/// What the user wants done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreesEvent {
    /// Show the folder in this window.
    Open(PathBuf),
    /// Show it in a window of its own.
    OpenWindow(PathBuf),
    /// Turn to a chat, in the folder it works in.
    OpenChat(String),
    /// Show a pull request.
    OpenPull(u64),
    /// Delete the worktree, after asking.
    Remove(PathBuf),
    /// Delete all of these, after asking once: nothing would be missed.
    RemoveAll(Vec<PathBuf>),
    /// One that was to go once its folder is free stays.
    Stay(PathBuf),
    /// Forget a worktree whose folder is gone.
    CleanUp(PathBuf),
    /// Make one.
    New,
    /// Change what new ones get.
    Setup,
}

/// How many branches GitHub is asked about.
const MOST_ASKED: usize = 20;

/// One folder as it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Found {
    path: PathBuf,
    is_main: bool,
    /// The folder is there.
    there: bool,
    locked: bool,
    branch: Option<String>,
    changed: usize,
    own_commits: usize,
    /// It is there, but Git can't say how it stands.
    unread: bool,
    /// Git has let go of it, and its folder was left behind.
    leftover: bool,
}

pub struct WorktreesPanel {
    /// `None` in a window without a project, which has no such tab.
    project: Option<ProjectId>,
    /// The folder on show in this window.
    shown: PathBuf,
    projects: Entity<ProjectStore>,
    chats: Entity<ChatStore>,
    forge: Entity<ForgeStore>,
    found: Option<Vec<Found>>,
    /// The project folder is in a Git repository.
    is_repo: bool,
    error: Option<SharedString>,
    reading: bool,
    /// Asked for once more while it was being read.
    again: bool,
    /// The newest pull request of each branch.
    pulls: HashMap<String, (u64, PrState)>,
    asked: HashSet<String>,
    /// How much disk the ones that can go take.
    sizes: HashMap<PathBuf, u64>,
    /// Set to stop adding those up.
    stop: Arc<AtomicBool>,
    /// What the chats of each folder were last seen to do.
    at_work: Vec<(i64, FolderChats)>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for WorktreesPanel {}
impl EventEmitter<TabActivated> for WorktreesPanel {}
impl EventEmitter<WorktreesEvent> for WorktreesPanel {}

impl Focusable for WorktreesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for WorktreesPanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "worktrees"
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState::new(self.panel_name())
    }
}

impl TabPanel for WorktreesPanel {
    fn tab_face(&self, _: &App) -> (SharedString, AnyElement) {
        (
            "Worktrees".into(),
            tab::tab_icon(IconName::FolderGit2).into_any_element(),
        )
    }
}

impl Drop for WorktreesPanel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl WorktreesPanel {
    pub fn new(
        project: Option<ProjectId>,
        shown: PathBuf,
        projects: Entity<ProjectStore>,
        chats: Entity<ChatStore>,
        forge: Entity<ForgeStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |this, _, cx| {
                cx.emit(TabActivated);
                this.refresh(cx);
            }),
            // One was made, removed or renamed.
            cx.observe(&projects, |this, _, cx| this.refresh(cx)),
            // This store changes with every word of a reply.
            cx.observe(&chats, |this, _, cx| this.look_at_chats(cx)),
            cx.subscribe(&forge, |this, _, _: &ForgeChanged, cx| this.ask_pulls(cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.refresh(cx);
                }
            }),
        ];
        let mut this = Self {
            project,
            shown,
            projects,
            chats,
            forge,
            found: None,
            is_repo: true,
            error: None,
            reading: false,
            again: false,
            pulls: HashMap::new(),
            asked: HashSet::new(),
            sizes: HashMap::new(),
            stop: Arc::default(),
            at_work: Vec::new(),
            focus,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    fn checkouts(&self, cx: &App) -> Vec<Checkout> {
        self.project
            .as_ref()
            .map(|project| self.projects.read(cx).checkouts(project))
            .unwrap_or_default()
    }

    /// Reads every folder again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.reading, true) {
            self.again = true;
            return;
        }
        let known = self.checkouts(cx);
        let read = cx.background_spawn(async move { read(&known) });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.reading = false;
                match read {
                    Ok((is_repo, found)) => {
                        this.error = None;
                        this.is_repo = is_repo;
                        this.found = Some(found);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                this.look_at_chats(cx);
                this.ask_pulls(cx);
                this.add_up_sizes(cx);
                cx.notify();
                if std::mem::take(&mut this.again) {
                    this.refresh(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Draws again when a chat began, ended or waits, and reads again when
    /// an agent is done: it may have changed files.
    fn look_at_chats(&mut self, cx: &mut Context<Self>) {
        let chats = self.chats.read(cx);
        let at_work: Vec<_> = self
            .checkouts(cx)
            .iter()
            .map(|checkout| (checkout.id, chats.chats_in(checkout.id)))
            .collect();
        if at_work == self.at_work {
            return;
        }
        let busy = |all: &[(i64, FolderChats)]| -> usize {
            all.iter().map(|(_, chats)| chats.working.len()).sum()
        };
        let done = busy(&at_work) < busy(&self.at_work);
        self.at_work = at_work;
        cx.notify();
        if done {
            self.refresh(cx);
        }
    }

    /// Asks GitHub about the branches it wasn't asked about yet, once signed
    /// in. Without a sign-in the rows go without.
    fn ask_pulls(&mut self, cx: &mut Context<Self>) {
        let Ok((repo, forge)) = self.forge.read(cx).client(cx) else {
            return;
        };
        let branches: Vec<String> = self
            .found
            .iter()
            .flatten()
            .filter(|found| !found.is_main)
            .filter_map(|found| found.branch.clone())
            .filter(|branch| !self.asked.contains(branch))
            .take(MOST_ASKED.saturating_sub(self.asked.len()))
            .collect();
        if branches.is_empty() {
            return;
        }
        self.asked.extend(branches.iter().cloned());
        let read = smol::unblock(move || {
            branches
                .into_iter()
                .filter_map(|branch| {
                    let pulls = forge.branch_pull_requests(&repo, &branch).ok()?;
                    // The newest says how the branch stands now.
                    let pull = pulls.into_iter().max_by_key(|pull| pull.number)?;
                    Some((branch, (pull.number, pull.state)))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.pulls.extend(read);
                this.add_up_sizes(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Adds up how much space removing the ones that can go would free. That
    /// reads every file's size, so it is only done for those, once.
    fn add_up_sizes(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<PathBuf> = self
            .lines(cx)
            .into_iter()
            .filter(|line| line.safe() && !self.sizes.contains_key(&line.path))
            .map(|line| line.path)
            .collect();
        for path in wanted {
            // Not twice, while it is being added up.
            self.sizes.insert(path.clone(), 0);
            let (stop, folder) = (self.stop.clone(), path.clone());
            let size = smol::unblock(move || git::folder_size(&folder, &stop));
            cx.spawn(async move |this, cx: &mut gpui_kit::AsyncApp| {
                let size = size.await.unwrap_or(0);
                this.update(cx, |this, cx| {
                    this.sizes.insert(path, size);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// What the rows say, the project's own folder first.
    fn lines(&self, cx: &App) -> Vec<Line> {
        let projects = self.projects.read(cx);
        let checkouts = self.checkouts(cx);
        self.found
            .iter()
            .flatten()
            .map(|found| {
                let key = path_key(&found.path);
                let checkout = checkouts.iter().find(|known| path_key(&known.path) == key);
                let chats = checkout
                    .and_then(|known| self.at_work.iter().find(|(id, _)| *id == known.id))
                    .map(|(_, chats)| chats.clone())
                    .unwrap_or_default();
                Line {
                    name: folder_name(&found.path).into(),
                    is_main: found.is_main,
                    shown: path_key(&self.shown) == key,
                    there: found.there,
                    locked: found.locked,
                    ours: checkout.is_some_and(|known| known.ours),
                    leftover: found.leftover,
                    leaving: checkout.is_some_and(|known| known.leaving),
                    branch: found.branch.clone(),
                    changed: found.changed,
                    own_commits: found.own_commits,
                    pull: found
                        .branch
                        .as_ref()
                        .filter(|_| !found.is_main)
                        .and_then(|branch| self.pulls.get(branch))
                        .copied(),
                    size: self
                        .sizes
                        .get(&found.path)
                        .copied()
                        .filter(|size| *size > 0),
                    chats,
                    doing: doing(projects, &found.path, checkout),
                    unread: found.unread.then_some("Git can't read it"),
                    repo_gone: false,
                    path: found.path.clone(),
                }
            })
            .collect()
    }

    fn act(&mut self, path: &Path, action: RowAction, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        cx.emit(match action {
            RowAction::Open => WorktreesEvent::Open(path),
            RowAction::OpenWindow => WorktreesEvent::OpenWindow(path),
            RowAction::OpenChat(chat) => WorktreesEvent::OpenChat(chat),
            RowAction::OpenPull(number) => WorktreesEvent::OpenPull(number),
            RowAction::Stay => WorktreesEvent::Stay(path),
            RowAction::Remove => WorktreesEvent::Remove(path),
            RowAction::CleanUp => WorktreesEvent::CleanUp(path),
        });
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let name = self
            .project
            .as_ref()
            .and_then(|project| self.projects.read(cx).project(project))
            .map(|project| project.name)
            .unwrap_or_default();
        h_flex()
            .w_full()
            .gap(space::s2())
            .items_start()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space::s1())
                    .child(
                        div()
                            .truncate()
                            .text_size(text::lg())
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("Worktrees of {name}")),
                    )
                    .child(
                        div()
                            .text_size(text::sm())
                            .text_color(color::text_secondary())
                            .child(
                                "Separate folders of the same repo, each on its own branch, so \
                                 that agents don't get in each other's way.",
                            ),
                    ),
            )
            .child(
                ui::icon_button("worktrees-refresh", IconName::RefreshCw, "Refresh").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.pulls.clear();
                        this.asked.clear();
                        this.sizes.clear();
                        this.refresh(cx);
                    }),
                ),
            )
            .when(self.is_repo, |header| {
                header.child(
                    Button::new("worktrees-new")
                        .label("New worktree")
                        .icon(IconName::Plus)
                        .primary()
                        .small()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(WorktreesEvent::New))),
                )
            })
    }

    /// The folder on show, and the project's own if that is another.
    fn on_show(&self, lines: &[Line], cx: &mut Context<Self>) -> AnyElement {
        let mut top: Vec<&Line> = lines.iter().filter(|line| line.shown).collect();
        top.extend(lines.iter().filter(|line| line.is_main && !line.shown));
        self.list(0, &top, cx)
    }

    /// The worktrees that stand alike, under what that is.
    fn group(
        &self,
        standing: Standing,
        lines: &[Line],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let of: Vec<&Line> = lines
            .iter()
            .filter(|line| !line.shown && !line.is_main && line.standing() == standing)
            .collect();
        if of.is_empty() {
            return None;
        }
        let all = (standing == Standing::Safe).then(|| {
            let paths: Vec<PathBuf> = of.iter().map(|line| line.path.clone()).collect();
            let size: u64 = of.iter().filter_map(|line| line.size).sum();
            let what = match paths.len() {
                1 => "Remove it".to_owned(),
                many => format!("Remove all {many}"),
            };
            let words = if size > 0 {
                format!("{what} · frees {}", disk_size(size))
            } else {
                what
            };
            Button::new("worktrees-remove-all")
                .label(words)
                .secondary()
                .small()
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(WorktreesEvent::RemoveAll(paths.clone()));
                }))
        });
        let head = rows::group_head(standing.label(), of.len(), standing.tint(), all);
        let first = 100 * (standing as usize + 1);
        Some(
            v_flex()
                .w_full()
                .gap(space::s2())
                .child(head)
                .child(self.list(first, &of, cx))
                .into_any_element(),
        )
    }

    /// `lines` in one card. `first` keeps their ids apart from other cards'.
    fn list(&self, first: usize, lines: &[&Line], cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        rows::list_card()
            .children(lines.iter().enumerate().map(|(at, line)| {
                let (view, path) = (view.clone(), line.path.clone());
                rows::row(first, at, line, move |action, cx| {
                    view.update(cx, |this, cx| this.act(&path, action, cx)).ok();
                })
            }))
            .into_any_element()
    }

    /// Said while there are none.
    fn none_yet(&self) -> impl IntoElement + use<> {
        v_flex()
            .w_full()
            .py(space::s8())
            .gap(space::s1())
            .items_center()
            .text_center()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("No worktrees yet"),
            )
            .child(
                div()
                    .max_w(size::prompt())
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(
                        "Make one here, or pick \u{201c}New worktree\u{201d} under the message of \
                         a new chat.",
                    ),
            )
    }

    /// What a new worktree gets besides what is committed.
    fn setup(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let setup = self
            .project
            .as_ref()
            .map(|project| self.projects.read(cx).worktree_setup(project))
            .unwrap_or_default();
        let copies = if setup.copy.is_empty() {
            "Nothing is copied into it".to_owned()
        } else {
            format!("Copied into it: {}", setup.copy.join(", "))
        };
        let runs = match setup.command.trim() {
            "" => "no command runs in it".to_owned(),
            command => format!("then {command} runs"),
        };
        h_flex()
            .w_full()
            .gap(space::s2())
            .items_center()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(text::sm())
                            .font_weight(FontWeight::MEDIUM)
                            .child("What a new worktree gets"),
                    )
                    .child(
                        div()
                            .text_size(text::sm())
                            .text_color(color::text_secondary())
                            .child(format!("{copies}; {runs}.")),
                    ),
            )
            .child(
                Button::new("worktrees-setup")
                    .label("Change…")
                    .secondary()
                    .small()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(WorktreesEvent::Setup))),
            )
    }
}

/// Reads every folder of the project: the `known` ones, and those Git knows
/// besides. Blocking.
fn read(known: &[Checkout]) -> Result<(bool, Vec<Found>), String> {
    let Some(main) = known.iter().find(|checkout| checkout.is_main) else {
        return Ok((false, Vec::new()));
    };
    let info = git::open(&main.path).map_err(|error| error.to_string())?;
    let is_repo = info.is_some();
    let entries = match &info {
        Some(info) => git::read_worktrees(info).map_err(|error| error.to_string())?,
        None => Vec::new(),
    };
    let own = path_key(&main.path);
    let mut found = vec![look(&main.path, true, false, None)];
    for entry in entries {
        let Some(path) = entry.path.filter(|path| path_key(path) != own) else {
            continue;
        };
        // The repo's top, when the project is a folder inside of it.
        if entry.is_main && main.path.starts_with(&path) {
            continue;
        }
        let base = known
            .iter()
            .find(|checkout| path_key(&checkout.path) == path_key(&path))
            .and_then(|checkout| checkout.base_branch.as_deref());
        found.push(look(&path, false, entry.locked.is_some(), base));
    }
    // Git has forgotten these, but chats still work in them.
    for checkout in known.iter().filter(|checkout| !checkout.is_main) {
        let key = path_key(&checkout.path);
        if !found.iter().any(|found| path_key(&found.path) == key) {
            found.push(look(
                &checkout.path,
                false,
                false,
                checkout.base_branch.as_deref(),
            ));
        }
    }
    Ok((is_repo, found))
}

fn look(path: &Path, is_main: bool, locked: bool, base: Option<&str>) -> Found {
    let there = path.is_dir();
    let state = there
        .then(|| git::worktree_state(path, base).ok())
        .flatten();
    let leftover = there && !is_main && git::is_leftover(path);
    // One that was left behind isn't what a repo around it says. The project's
    // own folder may be no repo.
    let state = state.filter(|_| !leftover);
    let unread = there && !is_main && !leftover && state.is_none();
    let state = state.unwrap_or_default();
    Found {
        path: projects::normalize_path(path),
        is_main,
        there,
        locked,
        branch: state.branch,
        changed: state.changed,
        own_commits: state.own_commits,
        unread,
        leftover,
    }
}

impl Render for WorktreesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = self.lines(cx);
        let only_main = self.found.is_some() && lines.len() < 2;
        let groups: Vec<AnyElement> = Standing::ALL
            .into_iter()
            .filter_map(|standing| self.group(standing, &lines, cx))
            .collect();
        let page = v_flex()
            .w_full()
            .max_w(tokens::worktrees::PAGE)
            .p(space::s6())
            .gap(space::s6())
            .child(self.header(cx))
            .children(self.error.clone().map(ui::note_error))
            .children(
                (self.found.is_none() && self.error.is_none())
                    .then(|| ui::note("Reading the worktrees…")),
            )
            .when(self.found.is_some() && !self.is_repo, |page| {
                page.child(ui::note(
                    "This folder isn't a Git repository, so it has no worktrees.",
                ))
            })
            .when(self.is_repo, |page| {
                page.when(self.found.is_some(), |page| {
                    page.child(self.on_show(&lines, cx))
                })
                .children(groups)
                .when(only_main, |page| page.child(self.none_yet()))
                .child(div().w_full().h(size::hairline()).bg(color::separator()))
                .child(self.setup(cx))
            });
        div()
            .id("worktrees-scroll")
            .size_full()
            .track_focus(&self.focus)
            .overflow_y_scrollbar()
            .child(h_flex().w_full().items_start().justify_center().child(page))
    }
}
