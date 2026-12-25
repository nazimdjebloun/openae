//! Tabs with something unfinished in them, such as a form for a pull request,
//! while the window shows another folder. A saved layout can't bring back
//! what was typed in them, so the tabs themselves wait here, with the repos
//! they are about.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::dock::{BasePanelView, PanelId};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window};

use super::Workspace;
use super::repos::RepoSlot;
use crate::tab;
use crate::terminals::TerminalPanel;

/// One tab that waits, and where it was.
pub(super) struct KeptTab {
    pub(super) view: Arc<dyn BasePanelView>,
    /// Its pane, counted in layout order.
    pane: usize,
    /// Its pane was showing it.
    shown: bool,
}

/// Tabs on their way back, which the builders of saved tabs pick from too.
pub(super) type Returning = Rc<RefCell<Vec<KeptTab>>>;

/// What waits of one folder.
pub(super) struct KeptFolder {
    pub(super) repos: Vec<RepoSlot>,
    pub(super) tabs: Vec<KeptTab>,
}

/// What waits, by the folder it is of.
pub(super) type Kept = HashMap<PathBuf, KeptFolder>;

/// Takes the tab `is_it` accepts out of `returning`.
pub(super) fn pick(
    returning: &Returning,
    is_it: impl Fn(&Arc<dyn BasePanelView>) -> bool,
) -> Option<Arc<dyn BasePanelView>> {
    let mut tabs = returning.borrow_mut();
    let at = tabs.iter().position(|tab| is_it(&tab.view))?;
    Some(tabs.remove(at).view)
}

impl Workspace {
    /// Puts the unfinished tabs of the folder on show aside, before another
    /// takes the window. Terminals wait on their own.
    pub(super) fn keep_unfinished(&mut self, cx: &mut Context<Self>) {
        let mut tabs = Vec::new();
        for (ix, pane) in self.panes(cx).iter().enumerate() {
            for panel in &pane.panels {
                let Some(view) = self.panel(*panel, cx) else {
                    continue;
                };
                if tab::unsaved(&view, cx).is_none() || view.as_any().is::<Entity<TerminalPanel>>()
                {
                    continue;
                }
                tabs.push(KeptTab {
                    view,
                    pane: ix,
                    shown: pane.displayed() == Some(*panel),
                });
            }
        }
        if tabs.is_empty() {
            return;
        }
        for slot in &self.repos {
            slot.github
                .update(cx, |panel, cx| panel.set_visible(false, cx));
        }
        let repos = std::mem::take(&mut self.repos);
        self.kept
            .insert(self.root.clone(), KeptFolder { repos, tabs });
    }

    /// Sets `view` aside for the folder at `path`, which is shown next, to be
    /// its tab on show.
    pub(super) fn keep_for(&mut self, path: PathBuf, view: Arc<dyn BasePanelView>) {
        let waiting = self.kept.entry(path).or_insert_with(|| KeptFolder {
            repos: Vec::new(),
            tabs: Vec::new(),
        });
        waiting.tabs.push(KeptTab {
            view,
            pane: 0,
            shown: true,
        });
    }

    /// Puts back the tabs that waited and that the saved layout didn't have.
    pub(super) fn bring_back_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for tab in self.returning.take() {
            let panes = self.panes(cx);
            let pane = panes.get(tab.pane).or(panes.last());
            let (node, before) = (
                pane.map(|pane| pane.node),
                pane.and_then(super::Pane::displayed),
            );
            let (id, active) = (tab.view.panel_id(cx), self.active_panel);
            self.add_panel(tab.view, node, window, cx);
            if let Some(before) = before.filter(|_| !tab.shown) {
                self.select(before, window, cx);
            }
            self.active_panel = active.or(Some(id));
        }
    }

    /// How many tabs wait.
    pub(super) fn kept_tabs(&self) -> usize {
        self.kept.values().map(|folder| folder.tabs.len()).sum()
    }

    /// Lets go of the tab `panel` that waits: it is done with. `false` when
    /// it doesn't wait.
    pub(super) fn let_go_of_kept(&mut self, panel: PanelId, cx: &App) -> bool {
        let before = self.kept_tabs();
        self.kept.retain(|_, folder| {
            folder.tabs.retain(|tab| tab.view.panel_id(cx) != panel);
            !folder.tabs.is_empty()
        });
        self.kept_tabs() < before
    }
}
