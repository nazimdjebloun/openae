//! Browser tabs. A page outlives its tab when the window moves to another
//! project, and gets one again when it comes back.

use browser::Url;
use gpui_kit::component::dock::PanelId;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window};

use super::Workspace;
use crate::agent_tools::Owner;
use crate::browser::{BrowserAsks, BrowserPanel, WebPage, list};

impl Workspace {
    /// Opens an empty browser tab.
    pub(super) fn new_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_id.is_none() || self.missing.is_some() {
            return;
        }
        let page = self.start_page(None, cx);
        let panel = self.page_panel(page, window, cx);
        self.open_tab(panel, window, cx);
    }

    pub(super) fn start_page(&self, address: Option<Url>, cx: &mut App) -> Entity<WebPage> {
        list::open(self.root.clone(), address, Owner::User, cx)
    }

    /// A tab for `page`, not yet in the dock.
    pub(super) fn page_panel(
        &mut self,
        page: Entity<WebPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserPanel> {
        let panel = cx.new(|cx| BrowserPanel::new(page, window, cx));
        self.watch_page(&panel, window, cx);
        panel
    }

    pub(super) fn watch_page(
        &mut self,
        panel: &Entity<BrowserPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.watch_panel(panel, cx);
        let id = PanelId::from(panel.entity_id());
        cx.subscribe_in(panel, window, move |this, _, asks, window, cx| match asks {
            BrowserAsks::Close => this.close_panel(id, window, cx),
            BrowserAsks::Open(page) => {
                let agents = *page.read(cx).owner() != Owner::User;
                if agents {
                    this.adopt_pages(window, cx);
                } else {
                    let panel = this.page_panel(page.clone(), window, cx);
                    this.open_tab(panel, window, cx);
                }
            }
        })
        .detach();
    }

    /// Gives a tab to every page of this project that has none, without
    /// turning to it: they stayed open while another project was on show, or
    /// an agent opened them.
    pub(super) fn adopt_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for page in list::of(&self.root, cx) {
            let shown = self.find_tab(cx, |panel: &BrowserPanel| *panel.page() == page);
            if shown.is_some() {
                continue;
            }
            let before = self.active_panel;
            let pane = self.active_pane(cx).map(|pane| pane.node);
            let panel = self.page_panel(page, window, cx);
            self.add_panel(std::sync::Arc::new(panel), pane, window, cx);
            if let Some(before) = before {
                self.select(before, window, cx);
            }
        }
    }
}
