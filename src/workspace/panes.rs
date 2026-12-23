//! Pane and tab management for the workspace dock.

use std::any::TypeId;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::Placement;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dock::{
    BasePanel, BasePanelView, DockPlacement, InsertTarget, NodeId, PaneRef, PanelId,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EventEmitter, Window};

use crate::browser::{self, BrowserPanel, WebPage};
use crate::chat::ChatPanel;
use crate::editor::file_panel::FilePanel;
use crate::gallery::Gallery;
use crate::git::diff_panel::{DiffPanel, DiffTarget};
use crate::tab::{self, TabActivated, TabKind};
use crate::terminals::{self, TerminalPanel};

use super::{Pane, Workspace};

/// Why every tab is about to go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaving {
    /// They close, and what they hold ends.
    Closing,
    /// Another project takes the window. Terminals carry on without it.
    Switching,
}

impl Workspace {
    // Panes and tabs ---------------------------------------------------------

    /// Every pane, in layout order: left to right, top to bottom.
    pub(super) fn panes(&self, cx: &App) -> Vec<Pane> {
        let mut panes = Vec::new();
        if let Some(tree) = self.dock.read(cx).layout(DockPlacement::Center) {
            tree.root().walk(&mut |node| {
                if let PaneRef::Tabs { panels, active_ix } = node.kind() {
                    panes.push(Pane {
                        node: node.id(),
                        panels: panels.to_vec(),
                        active_ix,
                    });
                }
            });
        }
        panes
    }

    /// The pane holding the last tab the user turned to, or else the first.
    pub(super) fn active_pane(&self, cx: &App) -> Option<Pane> {
        let mut panes = self.panes(cx);
        let ix = self
            .active_panel
            .and_then(|panel| panes.iter().position(|pane| pane.panels.contains(&panel)))
            .unwrap_or(0);
        (ix < panes.len()).then(|| panes.swap_remove(ix))
    }

    pub(super) fn panel(&self, id: PanelId, cx: &App) -> Option<Arc<dyn BasePanelView>> {
        self.dock.read(cx).panel(id).cloned()
    }

    /// What the active pane is showing.
    pub(super) fn active_kind(&self, cx: &App) -> Option<TabKind> {
        let shown = self.active_pane(cx)?.displayed()?;
        tab::kind_of(&self.panel(shown, cx)?, cx)
    }

    /// Shows `panel` in its pane and makes that pane the active one, without
    /// moving focus.
    pub(super) fn select(&mut self, panel: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        self.dock
            .update(cx, |dock, cx| dock.select_panel(panel, window, cx));
        self.active_panel = Some(panel);
        cx.notify();
    }

    /// Shows `panel` and moves focus into it.
    pub(super) fn activate(&mut self, panel: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        self.select(panel, window, cx);
        self.focus_active(window, cx);
    }

