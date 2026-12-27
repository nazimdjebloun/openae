//! The shell: title bar, icon rail, sidebar (files or source
//! control), and the main
//! well: a dock of panes, each with a strip of tabs showing files.
//! Tabs drag between panes and onto a pane's edge to split it.

use std::path::PathBuf;

use projects::state::{CheckoutLayout, WorkspaceState};
use projects::{Project, ProjectId};
use settings::SidebarSide;

use gpui_kit::component::command::CommandState;
use gpui_kit::component::dock::{DockArea, DockEvent, NodeId, PanelId};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, App, ClickEvent, Entity, FocusHandle, MouseButton, MouseMoveEvent, Subscription, Task,
    Window, div, px,
};

use crate::chat::at_work::{self, AgentsAtWork};
use crate::chat::unsent_projects::UnsentProjects;
use crate::chat::{ChatEvent, ChatStore, Folders, SessionList, pool};
use crate::editor::status_bar::{self};
use crate::files::documents::Documents;
use crate::files::file_tree::{FileTree, FileTreeEvent};
use crate::files::watcher::{Watcher, WatcherEvent};

use crate::git::diff_panel::{DiffPrefs, DiffSource, DiffTarget};
use crate::git::repo_store::RepoStore;
use crate::git::source_control::SourceControl;
use crate::perf;
use crate::project_store::{Checkout, Folder, ProjectStore};
use crate::provider_updates::ProviderUpdates;
use crate::settings_store::SettingsStore;
use crate::tab::{self};
use crate::ui::{self, OpenAeDockSkin, color, size, text};

mod agent_tabs;
mod browser_tabs;
mod chat_tabs;
mod closing;
mod command_handlers;
mod file_tabs;
mod github_tabs;
mod history_tabs;
mod kept;
mod new_tab;
mod panes;
mod persist;
mod project_switching;
mod quick_open;
mod rendering;
mod repos;
mod sidebar;
mod status;
mod tab_menu;
mod terminal_tabs;
#[cfg(test)]
mod tests;
mod worktree_tabs;

pub(crate) use closing::ends_with_openae;
pub(crate) use file_tabs::changed_since;
use project_switching::Ahead;

/// A click handler that runs a command, so a button and its shortcut share
/// one handler.
pub fn dispatch<A: Action + Clone>(action: A) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx)
}

/// A tab the window closed, kept so the last one can be opened again.
#[derive(Clone)]
enum ClosedTab {
    File(PathBuf),
    Diff(DiffTarget),
    History(crate::git::history_panel::HistoryScope),
    Chat {
        conversation_id: String,
        title: String,
    },
}

/// Which list the sidebar shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Files,
    SourceControl,
    GitHub,
    Chats,
}

impl Panel {
    /// Its name on the rail.
    fn name(self) -> &'static str {
        match self {
            Self::Files => "Explorer",
            Self::SourceControl => "Source control",
            Self::GitHub => "GitHub",
            Self::Chats => "Chats",
        }
    }
}

/// One pane of the dock, read from its layout.
#[derive(Debug)]
struct Pane {
    node: NodeId,
    /// Its tabs, in strip order.
    panels: Vec<PanelId>,
    active_ix: usize,
}

impl Pane {
    /// The tab the pane is showing.
    fn displayed(&self) -> Option<PanelId> {
        self.panels.get(self.active_ix).copied()
    }
}

