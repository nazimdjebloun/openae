//! File operations and disk change handling.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use files_core::file_content::{MAX_PREVIEW_BYTES, load_bytes};
use git::{FileVersion, read_file_bytes, read_file_text};
use gpui_kit::component::Placement;
use gpui_kit::component::dock::{
    BasePanelView, DockPlacement, InsertTarget, NodeId, PaneRef, PanelId,
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Axis, Entity, Window};

use crate::agent_tools::{Place, TabLink};
use crate::chat::ChatPanel;
use crate::editor::preview::Kind;
use crate::git::diff_panel::{DiffSource, DiffTarget};
use crate::perf;
use crate::tab::{self, TabKind};
use crate::ui::pictures::MAX_FILE;

use super::{Pane, Workspace};

impl Workspace {
    // Files ------------------------------------------------------------------

    /// A batch of changes on disk: the tree re-reads the folders it shows,
    /// the open documents among the paths reload once each (even files the
    /// tree hides: a tab showing one should still follow it), and git reads
    /// the paths' status again. Git decides what counts there, not the tree:
    /// it may track a file in an ignored folder or one named `target`, and a
    /// path read of ignored churn costs little.
    pub(super) fn files_changed(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let count = paths.len();
        perf::span(
            || format!("disk changes ({count} paths)"),
            || {
                self.tree
                    .update(cx, |tree, cx| tree.apply_disk_changes(paths.clone(), cx))
            },
        );
        self.documents
            .update(cx, |documents, cx| documents.reload_paths(&paths, cx));
        self.route_files_changed(paths, cx);
    }

