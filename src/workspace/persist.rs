//! Saving the workspace between runs, and putting it back (the `projects::state` model).
//!
//! The dock dumps its own layout, each tab saves what it shows (a path in its
//! repo, a conversation, a pull request's number), and builders registered
//! with the dock reopen them. A save
//! goes to the in-memory [`ProjectStore`](crate::project_store::ProjectStore)
//! about a second after the last change, which stores what changed of it: the
//! tabs with the checkout, the rest with the project. A workspace with no
//! project (or a missing project folder) saves nothing, so a project keeps its
//! layout while it can't be shown.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::dock::{BasePanelView, DockAreaState, PanelId, register_panel};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Task, Window, WindowBounds};
use projects::state::{
    self, CheckoutLayout, ProjectView, SidebarPanel, WindowBoundsState, WorkspaceState, prune_dock,
    relative_path, resolve_relative,
};
use serde_json::Value;

use super::{Panel, Workspace, kept};
use crate::agent_tools::Owner;
use crate::browser::{self, BrowserPanel};
use crate::chat::ChatPanel;
use crate::editor::file_panel::FilePanel;
use crate::gallery::Gallery;
use crate::git::diff_panel::{DiffPanel, DiffPrefs, DiffPrefsChanged, DiffSource};
use crate::git::history_panel::{HistoryPanel, HistoryScope};
use crate::github::forge_store::ForgeStore;
use crate::github::issue_panel::IssuePanel;
use crate::github::pr_panel::PullRequestPanel;
use crate::github::repo_panel::RepoPanel;
use crate::github::run_panel::RunPanel;
use crate::terminals::{TerminalPanel, list};
use crate::worktrees::WorktreesPanel;

/// How long after the last change a save waits.
const SAVE_DELAY: Duration = Duration::from_secs(1);

/// Saving the workspace back out: the window's bounds, kept current, and
/// the pending debounced save.
pub(super) struct Persistence {
    /// The window's place on screen, kept current for saving.
    pub(super) bounds: Option<WindowBoundsState>,
    /// The window moved or changed size since the last save.
    pub(super) moved: bool,
    /// The pending debounced save.
    pub(super) save_task: Option<Task<()>>,
}

/// The tabs a saved layout can hold: those that can be opened again from
/// what they save. Forms and one-off diffs are left out.
fn restorable(panel_name: &str) -> bool {
    matches!(
        panel_name,
        "file"
            | "diff"
            | "history"
            | "design-system"
            | "chat"
            | "github-pull-request"
            | "github-issue"
            | "github-run"
            | "github-repo"
            | "terminal"
            | "browser"
            | "worktrees"
    )
}

/// The file a saved tab names, if it is inside `root`. It is saved relative
/// to its repo, which may be one inside the opened folder.
fn saved_path(root: &Path, info: &Value) -> Option<PathBuf> {
    let base = saved_repo(info)
        .filter(|repo| repo.starts_with(root))
        .unwrap_or_else(|| root.to_path_buf());
    resolve_relative(&base, info.get("path")?.as_str()?)
}

/// The repo folder a saved tab belongs to.
fn saved_repo(info: &Value) -> Option<PathBuf> {
    info.get("repo")?.as_str().map(PathBuf::from)
}

/// The folder a saved terminal was opened in.
fn saved_folder(info: &Value) -> Option<PathBuf> {
    info.get("folder")?.as_str().map(PathBuf::from)
}

/// The conversation a saved chat tab shows.
fn saved_conversation(info: &Value) -> Option<&str> {
    info.get("conversation")?.as_str()
}

/// The pull request, issue or run a saved GitHub tab shows.
fn saved_number(info: &Value) -> Option<u64> {
    info.get("number")?.as_u64()
}

/// `window`'s bounds as they are saved. A minimized window counts
/// as what it goes back to.
pub(super) fn bounds_state(window: &Window) -> WindowBoundsState {
    let (rect, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(rect) => {
            (rect, crate::ui::window_effects::returns_maximized(window))
        }
        WindowBounds::Maximized(rect) | WindowBounds::Fullscreen(rect) => (rect, true),
    };
    WindowBoundsState {
        x: f32::from(rect.origin.x),
        y: f32::from(rect.origin.y),
        width: f32::from(rect.size.width),
        height: f32::from(rect.size.height),
        maximized,
    }
}

/// The GitHub side of each repo, by the repo's folder, for saved tabs.
#[derive(Clone)]
struct Forges(Arc<[(PathBuf, Entity<ForgeStore>)]>);