/// A harmless empty folder for a workspace with no project to show, so the
/// tree, watcher and repo stores still have a root to sit on.
pub(super) fn placeholder_root() -> PathBuf {
    let dir = std::env::temp_dir().join("openae-empty-project");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// What a workspace leaves to the one that takes its window.
#[derive(Default)]
struct Handed {
    /// What was read of the folder shown next.
    ahead: Ahead,
    /// The chats and their list, when the project stays the same.
    chats: Option<(Entity<ChatStore>, Entity<SessionList>)>,
    /// The unfinished tabs of the folders that aren't on show.
    kept: kept::Kept,
}

pub struct Workspace {
    /// The folder being shown: the project's own or that of a worktree; the
    /// placeholder while there is no project or its folder is missing.
    root: PathBuf,
    /// Which of the project's folders that is.
    checkout: Option<Checkout>,
    /// The project on show, if any.
    project_id: Option<ProjectId>,
    /// The project's own registered folder, even when it is missing.
    project_path: Option<PathBuf>,
    /// The project's folder, if it wasn't found or doesn't answer.
    missing: Option<PathBuf>,
    /// The checkout this window shows next, once its chats are read.
    switching_to: Option<i64>,
    /// What was read of it meanwhile.
    ahead: Option<Ahead>,
    /// App-wide settings, observed for live changes.
    settings: Entity<SettingsStore>,
    /// App-wide projects and their saved layouts.
    projects: Entity<ProjectStore>,
    panel: Panel,
    sidebar_open: bool,
    /// A sidebar resize drag in progress.
    sidebar_drag: Option<sidebar::SidebarDrag>,
    /// How wide the sidebar was dragged in this project.
    sidebar_width: Option<u16>,
    /// Bumped on every open/close so the width animation restarts.
    sidebar_toggles: usize,
    tree: Entity<FileTree>,
    /// Changes on disk, for the tree and open documents.
    watcher: Entity<Watcher>,
    /// The opened folder's own git state (`repos[0]`): whatever no repo
    /// inside it holds.
    repo: Entity<RepoStore>,
    /// The Source Control panel on show: `repos[selected_repo]`'s.
    source_control: Entity<SourceControl>,
    /// The chat store: the OpenCode harness and every session's state.
    chats: Entity<ChatStore>,
    /// The sidebar's chat list.
    chats_list: Entity<SessionList>,
    /// How many conversations wait for the user's answer.
    chats_waiting: usize,
    /// What the agents of every project do, for the rail's tiles.
    agents_at_work: Entity<AgentsAtWork>,
    /// The projects with a message typed and not sent, likewise.
    unsent_projects: Entity<UnsentProjects>,
    /// Newer versions of the agents, for the rail.
    updates: Entity<ProviderUpdates>,
    /// Every repo of the workspace, the opened folder's first.
    repos: Vec<repos::RepoSlot>,
    selected_repo: usize,
    /// A running search for repos inside the folder.
    repo_search: Option<Task<()>>,
    documents: Entity<Documents>,
    /// The panes and their tabs.
    dock: Entity<DockArea>,
    /// The view toggles a diff tab last switched to; new diff tabs start
    /// with them.
    diff_prefs: DiffPrefs,
    /// File tabs show the caret line's blame.
    inline_blame: bool,
    /// The tab the user last turned to. Its pane is the active pane, where
    /// files open and tab commands act.
    active_panel: Option<PanelId>,
    /// The chat tab the user last turned to, which other tabs are added to.
    last_chat: Option<PanelId>,
    /// The chat to open once the project it is in is on show.
    chat_to_open: Option<(ProjectId, String)>,
    /// The chat whose tab goes along to this checkout, once that is shown.
    chat_along: Option<(i64, String)>,
    /// The unfinished tabs of folders that aren't on show.
    kept: kept::Kept,
    /// Those of this folder, until they are back in their panes.
    returning: kept::Returning,
    /// The open menu of a tab.
    tab_menu: Option<tab_menu::TabMenu>,
    /// Recently closed tabs, newest last, for reopening.
    closed_tabs: Vec<ClosedTab>,
    /// What agents call the tabs, and which they opened.
    agent_tabs: agent_tabs::AgentTabs,
    /// Held by the workspace root, so commands reach it even when nothing
    /// inside has focus.
    focus: FocusHandle,
    /// The open command palette, and what had focus before it opened.
    palette: Option<(Entity<CommandState>, Option<FocusHandle>)>,
    /// The open quick-open file picker, and what had focus before it opened.
    quick_open: Option<(Entity<quick_open::QuickOpen>, Option<FocusHandle>)>,
    /// The open settings overlay, and what had focus before it opened.
    settings_panel: Option<(
        Entity<crate::settings_window::SettingsWindow>,
        Option<FocusHandle>,
    )>,
    /// The open usage overlay, and what had focus before it opened.
    usage_panel: Option<(Entity<crate::usage::UsageView>, Option<FocusHandle>)>,
    /// Bounds and the debounced save that writes them back out.
    persist: persist::Persistence,
    /// The user agreed to close the window and lose what is unsaved.
    closing: bool,
    /// Bumped when a rail button opens a window over the pointer, to drop
    /// its tooltip (see [`ui::rail_button`]).
    rail_tooltip_key: usize,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    /// Opens the project `project_id` (or the empty prompt when `None`),
    /// putting back `saved` if given and settings allow it.
    pub fn new(
        settings: Entity<SettingsStore>,
        projects: Entity<ProjectStore>,
        project_id: Option<ProjectId>,
        saved: Option<WorkspaceState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let handed = Handed::default();
        Self::build(settings, projects, project_id, saved, handed, window, cx)
    }

    fn build(
        settings: Entity<SettingsStore>,
        projects: Entity<ProjectStore>,
        project_id: Option<ProjectId>,
        saved: Option<WorkspaceState>,
        handed: Handed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Handed {
            ahead,
            chats: same_chats,
            mut kept,
        } = handed;
        let project = project_id
            .as_ref()
            .and_then(|id| projects.read(cx).project(id));
        let project_id = project.as_ref().map(|project| project.id.clone());
        let project_path = project.as_ref().map(|project| project.path.clone());
        // A folder that doesn't answer in time counts as missing until it does.
        let there = project_id.as_ref().is_none_or(|id| {
            projects.update(cx, |store, cx| store.look_before_opening(id, cx)) == Folder::There
        });
        let missing = project_path.clone().filter(|_| !there);
        let checkout = project_id
            .as_ref()
            .filter(|_| missing.is_none())
            .and_then(|id| {
                let store = projects.read(cx);
                saved
                    .as_ref()
                    .and_then(|saved| store.checkout(saved.view.checkout?))
                    .filter(|checkout| &checkout.project == id && !checkout.removed)
                    .or_else(|| store.main_checkout(id))
            });
        let here = window.window_handle().window_id();
        // Another window may show the one that was on show last.
        let (checkout, saved) = match checkout {
            Some(taken) if crate::windows::window_on(taken.id, Some(here), cx).is_some() => {
                let store = projects.read(cx);
                let free = store
                    .checkouts(&taken.project)
                    .into_iter()
                    .find(|other| crate::windows::window_on(other.id, Some(here), cx).is_none())
                    .unwrap_or(taken);
                let saved = store.load_checkout(&free);
                (Some(free), saved)
            }
            checkout => (checkout, saved),
        };
        let root = checkout
            .as_ref()
            .map_or_else(placeholder_root, |checkout| checkout.path.clone());

        let settings_snapshot = settings.read(cx).settings().clone();
        // A window that only turns to another project looks as it should
        // already. Setting its glass again makes all of it flicker.
        if !crate::windows::is_known(here, cx) {
            crate::ui::theme::apply_live(&settings_snapshot, window, cx);
        }
        window.set_window_title(&window_title(project.as_ref(), checkout.as_ref()));

        let restore = project_id.is_some() && missing.is_none() && settings_snapshot.restore_tabs;
        // How the sidebar and the diffs look comes back either way.
        let saved = saved.map(|saved| WorkspaceState {
            layout: if restore {
                saved.layout
            } else {
                CheckoutLayout::default()
            },
            ..saved
        });

        crate::worktrees::set_home(settings_snapshot.chosen_worktree_folder(), cx);

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let expanded = saved
            .iter()
            .flat_map(|saved| &saved.layout.expanded)
            .filter_map(|dir| projects::state::resolve_relative(&root, dir))
            .collect();
        let tree = cx.new(|cx| {
            FileTree::new(
                root.clone(),
                expanded,
                crate::files::file_tree::list_options(&settings_snapshot),
                settings_snapshot.open_click,
                ahead.listing,
                cx,
            )
        });
        let documents = cx.new(|_| Documents::new());
        let weak = cx.weak_entity();
        let dock = cx.new(|cx| {
            let (menu_weak, new_weak) = (weak.clone(), weak.clone());
            let mut dock =
                DockArea::new("panes", Some(1), window, cx).with_renderer(OpenAeDockSkin::new(
                    tab::face,
                    move |panel, window, cx| {
                        weak.update(cx, |this, cx| this.close_panel(panel, window, cx))
                            .ok();
                    },
                    move |panel, at, window, cx| {
                        menu_weak
                            .update(cx, |this, cx| this.open_tab_menu(panel, at, window, cx))
                            .ok();
                    },
                    std::rc::Rc::new(move |shown| new_tab::icons(&new_weak, shown)),
                ));
            dock.set_center_emptiable(true, window, cx);
            dock
        });
        // The empty state replaces the dock once its last tab closes.
        let dock_events = cx.subscribe(&dock, |this, _, event, cx| {
            if let DockEvent::LayoutChanged = event {
                this.schedule_save(cx);
                cx.notify();
            }
        });
        // Focus whose element went away (a closed tab, a hidden list) comes
        // back to the root, so commands keep arriving.
        let focus_lost = cx.on_focus_lost(window, |this, window, cx| {
            if window.focused(cx).is_none() {
                window.focus(&this.focus, cx);
                window.defer(cx, |window, _| window.refresh());
            }
        });
        let tree_events =
            cx.subscribe_in(&tree, window, |this, _, event, window, cx| match event {
                FileTreeEvent::OpenFile(path) => this.open_file(path, window, cx),
                FileTreeEvent::OpenBeside(path) => {
                    this.open_file_split(&path, None, window, cx);
                }
                FileTreeEvent::OpenDiff(path) => {
                    this.open_diff(DiffTarget::new(path, DiffSource::Head), window, cx);
                }
                FileTreeEvent::FileHistory(path) => this.open_file_history(path, window, cx),
                FileTreeEvent::OpenWithSystem(path) => cx.open_with_system(&path),
                FileTreeEvent::RevealInFileManager(path) => {
                    project_switching::reveal_in_file_manager(&path);
                }
                FileTreeEvent::ExpandedChanged => this.schedule_save(cx),
            });
        let watcher = cx.new(|cx| Watcher::new(root.clone(), cx));
        let kept::KeptFolder {
            repos: kept_repos,
            tabs: returning,
        } = kept.remove(&root).unwrap_or_else(|| kept::KeptFolder {
            repos: Vec::new(),
            tabs: Vec::new(),
        });
        let repos = repos::discover(&root, saved.as_ref(), kept_repos, window, cx);
        let selected_repo = repos::first_selected(&root, &repos);
        let repo = repos[0].store.clone();
        let source_control = repos[selected_repo].panel.clone();
        for slot in &repos {
            slot.panel.update(cx, |panel, _| {
                panel.set_confirm_discard(settings_snapshot.confirm_discard)
            });
        }
        // The chats are the whole project's, whichever folder is on show.
        let main_root = match &project_path {
            Some(path) if missing.is_none() => path.clone(),
            _ => root.clone(),
        };
        let (same_chats, same_list) = same_chats.unzip();
        // Another window on the project has its chats.
        let shared = project_id
            .as_ref()
            .filter(|_| same_chats.is_none() && missing.is_none())
            .and_then(|id| crate::windows::window_showing(id, Some(here), cx))
            .and_then(|_| at_work::store_of(&main_root, cx));
        let same_chats = same_chats.or(shared);
        let chats_stay = same_chats.is_some();
        // A store whose agents kept working while this project was away.
        let chats = same_chats
            .or_else(|| pool::take(&main_root, cx))
            .unwrap_or_else(|| {
                let db = projects.read(cx).database();
                cx.new(|_| match project_id.clone().filter(|_| missing.is_none()) {
                    Some(project) => ChatStore::with_store(project, main_root.clone(), db),
                    // No chats can be made without a project.
                    None => ChatStore::new(main_root.clone()),
                })
            });
        let folders = Folders::new(projects.clone(), settings.clone());
        let updates = ProviderUpdates::shared(&settings, cx);
        updates.update(cx, |updates, cx| updates.track(&chats, cx));
        let agents_at_work = AgentsAtWork::shared(cx);
        agents_at_work.update(cx, |agents, cx| agents.track(&chats, cx));
        let agents_changed = cx.observe(&agents_at_work, |_, _, cx| cx.notify());
        let unsent_projects = UnsentProjects::shared(cx);
        let unsent_changed = cx.observe(&unsent_projects, |_, _, cx| cx.notify());
        let all_chats = projects.read(cx).database();
        crate::chat::unsent_projects::refresh(&all_chats, cx);
        let updates_changed = cx.observe(&updates, |_, _, cx| cx.notify());
        let updates_done = cx.subscribe_in(&updates, window, |_, _, event, window, cx| {
            crate::provider_updates::notice::outcome(event, window, cx);
        });
        let provider_prefs = settings_snapshot.providers.clone();
        let default_chat = settings_snapshot.default_chat.clone();
        let steering = settings_snapshot.steer_agents;
        let summaries = settings_snapshot.summarize_switches;
        let marking = settings_snapshot.mark_chats;
        let unfold_steps = settings_snapshot.unfold_steps;
        let warn_limits = settings_snapshot.warn_limits;
        let hidden_limits = settings_snapshot.hidden_limits.clone();
        let filter = settings_snapshot.session_filter;
        chats.update(cx, |store, cx| {
            store.set_provider_prefs(provider_prefs, cx);
            store.set_default_chat(default_chat);
            store.refresh_provider_accounts(cx);
            store.set_steering(steering);
            store.set_summaries(summaries);
            store.set_marking(marking);
            store.set_unfold_steps(unfold_steps, cx);
            store.set_limit_warnings(warn_limits, hidden_limits, cx);
            store.set_session_filter(filter, cx);
            store.set_folders(folders, cx);
            store.show_checkout(checkout.as_ref());
            if !chats_stay {
                store.load_drafts(cx);
                store.start_ticker(cx);
            }
        });
        let chats_list =
            same_list.unwrap_or_else(|| cx.new(|cx| SessionList::new(chats.clone(), window, cx)));
        // Chats open their tabs when the store says a conversation exists.
        let chats_events = cx.subscribe_in(
            &chats,
            window,
            |this, _, event: &ChatEvent, window, cx| match event {
                // Every window on the project hears of it, and one acts.
                ChatEvent::Opened {
                    conversation_id: chat,
                    ..
                }
                | ChatEvent::OpenFile {
                    conversation_id: chat,
                    ..
                }
                | ChatEvent::OpenWeb {
                    conversation_id: chat,
                    ..
                }
                | ChatEvent::OpenLinked { from: chat, .. }
                    if !this.acts_for(chat, window, cx) => {}
                ChatEvent::OpenElsewhere { .. } if !this.turned_to_last(window, cx) => {}
                ChatEvent::Opened {
                    conversation_id,
                    title,
                } => {
                    this.chat_opened(conversation_id, title, window, cx);
                }
                ChatEvent::Moved { conversation_id } => {
                    this.chat_moved(conversation_id, window, cx);
                }
                ChatEvent::OpenFile {
                    conversation_id,
                    path,
                    line,
                    edited,
                } => {
                    this.open_listed_file(
                        conversation_id.clone(),
                        path.as_path(),
                        *line,
                        *edited,
                        window,
                        cx,
                    );
                }
                ChatEvent::PutAway {
                    conversation_id,
                    how,
                } => this.chat_put_away(conversation_id, how, window, cx),
                ChatEvent::FilterPicked(filter) => this.settings.update(cx, |settings, cx| {
                    settings.update_settings(cx, |settings| settings.session_filter = *filter);
                }),
                ChatEvent::LimitHidden(hidden) => this.settings.update(cx, |settings, cx| {
                    settings.update_settings(cx, |settings| {
                        settings.hide_limit(hidden.clone(), crate::when::unix_now());
                    });
                }),
                ChatEvent::TerminalOpened => this.adopt_terminals(window, cx),
                ChatEvent::PageOpened => this.adopt_pages(window, cx),
                ChatEvent::FolderGone { checkout } => {
                    this.projects
                        .update(cx, |store, cx| store.look_at_folders(cx));
                    if this.checkout.as_ref().map(|shown| shown.id) == Some(*checkout) {
                        this.look_at_worktree(window, cx);
                    }
                }
                ChatEvent::TabMoved {
                    conversation_id,
                    tab,
                    place,
                } => this.move_agents_tab(tab, conversation_id, *place, window, cx),
                ChatEvent::TabAsked(ask) => this.tabs_asked(ask, window, cx),
                ChatEvent::RepoAsked(ask) => this.repo_asked(ask, cx),
                ChatEvent::OpenWeb {
                    conversation_id,
                    link,
                } => this.open_web_link(conversation_id, link, window, cx),
                ChatEvent::OpenLinked {
                    from,
                    conversation_id,
                    title,
                } => this.open_linked_chat(from, conversation_id, title, window, cx),
                ChatEvent::OpenElsewhere {
                    root,
                    conversation_id,
                } => this.open_chat_elsewhere(root, conversation_id, window, cx),
                ChatEvent::Changed
                | ChatEvent::TranscriptUpdated { .. }
                | ChatEvent::ShowActivity { .. }
                | ChatEvent::SendFailed { .. } => {}
            },
        );
        // The number on the rail's Chats button. The store changes with every
        // word of a reply, so only a new count draws the window again.
        let chats_asking = cx.observe(&chats, |this, chats, cx| {
            let waiting = chats.read(cx).waiting_on_user();
            if this.chats_waiting != waiting {
                this.chats_waiting = waiting;
                cx.notify();
            }
        });
        let watcher_events =
            cx.subscribe_in(&watcher, window, |this, _, event, window, cx| match event {
                WatcherEvent::Files(paths) => this.files_changed(paths.clone(), cx),
                // The index, `HEAD` and refs live here: a stage, commit or
                // checkout changes the status without touching the work tree.
                WatcherEvent::Git(changes) => this.route_git_changed(changes, window, cx),
                WatcherEvent::Rescan => this.rescan(cx),
            });

        let bounds_changed = cx.observe_window_bounds(window, |this, window, cx| {
            this.note_bounds(window, cx);
            // As a window opens maximized, the bounds it goes back to are only
            // set after its size.
            cx.on_next_frame(window, |this, window, cx| this.note_bounds(window, cx));
        });
        // The last save, as the window closes.
        let closing = cx.on_release(|this, cx| this.save_now(cx));
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.may_close(window, cx))
                .unwrap_or(true)
        });

        // Settings changed in the settings window show at once.
        let settings_changed = cx.observe_in(&settings, window, |this, _, window, cx| {
            let settings = this.settings.read(cx).settings().clone();
            crate::ui::theme::apply_live(&settings, window, cx);
            crate::terminals::list::apply(&settings, cx);
            crate::browser::list::apply(&settings, cx);
            crate::worktrees::set_home(settings.chosen_worktree_folder(), cx);
            this.chats.update(cx, |store, cx| {
                store.set_provider_prefs(settings.providers.clone(), cx);
                store.set_default_chat(settings.default_chat.clone());
                store.refresh_provider_accounts(cx);
                store.set_steering(settings.steer_agents);
                store.set_summaries(settings.summarize_switches);
                store.set_marking(settings.mark_chats);
                store.set_unfold_steps(settings.unfold_steps, cx);
                store.set_limit_warnings(settings.warn_limits, settings.hidden_limits.clone(), cx);
                store.set_session_filter(settings.session_filter, cx);
            });
            let options = crate::files::file_tree::list_options(&settings);
            this.tree.update(cx, |tree, cx| {
                tree.set_listing_options(options, settings.open_click, cx);
            });
            this.apply_confirm_discard(settings.confirm_discard, cx);
            // Panels that are reused as they were drawn read settings too.
            window.refresh();
        });
        // Projects changing (a relink, rename, removal) update this window.
        let projects_changed = cx.observe_in(&projects, window, |this, _, window, cx| {
            this.sync_project(window, cx);
        });
        // Coming back to openAE is when a folder may have come or gone.
        let activated = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                crate::windows::turned_to(window.window_handle().window_id(), cx);
                // New chats work in the folder the user looks at.
                let shown = this.checkout.clone();
                this.chats.update(cx, |store, cx| {
                    store.show_checkout(shown.as_ref());
                    store.refresh_provider_accounts(cx);
                });
                this.projects
                    .update(cx, |store, cx| store.look_at_folders(cx));
                this.look_at_worktree(window, cx);
            }
        });
        // Following the system appearance flips the palette with the OS.
        let appearance_changed = {
            let weak = cx.entity().downgrade();
            let settings = settings.clone();
            window.observe_window_appearance(move |window, cx| {
                let snapshot = settings.read(cx).settings().clone();
                crate::ui::theme::apply_live(&snapshot, window, cx);
                weak.update(cx, |_, cx| cx.notify()).ok();
            })
        };

        let chats_waiting = chats.read(cx).waiting_on_user();
        let mut this = Self {
            root,
            checkout,
            project_id,
            project_path,
            missing,
            switching_to: None,
            ahead: None,
            settings,
            projects,
            panel: Panel::Files,
            sidebar_open: true,
            sidebar_drag: None,
            sidebar_width: None,
            sidebar_toggles: 0,
            tree,
            watcher,
            repo,
            source_control,
            chats,
            chats_list,
            chats_waiting,
            agents_at_work,
            unsent_projects,
            updates,
            repos,
            selected_repo,
            repo_search: None,
            documents,
            dock,
            // New-workspace defaults from settings; a saved layout's own
            // toggles override these in `restore`.
            diff_prefs: DiffPrefs {
                side_by_side: settings_snapshot.diff_side_by_side,
                wrap: settings_snapshot.diff_wrap,
            },
            inline_blame: settings_snapshot.inline_blame_default,
            active_panel: None,
            last_chat: None,
            chat_to_open: None,
            chat_along: None,
            kept,
            returning: kept::Returning::new(returning.into()),
            tab_menu: None,
            closed_tabs: Vec::new(),
            agent_tabs: agent_tabs::AgentTabs::default(),
            focus,
            palette: None,
            quick_open: None,
            settings_panel: None,
            usage_panel: None,
            persist: persist::Persistence {
                bounds: Some(persist::bounds_state(window)),
                moved: false,
                save_task: None,
            },
            closing: false,
            rail_tooltip_key: 0,
            _subscriptions: vec![
                tree_events,
                watcher_events,
                dock_events,
                focus_lost,
                bounds_changed,
                closing,
                settings_changed,
                projects_changed,
                activated,
                appearance_changed,
                chats_events,
                chats_asking,
                agents_changed,
                unsent_changed,
                updates_changed,
                updates_done,
            ],
        };
        match saved {
            Some(saved) => this.restore(saved, window, cx),
            None => this.register_panel_builders(cx),
        }
        this.bring_back_kept(window, cx);
        // What a repo was last known to hold shows in the tree at once.
        this.update_marks(cx);
        // Nothing reads for a GitHub panel that doesn't know it shows.
        this.update_github_visibility(cx);
        this.clear_empty_chats(window, cx);
        this.sync_repos(window, cx);
        this.adopt_terminals(window, cx);
        this.adopt_pages(window, cx);
        this.open_kept_tabs(window, cx);
        crate::windows::register(
            window.window_handle().window_id(),
            crate::windows::Shown {
                project: this.project_id.clone(),
                checkout: this.checkout.as_ref().map(|checkout| checkout.id),
                root: main_root,
                workspace: cx.weak_entity(),
            },
            cx,
        );
        perf::watch_frames(window, cx);
        this
    }

    /// The project on show, if any.
    pub(super) fn project(&self, cx: &App) -> Option<Project> {
        let id = self.project_id.as_ref()?;
        self.projects.read(cx).project(id)
    }

    /// Updates the window's title to the project on show.
    pub(super) fn update_window_title(&self, window: &mut Window, cx: &App) {
        window.set_window_title(&window_title(
            self.project(cx).as_ref(),
            self.checkout.as_ref(),
        ));
    }

    /// Reacts to a change in the project registry: a removed current project
    /// moves to the last remaining one (or the empty prompt), and a relinked
    /// or newly missing folder rebuilds the workspace around its new path.
    fn sync_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.kept
            .retain(|root, _| self.projects.read(cx).works_in(root));
        let Some(id) = self.project_id.clone() else {
            self.update_window_title(window, cx);
            cx.notify();
            return;
        };
        let project = self.projects.read(cx).project(&id);
        let Some(project) = project else {
            let mut folders = self.projects.read(cx).folders_of(&id);
            folders.push(self.root.clone());
            crate::terminals::list::close_of(&folders, cx);
            crate::browser::list::close_of(&folders, cx);
            // The current project was removed from the list: move to the
            // most recent one no other window shows, or the project prompt.
            let here = window.window_handle().window_id();
            let next = self
                .projects
                .read(cx)
                .recent_first()
                .into_iter()
                .map(|project| project.id)
                .find(|id| crate::windows::window_showing(id, Some(here), cx).is_none());
            self.rebuild_project(next, window, cx);
            return;
        };
        let there = self.projects.read(cx).folder(&id) == Folder::There;
        let now_missing = (!there).then(|| project.path.clone());
        let path_changed = self.project_path.as_deref() != Some(project.path.as_path());
        if path_changed || now_missing != self.missing {
            if self.missing.is_none() && !(path_changed && now_missing.is_some()) {
                self.save(cx);
            }
            let store = self.projects.read(cx);
            // The folder this window shows, which needn't be the one the
            // project was last looked at in.
            let shown = self
                .checkout
                .as_ref()
                .and_then(|shown| store.checkout(shown.id))
                .filter(|shown| !shown.removed);
            let saved = match shown {
                Some(shown) => store.load_checkout(&shown),
                None => store.load_state(&id),
            };
            self.rebuild_with(Some(id), saved, window, cx);
        } else if self.worktree_is_gone(cx) {
            self.show_project_folder(window, cx);
        } else {
            self.update_window_title(window, cx);
            cx.notify();
        }
    }

    /// Replaces this workspace with a fresh one for `project_id`.
    pub(super) fn rebuild_project(
        &mut self,
        project_id: Option<ProjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = project_id
            .as_ref()
            .and_then(|id| self.projects.read(cx).load_state(id));
        self.rebuild_with(project_id, saved, window, cx);
    }

    /// Rebuilds this workspace in place for `project_id`, in this window.
    pub(super) fn rebuild_with(
        &mut self,
        project_id: Option<ProjectId>,
        saved: Option<WorkspaceState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.persist.save_task = None;
        // Another folder of the same project goes on with the same chats.
        let stays = project_id.is_some()
            && project_id == self.project_id
            && self.missing.is_none()
            && project_id.as_ref().is_some_and(|id| {
                let project = self.projects.read(cx).project(id);
                project.map(|project| project.path) == self.project_path
            });
        let chats = stays.then(|| (self.chats.clone(), self.chats_list.clone()));
        let here = window.window_handle().window_id();
        let shown_elsewhere = self
            .project_id
            .as_ref()
            .is_some_and(|id| crate::windows::window_showing(id, Some(here), cx).is_some());
        if !stays && !shown_elsewhere {
            pool::park(self.chats.clone(), cx);
        }
        let settings = self.settings.clone();
        let projects = self.projects.clone();
        let label = match &project_id {
            Some(id) => format!("switch to project {id}"),
            None => "show project list".to_owned(),
        };
        // The sidebar's open/close animation is keyed by this count. Carried
        // over, a switch is not taken for a toggle and nothing replays.
        let sidebar_toggles = self.sidebar_toggles;
        let chat_to_open = self.chat_to_open.take();
        let chat_sections = self.chats_list.read(cx).sections();
        self.keep_unfinished(cx);
        let handed = Handed {
            ahead: self.ahead.take().unwrap_or_default(),
            chats,
            kept: std::mem::take(&mut self.kept),
        };
        *self = perf::span(
            || label,
            || Workspace::build(settings, projects, project_id, saved, handed, window, cx),
        );
        ui::glyph::arrive();
        self.sidebar_toggles = sidebar_toggles;
        if !stays {
            self.chats_list
                .update(cx, |list, _| list.stand_like(chat_sections));
        }
        if let Some((project, chat)) = chat_to_open
            && self.project_id.as_ref() == Some(&project)
        {
            self.chats
                .update(cx, |store, cx| store.open_conversation(&chat, cx));
        }
        cx.notify();
    }
}

