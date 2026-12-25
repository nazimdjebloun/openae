//! Several repos in one workspace: the opened folder's own repo (or none),
//! and every repo found inside it ([`git::find_repos`]). Each has its
//! own [`RepoStore`] and Source Control panel, so their state never mixes:
//! a write, a fetch or an error in one leaves the others alone. The sidebar
//! shows one panel at a time, picked with the repo selector; a file belongs
//! to the innermost repo holding it, for its tab, its diff, its history and
//! its changes on disk. The tree shows every repo's marks at once.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::ui::Button;
use files_core::debounce::GitChange;
use git::WorktreeWrite;
use git::git_status::GitStatus;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Focusable, Global, Subscription, Window, div};
use projects::state::WorkspaceState;
use serde_json::Value;

use crate::files::watcher::GitDir;
use crate::git::repo_store::{GitWrite, RepoChanged, RepoStore, WriteFinished};
use crate::git::source_control::{SourceControl, SourceControlEvent};
use crate::github::compose_panel::ComposeKind;
use crate::github::forge_store::ForgeStore;
use crate::github::panel::{GitHubPanel, GitHubPanelEvent};
use crate::ui::{color, space, text};

use super::Workspace;

/// The repos last found inside each folder shown, for when a window turns
/// back to it. Looking for them takes a moment, and the panels change once
/// they are there.
#[derive(Default)]
struct FoundBefore(HashMap<PathBuf, Vec<PathBuf>>);

impl Global for FoundBefore {}

/// One repo of the workspace: its store and its panel.
pub(super) struct RepoSlot {
    /// The repo's folder: the opened folder for the first slot (in a repo
    /// or not), a repo's top folder for the rest.
    pub(super) root: PathBuf,
    pub(super) store: Entity<RepoStore>,
    /// Its state on GitHub.
    pub(super) forge: Entity<ForgeStore>,
    pub(super) panel: Entity<SourceControl>,
    /// The panel showing its remote state on GitHub.
    pub(super) github: Entity<GitHubPanel>,
    _subscriptions: [Subscription; 4],
}

impl RepoSlot {
    pub(super) fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let store = cx.new(|cx| RepoStore::new(root.clone(), cx));
        let panel = cx.new(|cx| SourceControl::new(root.clone(), store.clone(), window, cx));
        let changed = cx.subscribe(&store, |this, _, _: &RepoChanged, cx| {
            this.watch_git_dirs(cx);
            this.update_marks(cx);
            cx.notify();
        });
        let of = root.clone();
        let written = cx.subscribe_in(
            &store,
            window,
            move |this, _, done: &WriteFinished, window, cx| {
                let made = match &done.write {
                    GitWrite::Worktree(WorktreeWrite::Add { path, .. }) => Some(path),
                    GitWrite::CheckoutPull(checkout) => checkout.worktree.as_ref(),
                    _ => None,
                };
                // One of a repo inside the project is no folder of it.
                if let Some(path) = made.filter(|_| done.error.is_none() && of == this.root) {
                    this.worktree_made(path, window, cx);
                }
            },
        );
        let events = cx.subscribe_in(&panel, window, Workspace::source_control_event);
        let forge = cx.new(|cx| ForgeStore::new(store.clone(), cx));
        let github = cx.new(|cx| GitHubPanel::new(forge.clone(), cx));
        let forge_for_events = forge.clone();
        let github_events = cx.subscribe_in(
            &github,
            window,
            move |this: &mut Workspace, _, event: &GitHubPanelEvent, window, cx| match event {
                GitHubPanelEvent::OpenPullRequest(number) => {
                    this.open_pull_request(&forge_for_events, *number, window, cx);
                }
                GitHubPanelEvent::OpenIssue(number) => {
                    this.open_issue(&forge_for_events, *number, window, cx);
                }
                GitHubPanelEvent::OpenRun(id) => {
                    this.open_run(&forge_for_events, *id, window, cx);
                }
                GitHubPanelEvent::NewIssue => {
                    this.open_compose(&forge_for_events, ComposeKind::Issue, window, cx);
                }
                GitHubPanelEvent::NewPullRequest(head) => {
                    let kind = ComposeKind::PullRequest { head: head.clone() };
                    this.open_compose(&forge_for_events, kind, window, cx);
                }
                GitHubPanelEvent::RunWorkflow => {
                    this.open_dispatch(&forge_for_events, window, cx);
                }
                GitHubPanelEvent::OpenRepository => {
                    this.open_overview(&forge_for_events, window, cx);
                }
                GitHubPanelEvent::HeaderChanged => cx.notify(),
            },
        );
        Self {
            root,
            store,
            forge,
            panel,
            github,
            _subscriptions: [changed, written, events, github_events],
        }
    }

    /// The name the selector shows: the folder's name.
    fn name(&self) -> String {
        self.root
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| self.root.display().to_string())
    }
}