    /// Focus follows the active pane's displayed tab: a file's code view or a
    /// session's composer. With no tabs, the workspace root keeps it, so
    /// commands still arrive.
    pub(super) fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self
            .active_pane(cx)
            .and_then(|pane| pane.displayed())
            .and_then(|panel| self.panel(panel, cx));
        match shown {
            Some(panel) => window.focus(&panel.focus_handle(cx), cx),
            None => window.focus(&self.focus, cx),
        }
    }

    /// Adds a panel as the displayed tab of `pane`, or of a new pane when
    /// there is none, and makes it the active panel. Focus stays put.
    pub(super) fn add_panel(
        &mut self,
        panel: Arc<dyn BasePanelView>,
        pane: Option<NodeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = panel.panel_id(cx);
        // The dock adds to its first pane. To land elsewhere the panel is
        // added there, then moved, and the first pane gets back the tab it
        // was showing.
        let first = self.panes(cx).into_iter().next();
        self.dock.update(cx, |dock, cx| {
            dock.add_panel_view(panel, DockPlacement::Center, None, window, cx);
            if let (Some(pane), Some(first)) = (pane, first)
                && pane != first.node
            {
                let target = InsertTarget::Tabs {
                    node: pane,
                    ix: None,
                    activate: true,
                };
                dock.move_panel(id, target, window, cx);
                if let Some(shown) = first.displayed() {
                    dock.select_panel(shown, window, cx);
                }
            }
        });
        self.active_panel = Some(id);
        cx.notify();
    }

    /// The open tab holding a `T` that `is_it` accepts, wherever it is.
    pub(super) fn find_tab<T: 'static>(
        &self,
        cx: &App,
        is_it: impl Fn(&T) -> bool,
    ) -> Option<PanelId> {
        self.panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .find(|id| {
                self.panel(*id, cx).is_some_and(|panel| {
                    panel
                        .as_any()
                        .downcast_ref::<Entity<T>>()
                        .is_some_and(|panel| is_it(panel.read(cx)))
                })
            })
    }

    /// Turns to the open tab holding a `T` that `is_it` accepts. `false`
    /// when there is none, and one has to be opened.
    pub(super) fn turn_to<T: 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        is_it: impl Fn(&T) -> bool,
    ) -> bool {
        let Some(panel) = self.find_tab(cx, is_it) else {
            return false;
        };
        self.activate(panel, window, cx);
        true
    }

    /// Opens `panel` as the active pane's displayed tab and focuses it.
    pub(super) fn open_tab<P: BasePanel>(
        &mut self,
        panel: Entity<P>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.active_pane(cx).map(|pane| pane.node);
        self.add_panel(Arc::new(panel), pane, window, cx);
        self.focus_active(window, cx);
    }

    /// Tracks `panel` as the active one whenever the user turns to it.
    pub(super) fn watch_panel<P: EventEmitter<TabActivated>>(
        &mut self,
        panel: &Entity<P>,
        cx: &mut Context<Self>,
    ) {
        let id = PanelId::from(panel.entity_id());
        let is_chat = TypeId::of::<P>() == TypeId::of::<ChatPanel>();
        cx.subscribe(panel, move |this, _, _: &TabActivated, cx| {
            if is_chat {
                this.last_chat = Some(id);
            }
            if this.active_panel != Some(id) {
                this.active_panel = Some(id);
                // The pane's shown tab may have changed too.
                this.schedule_save(cx);
                cx.notify();
            }
        })
        .detach();
    }

    /// A new file tab showing `path`, opening its document once more.
    pub(super) fn file_panel(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Arc<dyn BasePanelView> {
        let id = self
            .documents
            .update(cx, |documents, cx| documents.open(path, cx));
        let slot = self.repo_slot(path);
        let (documents, repo, root) = (
            self.documents.clone(),
            slot.store.clone(),
            slot.root.clone(),
        );
        let blame = self.inline_blame;
        let panel = cx.new(|cx| FilePanel::new(id, documents, repo, root, blame, window, cx));
        self.watch_panel(&panel, cx);
        Arc::new(panel)
    }

    /// A new diff tab for `target`, opening its document once more.
    pub(super) fn diff_panel(
        &mut self,
        target: &DiffTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Arc<dyn BasePanelView> {
        let id = self
            .documents
            .update(cx, |documents, cx| documents.open(&target.path, cx));
        let documents = self.documents.clone();
        let slot = self.repo_slot(&target.path);
        let (repo, root, prefs) = (slot.store.clone(), slot.root.clone(), self.diff_prefs);
        let (source, old_path) = (target.source, target.old_path.clone());
        let panel = cx.new(|cx| {
            DiffPanel::new(
                id, source, old_path, documents, &repo, &root, prefs, window, cx,
            )
        });
        let confirm = self.settings.read(cx).settings().confirm_discard;
        panel.update(cx, |diff, _| diff.set_confirm_discard(confirm));
        self.watch_diff(&panel, cx);
        Arc::new(panel)
    }

    pub(super) fn document_path(
        &self,
        id: files_core::documents::DocumentId,
        cx: &App,
    ) -> Option<PathBuf> {
        self.documents
            .read(cx)
            .document(id)
            .map(|document| document.path().to_path_buf())
    }

    /// Pushes the confirm-before-discard setting into every source-control
    /// panel and every open diff tab.
    pub(super) fn apply_confirm_discard(&self, confirm: bool, cx: &mut Context<Self>) {
        for slot in &self.repos {
            slot.panel
                .update(cx, |panel, _| panel.set_confirm_discard(confirm));
        }
        let panels: Vec<PanelId> = self
            .panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .collect();
        for id in panels {
            if let Some(panel) = self.panel(id, cx)
                && let Some(diff) = panel.as_any().downcast_ref::<Entity<DiffPanel>>()
            {
                diff.update(cx, |diff, _| diff.set_confirm_discard(confirm));
            }
        }
    }

    /// A new design-system tab. There is only ever one: reopening turns to
    /// the tab already open instead of stacking copies.
    pub(super) fn open_design_system(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.turn_to(window, cx, |_: &Gallery| true) {
            return;
        }
        let panel = cx.new(|cx| Gallery::new(self.chats.clone(), window, cx));
        self.watch_panel(&panel, cx);
        self.open_tab(panel, window, cx);
    }

    /// Takes a tab out of the dock at once, whatever it holds. A file tab
    /// lets go of its document, a terminal or a page ends with its tab, and so
    /// does a chat nothing was written in.
    pub(super) fn remove_panel(
        &mut self,
        panel: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.panel(panel, cx) {
            self.dock
                .update(cx, |dock, cx| tab::remove(&view, dock, window, cx));
            if let Some(panel) = view.as_any().downcast_ref::<Entity<TerminalPanel>>() {
                let id = panel.read(cx).terminal().read(cx).id().clone();
                terminals::list::close(&id, cx);
            }
            if let Some(panel) = view.as_any().downcast_ref::<Entity<BrowserPanel>>() {
                let id = panel.read(cx).page().read(cx).id().clone();
                browser::list::close(&id, cx);
            }
            if let Some(panel) = view.as_any().downcast_ref::<Entity<ChatPanel>>() {
                let id = panel.read(cx).conversation_id().to_owned();
                self.chats.update(cx, |store, cx| store.tab_closed(&id, cx));
            }
        }
    }

    /// Closes the active pane's displayed tab.
    pub(super) fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.active_pane(cx).and_then(|pane| pane.displayed()) {
            self.close_panel(shown, window, cx);
        }
    }

    /// Closes `panel`, asking first when it holds something unsaved. Its
    /// pane shows its neighbor, or goes away with its last tab.
    pub(super) fn close_panel(
        &mut self,
        panel: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lost = self
            .panel(panel, cx)
            .and_then(|panel| tab::unsaved(&panel, cx));
        let Some(lost) = lost else {
            self.close_now(panel, window, cx);
            return;
        };
        let this = cx.weak_entity();
        crate::ui::confirm(
            window,
            cx,
            "Close this tab?",
            lost,
            "Close and discard",
            true,
            move |window, cx| {
                this.update(cx, |this, cx| this.close_now(panel, window, cx))
                    .ok();
            },
        );
    }

    pub(super) fn close_now(
        &mut self,
        panel: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.active_pane(cx);
        self.remove_panel(panel, window, cx);
        // Stay in the same pane while it lasts.
        self.active_panel = active.and_then(|active| {
            self.panes(cx)
                .into_iter()
                .find(|candidate| candidate.node == active.node)
                .and_then(|pane| pane.displayed())
        });
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The open tabs that hold something unsaved.
    fn unsaved_tabs(&self, cx: &App) -> usize {
        self.panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .filter_map(|panel| self.panel(panel, cx))
            .filter(|panel| tab::unsaved(panel, cx).is_some())
            .count()
    }

    /// The open terminals with a program running.
    fn busy_terminals(&self, cx: &App) -> usize {
        self.panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .filter_map(|panel| self.panel(panel, cx))
            .filter(|panel| panel.as_any().is::<Entity<TerminalPanel>>())
            .filter(|panel| tab::unsaved(panel, cx).is_some())
            .count()
    }

    /// Runs `then`, which takes every tab away, once the user has agreed to
    /// lose what the tabs hold. Runs it at once when they hold nothing.
    pub(super) fn leaving_tabs(
        &mut self,
        leaving: Leaving,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (title, unsaved) = match leaving {
            Leaving::Closing => ("Close all tabs?", self.unsaved_tabs(cx)),
            Leaving::Switching => (
                "Switch project?",
                self.unsaved_tabs(cx) - self.busy_terminals(cx),
            ),
        };
        let lost = match unsaved {
            0 => {
                then(self, window, cx);
                return;
            }
            1 => "One tab holds something unsent, unsaved or still running. It will be lost."
                .to_owned(),
            count => format!(
                "{count} tabs hold something unsent, unsaved or still running. It will be lost."
            ),
        };
        let this = cx.weak_entity();
        crate::ui::confirm(
            window,
            cx,
            title,
            lost,
            "Discard",
            true,
            move |window, cx| {
                this.update(cx, |this, cx| then(this, window, cx)).ok();
            },
        );
    }

    /// Whether the window can close now. When that would lose something it
    /// can't yet: the user is asked, and the window closes if they agree.
    pub(super) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let unsaved = self.unsaved_tabs(cx);
        let working = self.chats.read(cx).busy();
        // The app ends with its last window, and every terminal with it.
        let elsewhere = cx.windows().len() <= 1 && terminals::list::busy_elsewhere(&self.root, cx);
        let updating = cx.windows().len() <= 1 && self.updates.read(cx).installing();
        if (unsaved == 0 && !working && !elsewhere && !updating) || self.closing {
            return true;
        }
        let lost = match (working, unsaved) {
            _ if updating => {
                "An agent is being updated. Closing openAE now can leave the update half done."
            }
            (true, 0) => "An agent is still working in this project. Closing stops it.",
            (true, _) => {
                "An agent is still working in this project, and some tabs hold something you \
                 haven't sent or saved, or a program still running. Closing stops the agent and \
                 loses the rest."
            }
            (false, 0) => {
                "A program is still running in another project's terminal. Closing stops it."
            }
            (false, _) => {
                "Some tabs hold something unsent, unsaved or still running. It will be lost."
            }
        };
        let this = cx.weak_entity();
        crate::ui::confirm(
            window,
            cx,
            "Close this window?",
            lost,
            "Close window",
            true,
            move |window, cx| {
                this.update(cx, |this, _| this.closing = true).ok();
                window.remove_window();
            },
        );
        false
    }

    /// Closes every tab in every pane, asking first when some hold something
    /// unsaved.
    pub(super) fn close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leaving_tabs(Leaving::Closing, window, cx, |this, window, cx| {
            let panels: Vec<PanelId> = this
                .panes(cx)
                .into_iter()
                .flat_map(|pane| pane.panels)
                .collect();
            for panel in panels {
                this.remove_panel(panel, window, cx);
            }
            this.active_panel = None;
            this.focus_active(window, cx);
            cx.notify();
        });
    }

    /// Moves to the tab `step` places away in the active pane, wrapping
    /// around the ends.
    pub(super) fn cycle_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.active_pane(cx) else {
            return;
        };
        let count = pane.panels.len() as isize;
        if count == 0 {
            return;
        }
        let ix = (pane.active_ix as isize + step).rem_euclid(count) as usize;
        self.activate(pane.panels[ix], window, cx);
    }

    /// Focuses pane `n` (from 0), in layout order.
    pub(super) fn focus_pane(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.panes(cx).get(n).and_then(|pane| pane.displayed()) {
            self.activate(shown, window, cx);
        }
    }

    fn shown_terminal(&self, panel: PanelId, cx: &App) -> Option<Entity<terminals::Terminal>> {
        self.panel(panel, cx)?
            .as_any()
            .downcast_ref::<Entity<TerminalPanel>>()
            .map(|panel| panel.read(cx).terminal().clone())
    }

    fn shown_page(&self, panel: PanelId, cx: &App) -> Option<Entity<WebPage>> {
        self.panel(panel, cx)?
            .as_any()
            .downcast_ref::<Entity<BrowserPanel>>()
            .map(|panel| panel.read(cx).page().clone())
    }

    /// Opens the active tab again in a new pane beside its own; beside a
    /// terminal, a new one in the same folder, and beside a page, a new one
    /// at the same address.
    pub(super) fn split(
        &mut self,
        placement: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.active_pane(cx) else {
            return;
        };
        let Some(shown) = pane.displayed() else {
            return;
        };
        let target = match self
            .panel(shown, cx)
            .and_then(|panel| tab::kind_of(&panel, cx))
        {
            Some(kind @ (TabKind::File(id) | TabKind::Diff(id, _))) => {
                let Some(path) = self.document_path(id, cx) else {
                    return;
                };
                let diff = self
                    .panel(shown, cx)
                    .and_then(|panel| panel.as_any().downcast_ref::<Entity<DiffPanel>>().cloned())
                    .map(|diff| diff.read(cx).target());
                let copy = match (kind, diff) {
                    (TabKind::Diff(..), Some(target)) => self.diff_panel(&target, window, cx),
                    _ => self.file_panel(&path, window, cx),
                };
                let copy_id = copy.panel_id(cx);
                self.add_panel(copy, Some(pane.node), window, cx);
                copy_id
            }
            _ if self.shown_terminal(shown, cx).is_some() => {
                let folder = self
                    .shown_terminal(shown, cx)
                    .map(|terminal| terminal.read(cx).launch().folder.clone())
                    .unwrap_or_else(|| self.root.clone());
                let terminal = self.start_terminal(folder, cx);
                let panel: Arc<dyn BasePanelView> =
                    Arc::new(self.terminal_panel(terminal, window, cx));
                let id = panel.panel_id(cx);
                self.add_panel(panel, Some(pane.node), window, cx);
                id
            }
            _ if self.shown_page(shown, cx).is_some() => {
                let address = self
                    .shown_page(shown, cx)
                    .and_then(|page| page.read(cx).url());
                let page = self.start_page(address, cx);
                let panel: Arc<dyn BasePanelView> = Arc::new(self.page_panel(page, window, cx));
                let id = panel.panel_id(cx);
                self.add_panel(panel, Some(pane.node), window, cx);
                id
            }
            _ => {
                // Splitting a chat/history/GitHub tab used to do nothing at
                // all; say why instead of swallowing the command.
                window.push_notification(
                    Notification::warning(
                        "Only file, diff, terminal and browser tabs can be split into a new pane.",
                    )
                    .autohide(true),
                    cx,
                );
                return;
            }
        };
        self.dock.update(cx, |dock, cx| {
            dock.split_at(pane.node, target, placement, window, cx);
        });
        self.activate(target, window, cx);
    }

    /// Moves the active tab into the next pane, or into a new pane on the
    /// right when there is only one.
    pub(super) fn move_to_next_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes = self.panes(cx);
        let Some(ix) = self
            .active_pane(cx)
            .and_then(|active| panes.iter().position(|pane| pane.node == active.node))
        else {
            return;
        };
        let pane = &panes[ix];
        let Some(shown) = pane.displayed() else {
            return;
        };
        if panes.len() == 1 {
            if pane.panels.len() > 1 {
                self.dock.update(cx, |dock, cx| {
                    dock.split_at(pane.node, shown, Placement::Right, window, cx);
                });
            }
        } else {
            let next = panes[(ix + 1) % panes.len()].node;
            // A file already open in the next pane just shows there.
            let kind = self
                .panel(shown, cx)
                .and_then(|panel| tab::kind_of(&panel, cx));
            let twin = panes[(ix + 1) % panes.len()]
                .panels
                .iter()
                .copied()
                .find(|other| {
                    kind.is_some()
                        && self
                            .panel(*other, cx)
                            .and_then(|panel| tab::kind_of(&panel, cx))
                            == kind
                });
            match twin {
                Some(twin) => {
                    self.remove_panel(shown, window, cx);
                    self.activate(twin, window, cx);
                    return;
                }
                None => {
                    let target = InsertTarget::Tabs {
                        node: next,
                        ix: None,
                        activate: true,
                    };
                    self.dock
                        .update(cx, |dock, cx| dock.move_panel(shown, target, window, cx));
                }
            }
        }
        self.activate(shown, window, cx);
    }
}