    /// The watcher may have missed changes: the tree re-reads every folder
    /// it has loaded, every open document reloads, and git reads everything.
    pub(super) fn rescan(&mut self, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.reload_all(cx));
        self.documents
            .update(cx, |documents, cx| documents.reload_all(cx));
        self.refresh_repos(cx);
    }

    /// Shows `path` in the active pane: its tab there if it has one, or else
    /// a new tab sharing the open document. Focus stays where it is, usually
    /// the tree, so arrow keys keep working.
    pub(super) fn open_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if !self.select_existing(path, &TabKind::File, window, cx) {
            let pane = self.active_pane(cx).map(|pane| pane.node);
            let panel = self.file_panel(path, window, cx);
            self.add_panel(panel, pane, window, cx);
        }
    }

    /// Opens `path` as [`Self::open_file`] does, with the caret on `line`
    /// (1-based) if given.
    pub(super) fn open_file_at(
        &mut self,
        path: &Path,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file(path, window, cx);
        self.goto_line_in_active(line, window, cx);
    }

    /// Opens `path` in its own pane split right of the active pane, with
    /// the caret on `line` if given: a middle-click's file, beside the
    /// tab it was clicked from.
    pub(super) fn open_file_split(
        &mut self,
        path: &Path,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.active_pane(cx) else {
            return;
        };
        let panel = self.file_panel(path, window, cx);
        let copy_id = panel.panel_id(cx);
        self.add_panel(panel, Some(pane.node), window, cx);
        self.dock.update(cx, |dock, cx| {
            dock.split_at(pane.node, copy_id, Placement::Right, window, cx);
        });
        self.activate(copy_id, window, cx);
        self.goto_line_in_active(line, window, cx);
    }

    /// Opens a file listed by the chat agent beside that conversation's
    /// chat, which stays in view. A file the agent `edited` opens as what
    /// changed in it, or as the file when git sees no change; one it read
    /// opens as the file, on the mention's line if any.
    ///
    /// Files listed one after the other become tabs of the same pane: the
    /// chat only gets a new pane beside it when there is none to use.
    pub(super) fn open_listed_file(
        &mut self,
        conversation_id: String,
        path: &Path,
        line: Option<u32>,
        edited: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = path.to_path_buf();
        // Outside a repo there is nothing to compare an edit with.
        let compare = edited && self.repo_slot(&path).store.read(cx).info().is_some();
        let look = {
            let path = path.clone();
            cx.background_spawn(async move {
                path.is_file()
                    .then(|| compare.then(|| changed_since(&path)).flatten())
            })
        };
        cx.spawn_in(window, async move |this, cx| {
            let Some(source) = look.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.show_beside_chat(&conversation_id, &path, source, line, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows `path`, or its diff from `source`, in the pane beside the chat.
    fn show_beside_chat(
        &mut self,
        conversation_id: &str,
        path: &Path,
        source: Option<DiffSource>,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Bring the listing conversation's own chat pane forward first, so
        // the file lands beside it even if another pane had focus.
        let chat = self.find_tab(cx, |chat: &ChatPanel| {
            chat.conversation_id() == conversation_id
        });
        if let Some(chat) = chat {
            self.select(chat, window, cx);
        }
        let chat_node = self.active_pane(cx).map(|pane| pane.node);
        let existing = self
            .documents
            .read(cx)
            .id_for_path(path)
            .map(|id| match source {
                Some(source) => TabKind::Diff(id, source),
                None => TabKind::File(id),
            })
            .and_then(|kind| {
                self.panes(cx)
                    .into_iter()
                    .filter(|pane| Some(pane.node) != chat_node)
                    .flat_map(|pane| pane.panels)
                    .find(|panel| self.kind_of_panel(*panel, cx) == Some(kind))
            });
        if let Some(panel) = existing {
            self.activate(panel, window, cx);
            self.goto_line_in_active(line, window, cx);
            return;
        }
        let panel = match source {
            Some(source) => self.diff_panel(&DiffTarget::new(path, source), window, cx),
            None => self.file_panel(path, window, cx),
        };
        let id = self.put_beside(panel, chat_node, window, cx);
        self.activate(id, window, cx);
        self.goto_line_in_active(line, window, cx);
    }

    /// Adds `panel` to the pane beside the one at `chat`, made now when there
    /// is none.
    pub(super) fn put_beside(
        &mut self,
        panel: Arc<dyn BasePanelView>,
        chat: Option<NodeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PanelId {
        let id = panel.panel_id(cx);
        let beside = self.pane_beside(chat, cx, &|_| true);
        let shown = chat.and_then(|chat| {
            let mut panes = self.panes(cx).into_iter();
            panes.find(|pane| pane.node == chat)?.displayed()
        });
        self.add_panel(panel, beside.or(chat), window, cx);
        if let (None, Some(chat)) = (beside, chat) {
            self.dock.update(cx, |dock, cx| {
                dock.split_at(chat, id, Placement::Right, window, cx);
            });
            // It left the chat's pane, which would turn to its last tab.
            if let Some(shown) = shown {
                self.select(shown, window, cx);
            }
        }
        id
    }

    /// Adds a tab an agent opened, without taking the user from theirs. It
    /// goes where the agent wants it, when that chat is open here.
    pub(super) fn add_agents_tab(
        &mut self,
        panel: Arc<dyn BasePanelView>,
        place: Option<(String, Place)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.shown_tab(cx);
        let id = panel.panel_id(cx);
        let place = place.filter(|(chat, _)| self.chat_pane(chat, cx).is_some());
        let pane = match &place {
            Some((chat, _)) => self.chat_pane(chat, cx).map(|(_, pane)| pane),
            None => self.active_pane(cx),
        };
        self.add_panel(panel, pane.as_ref().map(|pane| pane.node), window, cx);
        let shown = [pane.and_then(|pane| pane.displayed()), before];
        for shown in shown.into_iter().flatten() {
            self.select(shown, window, cx);
        }
        if let Some((chat, place)) = place {
            self.place_tab(id, &chat, place, window, cx);
        }
    }

    /// What the active pane shows. That can be another tab than the last one
    /// that had the keyboard.
    pub(super) fn shown_tab(&self, cx: &App) -> Option<PanelId> {
        self.active_pane(cx).and_then(|pane| pane.displayed())
    }

    /// The open chat of `conversation`, and the pane it is in.
    pub(super) fn chat_pane(&self, conversation: &str, cx: &App) -> Option<(PanelId, Pane)> {
        let chat = self.find_tab(cx, |chat: &ChatPanel| {
            chat.conversation_id() == conversation
        })?;
        Some((chat, self.pane_of(chat, cx)?))
    }

    pub(super) fn pane_of(&self, panel: PanelId, cx: &App) -> Option<Pane> {
        let mut panes = self.panes(cx).into_iter();
        panes.find(|pane| pane.panels.contains(&panel))
    }

    /// Moves an open tab where the agent of `conversation` wants it. The user
    /// stays where they are.
    pub(super) fn move_agents_tab(
        &mut self,
        tab: &TabLink,
        conversation: &str,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.linked_tab(tab, cx) {
            self.place_tab(panel, conversation, place, window, cx);
        }
    }

    pub(super) fn place_tab(
        &mut self,
        panel: PanelId,
        conversation: &str,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some((chat, chat_pane)), Some(pane)) =
            (self.chat_pane(conversation, cx), self.pane_of(panel, cx))
        else {
            return;
        };
        let before = self.shown_tab(cx);
        let together = pane.node == chat_pane.node;
        let chats_column = self.column(chat_pane.node, cx);
        // Next to the chat, not under or over it, and there without `panel`.
        let beside = self.pane_beside(Some(chat_pane.node), cx, &|other| {
            !chats_column.contains(&other.node) && other.panels != [panel]
        });
        match place {
            Place::Tab if !together => self.move_tab(panel, chat_pane.node, false, window, cx),
            Place::Tab => {}
            Place::Beside => {
                let column = self.column(pane.node, cx);
                let there = !chats_column.contains(&pane.node) && column[0] == pane.node;
                match beside {
                    _ if there => {}
                    Some(node) => self.move_tab(panel, node, true, window, cx),
                    None => self.split_off(panel, chat_pane.node, Placement::Right, window, cx),
                }
            }
            Place::Below => {
                let over = beside.unwrap_or(chat_pane.node);
                let column = self.column(over, cx);
                let under = column.iter().skip_while(|node| **node != over).nth(1);
                match under {
                    Some(under) if *under == pane.node => {}
                    Some(under) => self.move_tab(panel, *under, true, window, cx),
                    None => self.split_off(panel, over, Placement::Bottom, window, cx),
                }
            }
        }
        // Its old place shows the chat, not whichever tab was next to it.
        if together && chat_pane.displayed() == Some(panel) {
            self.select(chat, window, cx);
        }
        if place != Place::Tab {
            self.select(panel, window, cx);
        }
        match before {
            Some(before) if place != Place::Tab || before != panel => {
                self.select(before, window, cx);
            }
            _ => self.select(chat, window, cx),
        }
    }

    /// The panes stacked with the one at `node`, from the top, or that one
    /// alone.
    pub(super) fn column(&self, node: NodeId, cx: &App) -> Vec<NodeId> {
        let mut column = vec![node];
        if let Some(tree) = self.dock.read(cx).layout(DockPlacement::Center) {
            tree.root().walk(&mut |split| {
                if let PaneRef::Split { axis, children, .. } = split.kind()
                    && axis == Axis::Vertical
                    && children.iter().any(|child| child.id() == node)
                {
                    column.clear();
                    for child in children {
                        child.walk(&mut |inner| {
                            if matches!(inner.kind(), PaneRef::Tabs { .. }) {
                                column.push(inner.id());
                            }
                        });
                    }
                }
            });
        }
        column
    }

    pub(super) fn split_off(
        &self,
        panel: PanelId,
        node: NodeId,
        side: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dock
            .update(cx, |dock, cx| dock.split_at(node, panel, side, window, cx));
    }

    pub(super) fn move_tab(
        &self,
        panel: PanelId,
        node: NodeId,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = InsertTarget::Tabs {
            node,
            ix: None,
            activate,
        };
        self.dock
            .update(cx, |dock, cx| dock.move_panel(panel, target, window, cx));
    }

    /// The pane to put a chat's files in, when there is one besides the
    /// chat's own that `may` be used: the nearest one after it that shows files, else before
    /// it, else one without a chat in it.
    fn pane_beside(
        &self,
        chat: Option<NodeId>,
        cx: &App,
        may: &dyn Fn(&Pane) -> bool,
    ) -> Option<NodeId> {
        let mut panes = self.panes(cx);
        let at = panes.iter().position(|pane| Some(pane.node) == chat)?;
        let before = panes.drain(..at).rev().collect::<Vec<_>>();
        let others = panes.into_iter().skip(1).chain(before);
        let others = others.filter(|pane| may(pane)).collect::<Vec<_>>();
        let shows_files = |pane: &&Pane| {
            pane.panels.iter().any(|panel| {
                matches!(
                    self.kind_of_panel(*panel, cx),
                    Some(TabKind::File(_) | TabKind::Diff(..))
                )
            })
        };
        let has_chat = |pane: &&Pane| {
            pane.panels.iter().any(|panel| {
                self.panel(*panel, cx)
                    .is_some_and(|panel| panel.as_any().is::<Entity<ChatPanel>>())
            })
        };
        others
            .iter()
            .find(shows_files)
            .or_else(|| others.iter().find(|pane| !has_chat(pane)))
            .map(|pane| pane.node)
    }

    pub(super) fn kind_of_panel(&self, panel: PanelId, cx: &App) -> Option<TabKind> {
        tab::kind_of(&self.panel(panel, cx)?, cx)
    }

    /// Asks for a line number and puts the active file tab's caret on it.
    pub(super) fn go_to_line_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.active_kind(cx), Some(TabKind::File(_))) {
            return;
        }
        let this = cx.weak_entity();
        crate::ui::text_prompt(
            window,
            cx,
            "Go to line",
            "Go",
            vec![crate::ui::PromptField::new("Line").placeholder("Line number")],
            move |values, window, cx| {
                let Some(line) = values
                    .first()
                    .and_then(|value| value.trim().parse::<u32>().ok())
                    .filter(|line| *line > 0)
                else {
                    return;
                };
                this.update(cx, |this, cx| {
                    this.goto_line_in_active(Some(line), window, cx);
                })
                .ok();
            },
        );
    }

    /// Puts the active file tab's caret on `line` (1-based), if given.
    pub(super) fn goto_line_in_active(
        &mut self,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(line) = line else {
            return;
        };
        let Some(pane) = self.active_pane(cx) else {
            return;
        };
        let Some(active) = pane.panels.get(pane.active_ix).copied() else {
            return;
        };
        let Some(view) = self.panel(active, cx) else {
            return;
        };
        if let Some(file) = view
            .as_any()
            .downcast_ref::<Entity<crate::editor::file_panel::FilePanel>>()
        {
            file.clone().update(cx, |file, cx| {
                file.go_to_line(line.saturating_sub(1), window, cx);
            });
        }
    }

    /// Shows `target`'s diff in the active pane, as [`Self::open_file`]
    /// shows the file.
    pub(super) fn open_diff(
        &mut self,
        target: DiffTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = target.source;
        if !self.select_existing(&target.path, &|id| TabKind::Diff(id, source), window, cx) {
            let pane = self.active_pane(cx).map(|pane| pane.node);
            let panel = self.diff_panel(&target, window, cx);
            self.add_panel(panel, pane, window, cx);
        }
    }

    /// Shows the active pane's tab of `kind` for `path`, if it has one.
    pub(super) fn select_existing(
        &mut self,
        path: &Path,
        kind: &dyn Fn(files_core::documents::DocumentId) -> TabKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.documents.read(cx).id_for_path(path) else {
            return false;
        };
        let existing = self.active_pane(cx).and_then(|pane| {
            pane.panels.into_iter().find(|panel| {
                self.panel(*panel, cx)
                    .and_then(|panel| tab::kind_of(&panel, cx))
                    == Some(kind(id))
            })
        });
        if let Some(existing) = existing {
            self.select(existing, window, cx);
        }
        existing.is_some()
    }
}

/// Which diff shows everything in `path` that is not committed, if git sees
/// a change at all. While nothing of it is staged that is the unstaged one,
/// whose changes can be staged and discarded. Blocking.
pub(crate) fn changed_since(path: &Path) -> Option<DiffSource> {
    if Kind::of(path) == Some(Kind::Picture) {
        return picture_changed_since(path);
    }
    let text = |version| read_file_text(path, version, MAX_PREVIEW_BYTES).ok();
    let head = text(FileVersion::Head)?;
    let same = |other: Option<&str>| match (head.as_deref(), other) {
        // Line endings are the checkout's business, not a change.
        (Some(head), Some(other)) => head.lines().eq(other.lines()),
        (None, None) => true,
        _ => false,
    };
    let disk = std::fs::read_to_string(path).ok();
    if same(disk.as_deref()) {
        return None;
    }
    let staged = text(FileVersion::Index)?;
    Some(if same(staged.as_deref()) {
        DiffSource::Unstaged
    } else {
        DiffSource::Head
    })
}

/// [`changed_since`] for a picture, which has no lines to compare.
fn picture_changed_since(path: &Path) -> Option<DiffSource> {
    let kept = |version| read_file_bytes(path, version, MAX_FILE).ok();
    let head = kept(FileVersion::Head)?;
    if load_bytes(path, MAX_FILE).ok() == head {
        return None;
    }
    Some(if kept(FileVersion::Index)? == head {
        DiffSource::Unstaged
    } else {
        DiffSource::Head
    })
}