/// The slots to start `root` with: its own first, then the repos the tabs of
/// `saved` need. Those in `kept` are used again: tabs that waited are about
/// them. Looking for all of them walks the folder, which can take a
/// second on a disk that has not read it yet: [`Workspace::sync_repos`] does
/// that.
pub(super) fn discover(
    root: &Path,
    saved: Option<&WorkspaceState>,
    mut kept: Vec<RepoSlot>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Vec<RepoSlot> {
    let dock = saved.and_then(|saved| saved.layout.dock.as_ref());
    let before = cx
        .try_global::<FoundBefore>()
        .and_then(|found| found.0.get(root).cloned());
    let inside =
        before.unwrap_or_else(|| dock.map_or_else(Vec::new, |dock| repos_of_tabs(root, dock)));
    std::iter::once(root.to_path_buf())
        .chain(inside)
        .map(
            |repo| match kept.iter().position(|slot| slot.root == repo) {
                // Nobody told it of changes meanwhile.
                Some(at) => {
                    let slot = kept.swap_remove(at);
                    slot.store.update(cx, |store, cx| store.refresh(cx));
                    slot
                }
                None => RepoSlot::new(repo, window, cx),
            },
        )
        .collect()
}

/// The repos inside `root` that hold what the tabs of a saved layout show.
fn repos_of_tabs(root: &Path, dock: &Value) -> Vec<PathBuf> {
    fn paths<'a>(value: &'a Value, found: &mut Vec<&'a str>) {
        match value {
            Value::Object(fields) => {
                for (name, value) in fields {
                    match value.as_str() {
                        Some(path) if name == "path" || name == "repo" => found.push(path),
                        _ => paths(value, found),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| paths(item, found)),
            _ => {}
        }
    }
    let mut saved = Vec::new();
    paths(dock, &mut saved);
    let mut repos: Vec<PathBuf> = saved
        .into_iter()
        .filter_map(|path| git::repo_inside(root, &root.join(path)))
        .collect();
    repos.sort();
    repos.dedup();
    repos
}

/// The slot first shown: the opened folder's repo, or the first repo inside
/// a folder that isn't one.
pub(super) fn first_selected(root: &Path, slots: &[RepoSlot]) -> usize {
    if slots.len() > 1 && !git::in_repo(root) {
        1
    } else {
        0
    }
}

/// The innermost slot holding `path`; the first slot holds everything.
fn slot_ix(slots: &[RepoSlot], path: &Path) -> usize {
    slots
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, slot)| path.starts_with(&slot.root))
        .max_by_key(|(_, slot)| slot.root.components().count())
        .map_or(0, |(ix, _)| ix)
}

/// The store and folder for `path`, for tabs built outside the workspace
/// (saved tabs coming back): the slots as they were when it was taken.
#[derive(Clone)]
pub(super) struct RepoLookup(Arc<[(PathBuf, Entity<RepoStore>)]>);

impl RepoLookup {
    pub(super) fn for_path(&self, path: &Path) -> (Entity<RepoStore>, PathBuf) {
        let ix = self
            .0
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, (root, _))| path.starts_with(root))
            .max_by_key(|(_, (root, _))| root.components().count())
            .map_or(0, |(ix, _)| ix);
        let (root, store) = &self.0[ix];
        (store.clone(), root.clone())
    }
}

