//! Terminal tabs. A terminal outlives its tab when the window moves to
//! another project, and gets one again when it comes back.

use std::path::PathBuf;

use gpui_kit::component::dock::PanelId;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window};
use terminal::Launch;

use super::Workspace;
use crate::settings_store::SettingsStore;
use crate::terminals::{Owner, Terminal, TerminalAsks, TerminalPanel, list};

/// A shell in `folder`: the one chosen in settings, or the user's own.
pub(super) fn launch_in(folder: PathBuf, settings: &Entity<SettingsStore>, cx: &App) -> Launch {
    let shell = settings.read(cx).settings().terminal_shell.clone();
    Launch {
        shell: Some(shell).filter(|shell| !shell.trim().is_empty()),
        ..Launch::in_folder(folder)
    }
}

impl Workspace {
    /// Opens a terminal in the project's folder.
    pub(super) fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_id.is_none() || self.missing.is_some() {
            return;
        }
        let terminal = self.start_terminal(self.root.clone(), cx);
        let panel = self.terminal_panel(terminal, window, cx);
        self.open_tab(panel, window, cx);
    }

    pub(super) fn start_terminal(&self, folder: PathBuf, cx: &mut App) -> Entity<Terminal> {
        let launch = launch_in(folder, &self.settings, cx);
        list::open(self.root.clone(), launch, Owner::User, cx)
    }

    /// A tab for `terminal`, not yet in the dock.
    pub(super) fn terminal_panel(
        &mut self,
        terminal: Entity<Terminal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalPanel> {
        let panel = cx.new(|cx| TerminalPanel::new(terminal, window, cx));
        self.watch_terminal(&panel, window, cx);
        panel
    }

    pub(super) fn watch_terminal(
        &mut self,
        panel: &Entity<TerminalPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.watch_panel(panel, cx);
        let id = PanelId::from(panel.entity_id());
        cx.subscribe_in(panel, window, move |this, _, asks, window, cx| match asks {
            TerminalAsks::Close => this.close_panel(id, window, cx),
        })
        .detach();
    }

    /// Gives a tab to every terminal of this project that has none: they
    /// kept running while another project was on show, and the saved layout
    /// may not have them.
    pub(super) fn adopt_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for terminal in list::of(&self.root, cx) {
            let shown = self.find_tab(cx, |panel: &TerminalPanel| *panel.terminal() == terminal);
            if shown.is_some() {
                continue;
            }
            let before = self.active_panel;
            let pane = self.active_pane(cx).map(|pane| pane.node);
            let panel = self.terminal_panel(terminal, window, cx);
            self.add_panel(std::sync::Arc::new(panel), pane, window, cx);
            if let Some(before) = before {
                self.select(before, window, cx);
            }
        }
    }
}