impl Forges {
    /// The store a saved GitHub tab reads. One saved before its project's
    /// folder moved names a folder that is gone.
    fn of(&self, info: &Value) -> Option<Entity<ForgeStore>> {
        let repo = saved_repo(info)?;
        self.0
            .iter()
            .find(|(root, _)| *root == repo)
            .map(|(_, store)| store.clone())
    }
}

impl Workspace {
    /// Tells the dock how to rebuild saved tabs.
    pub(super) fn register_panel_builders(&self, cx: &mut App) {
        // Each tab reads the repo holding its file; a repo log reads the
        // repo on show.
        let lookup = self.repo_lookup();
        let (documents, root) = (self.documents.clone(), self.root.clone());
        let blame = self.inline_blame;
        let files = lookup.clone();
        register_panel(cx, "file", move |context, window, cx| {
            let path = saved_path(&root, &panel_info(context.info())).unwrap_or_default();
            let id = documents.update(cx, |documents, cx| documents.open(&path, cx));
            let (repo, repo_root) = files.for_path(&path);
            let documents = documents.clone();
            let text = panel_info(context.info())["face"] == "text";
            let panel: Arc<dyn BasePanelView> = Arc::new(cx.new(|cx| {
                let mut file = FilePanel::new(id, documents, repo, repo_root, blame, window, cx);
                if text {
                    file.show_preview(false, cx);
                }
                file
            }));
            panel
        });
        let (documents, root) = (self.documents.clone(), self.root.clone());
        let prefs = self.diff_prefs;
        let diffs = lookup.clone();
        let settings = self.settings.clone();
        register_panel(cx, "diff", move |context, window, cx| {
            let info = panel_info(context.info());
            let path = saved_path(&root, &info).unwrap_or_default();
            let source = DiffSource::from_saved(&info);
            let old_path = info
                .get("old_path")
                .and_then(Value::as_str)
                .and_then(|old| resolve_relative(&root, old));
            let id = documents.update(cx, |documents, cx| documents.open(&path, cx));
            let documents = documents.clone();
            let (repo, repo_root) = diffs.for_path(&path);
            let entity = cx.new(|cx| {
                let old_path = old_path.clone();
                DiffPanel::new(
                    id, source, old_path, documents, &repo, &repo_root, prefs, window, cx,
                )
            });
            let confirm = settings.read(cx).settings().confirm_discard;
            entity.update(cx, |diff, cx| {
                diff.set_confirm_discard(confirm);
                if info["face"] == "picture" {
                    diff.show_pictures(true, cx);
                }
            });
            let panel: Arc<dyn BasePanelView> = Arc::new(entity);
            panel
        });
        let root = self.root.clone();
        let selected = (
            self.selected_repo().store.clone(),
            self.selected_repo().root.clone(),
        );
        register_panel(cx, "history", move |context, window, cx| {
            // A file history saved its file's path; the log saved nothing.
            let (scope, (repo, repo_root)) = match saved_path(&root, &panel_info(context.info())) {
                Some(path) => {
                    let found = lookup.for_path(&path);
                    (HistoryScope::File(path), found)
                }
                None => (HistoryScope::Repo, selected.clone()),
            };
            let panel: Arc<dyn BasePanelView> =
                Arc::new(cx.new(|cx| HistoryPanel::new(repo_root, repo, scope, window, cx)));
            panel
        });
        self.register_github_builders(cx);
        let chats = self.chats.clone();
        register_panel(cx, "chat", move |context, window, cx| {
            let info = panel_info(context.info());
            let id = saved_conversation(&info).unwrap_or_default().to_owned();
            let title = chats
                .update(cx, |store, cx| store.restore_conversation_tab(&id, cx))
                .unwrap_or_default();
            let panel: Arc<dyn BasePanelView> =
                Arc::new(cx.new(|cx| ChatPanel::new(chats.clone(), id, title.into(), window, cx)));
            panel
        });
        let root = self.root.clone();
        register_panel(cx, "terminal", move |context, window, cx| {
            // Still running when the window only went to another project;
            // after a restart, a new shell in the same folder.
            let info = panel_info(context.info());
            let running = info
                .get("terminal")
                .and_then(Value::as_str)
                .and_then(|id| list::find(id, cx));
            let terminal = running.unwrap_or_else(|| {
                // The project may have moved since.
                let folder = saved_folder(&info)
                    .filter(|folder| folder.is_dir())
                    .unwrap_or_else(|| root.clone());
                let launch = list::launch_in(folder, cx);
                list::open(root.clone(), launch, Owner::User, cx)
            });
            let panel: Arc<dyn BasePanelView> =
                Arc::new(cx.new(|cx| TerminalPanel::new(terminal, window, cx)));
            panel
        });
        let root = self.root.clone();
        register_panel(cx, "browser", move |context, window, cx| {
            // Still open when the window only went to another project; after
            // a restart, the address when it was on this computer.
            let info = panel_info(context.info());
            let said = |name: &str| info.get(name).and_then(Value::as_str);
            let page = said("page")
                .and_then(|id| browser::list::find(id, cx))
                .unwrap_or_else(|| {
                    let address = said("address")
                        .and_then(|address| ::browser::address::read(address, &root).ok());
                    browser::list::open(root.clone(), address, Owner::User, cx)
                });
            let panel: Arc<dyn BasePanelView> =
                Arc::new(cx.new(|cx| BrowserPanel::new(page, window, cx)));
            panel
        });
        let worktrees = self.worktrees_builder();
        register_panel(cx, "worktrees", move |_, window, cx| {
            let panel: Arc<dyn BasePanelView> = Arc::new(worktrees(window, cx));
            panel
        });
        let chats = self.chats.clone();
        register_panel(cx, "design-system", move |_, window, cx| {
            let panel: Arc<dyn BasePanelView> =
                Arc::new(cx.new(|cx| Gallery::new(chats.clone(), window, cx)));
            panel
        });
    }