impl Workspace {
    /// The slot holding `path`.
    pub(super) fn repo_slot(&self, path: &Path) -> &RepoSlot {
        &self.repos[slot_ix(&self.repos, path)]
    }

    /// The slot the sidebar shows.
    pub(super) fn selected_repo(&self) -> &RepoSlot {
        &self.repos[self.selected_repo.min(self.repos.len() - 1)]
    }

    pub(super) fn repo_lookup(&self) -> RepoLookup {
        RepoLookup(
            self.repos
                .iter()
                .map(|slot| (slot.root.clone(), slot.store.clone()))
                .collect(),
        )
    }

    /// Slots worth listing: the first only when it is a repo.
    fn listed_repos(&self, cx: &App) -> Vec<usize> {
        (0..self.repos.len())
            .filter(|ix| *ix > 0 || self.repos[0].store.read(cx).info().is_some())
            .collect()
    }

    /// Shows slot `ix`'s panel in the sidebar.
    pub(super) fn select_repo(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.repos.len() || ix == self.selected_repo {
            return;
        }
        if self
            .source_control
            .focus_handle(cx)
            .contains_focused(window, cx)
        {
            window.focus(&self.focus, cx);
        }
        // The new repo's GitHub panel shows the same list as the last one.
        let tab = self.selected_repo().github.read(cx).tab();
        self.selected_repo = ix;
        self.source_control = self.repos[ix].panel.clone();
        self.repos[ix]
            .github
            .update(cx, |panel, cx| panel.select_tab(tab, cx));
        self.update_github_visibility(cx);
        cx.notify();
    }

    /// Only the GitHub panel on show polls quickly.
    pub(super) fn update_github_visibility(&mut self, cx: &mut Context<Self>) {
        let showing = self.sidebar_open && self.panel == super::Panel::GitHub;
        let selected = self.selected_repo.min(self.repos.len() - 1);
        for (ix, slot) in self.repos.iter().enumerate() {
            let visible = showing && ix == selected;
            slot.github
                .update(cx, |panel, cx| panel.set_visible(visible, cx));
        }
    }

    /// Every store reads everything again, the one on show first.
    pub(crate) fn refresh_repos(&mut self, cx: &mut Context<Self>) {
        let shown = self.selected_repo.min(self.repos.len() - 1);
        let rest = self.repos[..shown].iter().chain(&self.repos[shown + 1..]);
        for slot in std::iter::once(&self.repos[shown]).chain(rest) {
            slot.store.update(cx, |repo, cx| repo.refresh(cx));
        }
    }