/// The OS window title: the project's name, the worktree on show and openAE,
/// or just openAE.
pub(super) fn window_title(project: Option<&Project>, checkout: Option<&Checkout>) -> String {
    let worktree = checkout.filter(|checkout| !checkout.is_main);
    match project {
        Some(project) if worktree.is_some() => {
            let worktree = worktree.map(Checkout::name).unwrap_or_default();
            format!("{} · {worktree} — openAE", project.name)
        }
        Some(project) => format!("{} — openAE", project.name),
        None => "openAE".to_owned(),
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette(cx);
        let settings = self.settings_overlay();
        let usage = self.usage_overlay();
        let scroll_anchor = ui::scroll_pan::anchor(window);
        let (sidebar_on_right, rail_on_right, status_bar) = ui::runtime::with(|runtime| {
            (
                runtime.sidebar_side == SidebarSide::Right,
                runtime.rail_side == SidebarSide::Right,
                runtime.status_bar,
            )
        });
        let has_project = self.project_id.is_some() && self.missing.is_none();
        // The window root already paints the glass tint behind this. While
        // the settings overlay is open it owns the keyboard, so the workspace's
        // shortcuts stay behind it.
        let root = v_flex()
            .size_full()
            .relative()
            .children(ui::wallpaper::layer())
            .track_focus(&self.focus);
        let root = if self.settings_panel.is_some()
            || self.usage_panel.is_some()
            || self.quick_open.is_some()
        {
            root
        } else {
            root.key_context(crate::commands::CONTEXT)
        };
        let main = ui::main_card()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(self.content(cx)))
            .children(self.state_problems(cx))
            .when(status_bar, |card| {
                card.children(
                    self.active_status(cx)
                        .map(|status| status_bar::status_bar(window, cx, status)),
                )
            })
            .children(palette);
        let body_cards = if has_project {
            let sidebar = self.sidebar(window, cx).into_any_element();
            let (left, right) = if sidebar_on_right {
                (None, Some(sidebar))
            } else {
                (Some(sidebar), None)
            };
            // The sidebar carries its own gap to the content, scaled with its
            // open width, so a collapsed sidebar leaves the rail's distance to
            // the content unchanged instead of adding an empty gap. `h_full`:
            // `h_flex` centers its children on the cross axis, so without it
            // the wrapper would hug its content and the cards would collapse.
            let panels = h_flex()
                .h_full()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .children(left)
                .child(main)
                .children(right);
            panels.into_any_element()
        } else {
            main.into_any_element()
        };
        // The rail sits on its own edge, and holds the gap to the cards
        // itself. The sidebar can be on either side independently.
        let rail = self.rail(cx).into_any_element();
        let body = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .pb(size::gutter())
            .map(|body| {
                if rail_on_right {
                    body.pl(size::gutter()).child(body_cards).child(rail)
                } else {
                    body.pr(size::gutter()).child(rail).child(body_cards)
                }
            });
        // Sidebar resize drag: moves and releases land here, on the root,
        // so the drag keeps tracking outside the thin handle itself.
        let root = root
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.sidebar_drag.is_some() {
                    // The button came up outside the window.
                    if event.pressed_button != Some(MouseButton::Left) {
                        this.end_sidebar_drag(cx);
                    } else {
                        this.drag_sidebar(event.position.x, cx);
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_sidebar_drag(cx)),
            )
            .on_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" && this.quick_open.is_some() {
                        cx.stop_propagation();
                        this.close_quick_open(window, cx);
                    }
                }),
            );
        self.command_handlers(root, cx)
            .text_color(color::text())
            .text_size(text::base())
            .child(ui::scroll_pan::listener())
            .child(self.title_bar(cx))
            .child(body)
            .children(usage)
            .children(settings)
            .children(self.quick_open.as_ref().map(|(view, _)| view.clone()))
            .children(scroll_anchor.map(|at| {
                let extent = size::icon_button();
                div()
                    .absolute()
                    .left(at.x)
                    .top(at.y)
                    .ml(px(-f32::from(extent) / 2.))
                    .mt(px(-f32::from(extent) / 2.))
                    .size(extent)
                    .rounded_full()
                    .border_1()
                    .border_color(color::border())
                    .bg(color::overlay())
                    .shadow_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        v_flex()
                            .items_center()
                            .gap_0()
                            .child(
                                gpui_kit::component::Icon::new(
                                    gpui_kit::component::IconName::ChevronUp,
                                )
                                .size(size::icon_xs())
                                .text_color(color::text_secondary()),
                            )
                            .child(
                                gpui_kit::component::Icon::new(
                                    gpui_kit::component::IconName::ChevronDown,
                                )
                                .size(size::icon_xs())
                                .text_color(color::text_secondary()),
                            ),
                    )
                    .into_any_element()
            }))
            .children(
                self.tab_menu
                    .as_ref()
                    .map(|open| ui::menu_at(&open.menu, open.at, window)),
            )
    }
}