    fn forges(&self) -> Forges {
        Forges(
            self.repos
                .iter()
                .map(|slot| (slot.root.clone(), slot.forge.clone()))
                .collect(),
        )
    }

    fn register_github_builders(&self, cx: &mut App) {
        type Build = fn(Entity<ForgeStore>, u64, &mut Window, &mut App) -> Arc<dyn BasePanelView>;
        type Same = fn(&Arc<dyn BasePanelView>, &Entity<ForgeStore>, u64, &App) -> bool;
        let kinds: [(&'static str, Build, Same); 4] = [
            (
                "github-pull-request",
                |store, number, window, cx| {
                    Arc::new(cx.new(|cx| PullRequestPanel::new(store, number, window, cx)))
                },
                |view, store, number, cx| {
                    view.as_any()
                        .downcast_ref::<Entity<PullRequestPanel>>()
                        .map(|pull| pull.read(cx))
                        .is_some_and(|pull| pull.number() == number && pull.store() == store)
                },
            ),
            (
                "github-issue",
                |store, number, window, cx| {
                    Arc::new(cx.new(|cx| IssuePanel::new(store, number, window, cx)))
                },
                |view, store, number, cx| {
                    view.as_any()
                        .downcast_ref::<Entity<IssuePanel>>()
                        .map(|issue| issue.read(cx))
                        .is_some_and(|issue| issue.number() == number && issue.store() == store)
                },
            ),
            (
                "github-run",
                |store, id, window, cx| Arc::new(cx.new(|cx| RunPanel::new(store, id, window, cx))),
                |_, _, _, _| false,
            ),
            (
                "github-repo",
                |store, _, window, cx| Arc::new(cx.new(|cx| RepoPanel::new(store, window, cx))),
                |_, _, _, _| false,
            ),
        ];
        for (name, build, same) in kinds {
            let forges = self.forges();
            let returning = self.returning.clone();
            register_panel(cx, name, move |context, window, cx| {
                let info = panel_info(context.info());
                // `can_restore` checked the repo is still here.
                let store = forges.of(&info).unwrap_or_else(|| forges.0[0].1.clone());
                let number = saved_number(&info).unwrap_or_default();
                // One with something typed in it waited as it was.
                kept::pick(&returning, |view| same(view, &store, number, cx))
                    .unwrap_or_else(|| build(store, number, window, cx))
            });
        }
    }

    /// Whether a saved tab can come back: what it shows is still there.
    fn can_restore(&self, panel_name: &str, info: &Value, cx: &App) -> bool {
        match panel_name {
            "history" | "design-system" | "terminal" | "worktrees" => true,
            // A page on this computer, or one that is still open. Other
            // sites, and what agents had open, are not brought back.
            "browser" => {
                let open = info.get("page").and_then(Value::as_str);
                info.get("address").is_some_and(Value::is_string)
                    || open.is_some_and(|id| browser::list::find(id, cx).is_some())
            }
            "file" | "diff" => saved_path(&self.root, info).is_some_and(|path| path.is_file()),
            "chat" => {
                saved_conversation(info).is_some_and(|id| self.chats.read(cx).has_conversation(id))
            }
            "github-repo" => self.forges().of(info).is_some(),
            name if restorable(name) => {
                saved_number(info).is_some() && self.forges().of(info).is_some()
            }
            _ => false,
        }
    }

    /// Puts back what `saved` describes. Tabs whose file is gone are left out.
    pub(super) fn restore(
        &mut self,
        saved: WorkspaceState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let WorkspaceState { view, layout } = saved;
        self.sidebar_open = view.sidebar_open;
        self.sidebar_width = view.sidebar_width;
        self.panel = match view.panel {
            SidebarPanel::Files => Panel::Files,
            SidebarPanel::Chats => Panel::Chats,
            SidebarPanel::SourceControl => Panel::SourceControl,
            SidebarPanel::GitHub => Panel::GitHub,
        };
        self.diff_prefs = DiffPrefs {
            side_by_side: view.diff.side_by_side,
            wrap: view.diff.wrap,
        };
        self.inline_blame = view.inline_blame;
        // Builders read the prefs, so register them now they are known.
        self.register_panel_builders(cx);
        let Some(mut dock) = layout.dock else {
            return;
        };
        let any_left = prune_dock(&mut dock, &|name, info| self.can_restore(name, info, cx));
        if !any_left {
            return;
        }
        let Ok(layout) = serde_json::from_value::<DockAreaState>(dock) else {
            return;
        };
        // These are followed already.
        let waited: Vec<PanelId> = self
            .returning
            .borrow()
            .iter()
            .map(|tab| tab.view.panel_id(cx))
            .collect();
        let loaded = crate::perf::span(
            || "restore layout".into(),
            || {
                self.dock
                    .update(cx, |dock, cx| dock.load(layout, window, cx))
            },
        );
        if loaded.is_err() {
            return;
        }
        let panels: Vec<PanelId> = self
            .panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .filter(|panel| !waited.contains(panel))
            .collect();
        for panel in panels {
            self.track_panel(panel, window, cx);
        }
        let shown: Vec<PanelId> = self
            .panes(cx)
            .iter()
            .filter_map(|pane| pane.displayed())
            .collect();
        self.active_panel = shown.first().copied();
        // The chat on show, though nobody clicked it yet.
        let chat = shown.into_iter().find(|tab| {
            self.panel(*tab, cx)
                .is_some_and(|view| view.as_any().is::<Entity<ChatPanel>>())
        });
        if let Some(chat) = chat {
            self.turned_to_chat(chat, cx);
        }
    }

    /// Follows a restored tab the way a newly opened one is followed.
    pub(super) fn track_panel(
        &mut self,
        panel: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.panel(panel, cx) else {
            return;
        };
        let any = view.as_any();
        if let Some(file) = any.downcast_ref::<Entity<FilePanel>>().cloned() {
            self.watch_file(&file, window, cx);
        } else if let Some(diff) = any.downcast_ref::<Entity<DiffPanel>>().cloned() {
            self.watch_diff(&diff, cx);
        } else if let Some(history) = any.downcast_ref::<Entity<HistoryPanel>>().cloned() {
            self.watch_history(&history, window, cx);
        } else if let Some(chat) = any.downcast_ref::<Entity<ChatPanel>>().cloned() {
            self.watch_panel(&chat, cx);
        } else if let Some(pull) = any.downcast_ref::<Entity<PullRequestPanel>>().cloned() {
            self.watch_pull_request(&pull, window, cx);
        } else if let Some(issue) = any.downcast_ref::<Entity<IssuePanel>>().cloned() {
            self.watch_panel(&issue, cx);
        } else if let Some(run) = any.downcast_ref::<Entity<RunPanel>>().cloned() {
            self.watch_run(&run, window, cx);
        } else if let Some(repo) = any.downcast_ref::<Entity<RepoPanel>>().cloned() {
            self.watch_panel(&repo, cx);
        } else if let Some(terminal) = any.downcast_ref::<Entity<TerminalPanel>>().cloned() {
            self.watch_terminal(&terminal, window, cx);
        } else if let Some(page) = any.downcast_ref::<Entity<BrowserPanel>>().cloned() {
            self.watch_page(&page, window, cx);
        } else if let Some(worktrees) = any.downcast_ref::<Entity<WorktreesPanel>>().cloned() {
            self.watch_worktrees(&worktrees, window, cx);
        } else if let Some(gallery) = any.downcast_ref::<Entity<Gallery>>().cloned() {
            self.watch_panel(&gallery, cx);
        }
    }

    /// Tracks a diff tab: which pane is active, and its view toggles.
    pub(super) fn watch_diff(&mut self, diff: &Entity<DiffPanel>, cx: &mut Context<Self>) {
        self.watch_panel(diff, cx);
        cx.subscribe(diff, |this, _, DiffPrefsChanged(prefs), cx| {
            this.diff_prefs = *prefs;
            this.schedule_save(cx);
        })
        .detach();
    }

    /// The workspace as it is saved.
    pub(super) fn saved_state(&self, cx: &App) -> WorkspaceState {
        let dock = serde_json::to_value(self.dock.read(cx).dump(cx))
            .ok()
            .and_then(|mut dock| {
                prune_dock(&mut dock, &|name, _| restorable(name)).then_some(dock)
            });
        let expanded = self
            .tree
            .read(cx)
            .expanded_dirs()
            .iter()
            .filter_map(|dir| relative_path(&self.root, dir))
            .collect();
        WorkspaceState {
            view: ProjectView {
                sidebar_open: self.sidebar_open,
                sidebar_width: self.sidebar_width,
                panel: match self.panel {
                    Panel::Files => SidebarPanel::Files,
                    Panel::SourceControl => SidebarPanel::SourceControl,
                    Panel::GitHub => SidebarPanel::GitHub,
                    Panel::Chats => SidebarPanel::Chats,
                },
                window_bounds: self.persist.bounds,
                diff: state::DiffViewState {
                    side_by_side: self.diff_prefs.side_by_side,
                    wrap: self.diff_prefs.wrap,
                },
                inline_blame: self.inline_blame,
                checkout: self
                    .checkout
                    .as_ref()
                    .filter(|checkout| !checkout.is_main)
                    .map(|checkout| checkout.id),
            },
            layout: CheckoutLayout { dock, expanded },
        }
    }

    /// Whether this workspace has a project whose layout may be saved.
    fn can_save(&self) -> bool {
        self.project_id.is_some() && self.missing.is_none()
    }

    /// Keeps where the window is now, to be saved.
    pub(super) fn note_bounds(&mut self, window: &Window, cx: &mut Context<Self>) {
        let bounds = Some(bounds_state(window));
        if self.persist.bounds != bounds {
            self.persist.bounds = bounds;
            self.persist.moved = true;
            self.schedule_save(cx);
        }
    }

    /// Saves about a second from now, unless something else changes first.
    pub(super) fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if !self.can_save() {
            return;
        }
        self.persist.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update(cx, |this, cx| this.save(cx)).ok();
        }));
    }

    /// Hands the workspace to the project store at once, which stores it in
    /// the background. Also used before switching away from the project or
    /// rebuilding this workspace.
    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        self.persist.save_task = None;
        if std::mem::take(&mut self.persist.moved) {
            self.keep_window(cx);
        }
        if !self.can_save() {
            return;
        }
        let Some(id) = self.project_id.clone() else {
            return;
        };
        let saved = self.saved_state(cx);
        self.projects
            .update(cx, |store, cx| store.save_state(&id, saved, cx));
    }

    /// Saves now, on this thread: the window is closing, and the app may
    /// quit before a background write would run.
    pub(super) fn save_now(&mut self, cx: &mut App) {
        self.persist.save_task = None;
        self.keep_window(cx);
        let id = self.project_id.clone().filter(|_| self.can_save());
        let saved = id.map(|id| (id, self.saved_state(cx)));
        self.projects.update(cx, |store, cx| {
            if let Some((id, saved)) = saved {
                store.save_state(&id, saved, cx);
            }
            store.flush_blocking();
        });
    }

    /// The next launch opens where this window is.
    fn keep_window(&self, cx: &mut App) {
        if let Some(bounds) = self.persist.bounds {
            self.projects
                .update(cx, |store, cx| store.keep_window(bounds, cx));
        }
    }
}

/// A leaf's own data from its [`PanelInfo`](gpui_kit::component::dock::PanelInfo).
fn panel_info(info: &gpui_kit::component::dock::PanelInfo) -> Value {
    match info {
        gpui_kit::component::dock::PanelInfo::Panel(value) => value.clone(),
        _ => Value::Null,
    }
}