    /// Looks for repos again, off the main thread: it walks the folder.
    pub(super) fn sync_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let find = cx.background_spawn(async move { git::find_repos(&root) });
        self.repo_search = Some(cx.spawn_in(window, async move |this, cx| {
            let found = find.await;
            this.update_in(cx, |this, window, cx| this.set_repos(found, window, cx))
                .ok();
        }));
    }

    /// `found` are the repos inside the folder now: new ones get a slot,
    /// gone ones lose theirs.
    fn set_repos(&mut self, found: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        cx.update_default_global(|before: &mut FoundBefore, _| {
            before.0.insert(self.root.clone(), found.clone())
        });
        if self.repos[1..].iter().map(|slot| &slot.root).eq(&found) {
            return;
        }
        let selected = self.selected_repo().root.clone();
        let first = self.repos.remove(0);
        let mut kept: Vec<RepoSlot> = std::mem::take(&mut self.repos)
            .into_iter()
            .filter(|slot| found.contains(&slot.root))
            .collect();
        for repo in found {
            if !kept.iter().any(|slot| slot.root == repo) {
                kept.push(RepoSlot::new(repo, window, cx));
            }
        }
        kept.sort_by(|a, b| a.root.cmp(&b.root));
        self.repos = std::iter::once(first).chain(kept).collect();
        // The opened folder itself is only on show for want of a repo, or as
        // the first one.
        let ix = self
            .repos
            .iter()
            .position(|slot| slot.root == selected && slot.root != self.root)
            .unwrap_or_else(|| first_selected(&self.root, &self.repos));
        self.selected_repo = ix;
        self.source_control = self.repos[ix].panel.clone();
        let confirm = self.settings.read(cx).settings().confirm_discard;
        self.apply_confirm_discard(confirm, cx);
        self.update_marks(cx);
        self.update_github_visibility(cx);
        cx.notify();
    }

    /// Changed files go to the repos holding them.
    pub(super) fn route_files_changed(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.repos.len() == 1 {
            self.repos[0]
                .store
                .update(cx, |repo, cx| repo.files_changed(paths, cx));
            return;
        }
        let mut groups: Vec<Vec<PathBuf>> = vec![Vec::new(); self.repos.len()];
        for path in paths {
            groups[slot_ix(&self.repos, &path)].push(path);
        }
        for (slot, paths) in self.repos.iter().zip(groups) {
            if !paths.is_empty() {
                slot.store
                    .update(cx, |repo, cx| repo.files_changed(paths, cx));
            }
        }
    }

    /// Changes under each repo's `.git` go to its store; a `.git` appearing
    /// in a folder with no slot yet (a clone or `git init` inside the
    /// workspace) looks for repos again.
    pub(super) fn route_git_changed(
        &mut self,
        changes: &[(PathBuf, GitChange)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut look_again = false;
        for (repo, change) in changes {
            match self.repos.iter().find(|slot| slot.root == *repo) {
                Some(slot) => slot
                    .store
                    .update(cx, |store, cx| store.git_changed(*change, cx)),
                None if repo.join(".git").exists() => look_again = true,
                None => {
                    let slot = self.repo_slot(repo);
                    slot.store
                        .update(cx, |store, cx| store.git_changed(*change, cx));
                }
            }
        }
        if look_again {
            self.sync_repos(window, cx);
        }
    }

    /// Watches the git data the repos keep outside the opened folder, as a
    /// linked worktree or a folder inside a repo does.
    fn watch_git_dirs(&mut self, cx: &mut Context<Self>) {
        let mut dirs: Vec<GitDir> = Vec::new();
        for slot in &self.repos {
            let Some(info) = slot.store.read(cx).info() else {
                continue;
            };
            for dir in [info.worktree.git_dir(), info.repo.common_dir()] {
                let dir = GitDir {
                    dir: dir.to_path_buf(),
                    repo: slot.root.clone(),
                };
                if !dir.dir.starts_with(&self.root) && !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        self.watcher
            .update(cx, |watcher, _| watcher.watch_git_dirs(dirs));
    }

    /// The tree's marks: the one repo's, or every repo's merged, each file
    /// marked by the repo it belongs to.
    pub(super) fn update_marks(&mut self, cx: &mut Context<Self>) {
        let status = if self.repos.len() == 1 {
            self.repos[0].store.read(cx).marks().cloned()
        } else {
            let mut files = Vec::new();
            let mut any = false;
            for (ix, slot) in self.repos.iter().enumerate() {
                let Some(marks) = slot.store.read(cx).marks().cloned() else {
                    continue;
                };
                any = true;
                files.extend(
                    marks
                        .files
                        .iter()
                        .filter(|(path, _)| slot_ix(&self.repos, path) == ix)
                        .map(|(path, status)| (path.clone(), *status)),
                );
            }
            let branch = self
                .selected_repo()
                .store
                .read(cx)
                .branch()
                .unwrap_or_default()
                .to_string();
            any.then(|| Arc::new(GitStatus::from_files(&self.root, branch, files)))
        };
        self.tree
            .update(cx, |tree, cx| tree.set_git_status(status, cx));
    }

    /// Where a Source Control panel's requests go: every panel's, though
    /// only the one on show can ask.
    pub(super) fn source_control_event(
        &mut self,
        panel: &Entity<SourceControl>,
        event: &SourceControlEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SourceControlEvent::OpenFile(path) => self.open_file(path, window, cx),
            SourceControlEvent::OpenDiff(target) => self.open_diff(target.clone(), window, cx),
            SourceControlEvent::Reveal(path) => self.reveal(path, window, cx),
            SourceControlEvent::ShowCommit(id) => self.open_history(Some(*id), window, cx),
            SourceControlEvent::FileHistory(path) => self.open_file_history(path, window, cx),
            SourceControlEvent::OpenMerge(path) => self.open_merge(path, window, cx),
            SourceControlEvent::ShowWorktrees => self.open_worktrees(window, cx),
            SourceControlEvent::NewWorktree(branch) => {
                // The first is the project's own repo.
                if self.repos[0].panel == *panel {
                    self.new_worktree_dialog(branch.clone(), window, cx);
                } else {
                    let branch = branch.clone();
                    panel.update(cx, |panel, cx| panel.add_worktree(branch, window, cx));
                }
            }
            SourceControlEvent::RemoveWorktree(path) => {
                self.ask_to_remove_worktree(path, window, cx);
            }
            SourceControlEvent::OpenFolder(path) => {
                // After this event: switching rebuilds the workspace,
                // panel and all.
                let path = path.clone();
                cx.defer_in(window, move |this, window, cx| {
                    this.open_path(path, window, cx);
                });
            }
        }
    }

    /// The selector over the Source Control panel, when there is more than
    /// one repo to pick from.
    pub(super) fn repo_selector(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let listed = self.listed_repos(cx);
        if listed.len() < 2 {
            return None;
        }
        let selected = self.selected_repo();
        let branch = selected.store.read(cx).branch().map(str::to_string);
        let label = match &branch {
            Some(branch) => format!("{} · {branch}", selected.name()),
            None => selected.name(),
        };
        let entries: Vec<(usize, String, Option<String>, String)> = listed
            .iter()
            .map(|ix| {
                let slot = &self.repos[*ix];
                let detail = slot
                    .root
                    .strip_prefix(&self.root)
                    .ok()
                    .filter(|relative| !relative.as_os_str().is_empty())
                    .map_or_else(
                        || "opened folder".to_string(),
                        |relative| relative.display().to_string(),
                    );
                let branch = slot.store.read(cx).branch().map(str::to_string);
                (*ix, slot.name(), branch, detail)
            })
            .collect();
        let current = self.selected_repo;
        let this = cx.entity().downgrade();
        Some(
            h_flex()
                .px(space::s2())
                .pb(space::s1())
                .gap(space::s1())
                .items_center()
                .text_size(text::sm())
                .child(
                    div()
                        .text_color(color::text_tertiary())
                        .child(format!("{} repos", listed.len())),
                )
                .child(
                    Button::new("repo-selector")
                        .label(label)
                        .ghost()
                        .xsmall()
                        .dropdown_caret(true)
                        .tooltip("Switch repository")
                        .dropdown_menu(move |mut menu, _, _| {
                            for (ix, name, branch, detail) in &entries {
                                let (this, ix) = (this.clone(), *ix);
                                let (name, branch, detail) =
                                    (name.clone(), branch.clone(), detail.clone());
                                menu = menu.item(
                                    PopupMenuItem::element(move |_, _| {
                                        let title = match &branch {
                                            Some(branch) => format!("{name} · {branch}"),
                                            None => name.clone(),
                                        };
                                        v_flex().child(title).child(
                                            div()
                                                .text_size(text::xs())
                                                .text_color(color::text_tertiary())
                                                .child(detail.clone()),
                                        )
                                    })
                                    .checked(ix == current)
                                    .on_click(
                                        move |_, window, cx| {
                                            this.update(cx, |this, cx| {
                                                this.select_repo(ix, window, cx)
                                            })
                                            .ok();
                                        },
                                    ),
                                );
                            }
                            menu
                        }),
                ),
        )
    }
}
