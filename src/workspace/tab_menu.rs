//! The menu of a tab: giving what it shows to an agent, and closing it.

use gpui_kit::assets::IconName;
use gpui_kit::component::dock::PanelId;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClipboardItem, DismissEvent, Entity, Focusable as _, Pixels, Point, SharedString,
    Subscription, Window,
};

use super::Workspace;
use crate::agent_tools::TabLink;
use crate::browser::BrowserPanel;
use crate::chat::ChatPanel;
use crate::chat::store::Standing;
use crate::tab::{self, TabKind};
use crate::terminals::TerminalPanel;
use crate::ui::ActionMenu;

/// How many letters of a chat's name the menu shows.
const LONGEST: usize = 28;

/// The open menu, where it is, and what drops it.
pub(super) struct TabMenu {
    pub(super) at: Point<Pixels>,
    pub(super) menu: Entity<ActionMenu>,
    _closed: Subscription,
}

impl Workspace {
    /// Opens the menu of `panel`'s tab at `at`.
    pub(super) fn open_tab_menu(
        &mut self,
        panel: PanelId,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = self.tab_link(panel, cx);
        let chat = self.chat_to_add_to(panel, cx);
        let file_path = self
            .panel(panel, cx)
            .and_then(|view| match tab::kind_of(&view, cx)? {
                TabKind::File(id) | TabKind::Diff(id, _) => self.document_path(id, cx),
                TabKind::History => None,
            });
        let (has_others, has_right) = self
            .panes(cx)
            .into_iter()
            .find(|pane| pane.panels.contains(&panel))
            .map_or((false, false), |pane| {
                let at = pane.panels.iter().position(|item| *item == panel);
                (
                    pane.panels.len() > 1,
                    at.is_some_and(|at| at + 1 < pane.panels.len()),
                )
            });
        let has_file = file_path.is_some();
        let this = cx.weak_entity();
        let menu = cx.new(|cx| {
            let mut menu = ActionMenu::new(cx);
            if let Some(link) = link {
                if let Some((chat, words)) = chat {
                    let (this, link) = (this.clone(), link.clone());
                    menu = menu.action(IconName::MessageSquarePlus, words, move |window, cx| {
                        this.update(cx, |this, cx| {
                            this.add_to_chat(chat, link.clone(), window, cx)
                        })
                        .ok();
                    });
                }
                menu = menu
                    .action(IconName::Link, "Copy link for agent", move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(link.to_string()));
                    })
                    .rule();
            }
            if let Some(path) = file_path {
                let copied = path.display().to_string();
                menu = menu.action(IconName::Copy, "Copy path", move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                });
                let this = this.clone();
                menu = menu.action(
                    IconName::FolderOpen,
                    "Reveal in explorer",
                    move |window, cx| {
                        this.update(cx, |this, cx| this.reveal(&path, window, cx))
                            .ok();
                    },
                );
            }
            if has_file {
                menu = menu.rule();
            }
            if has_others || has_right {
                if has_others {
                    let this = this.clone();
                    menu = menu.action(IconName::X, "Close other tabs", move |window, cx| {
                        this.update(cx, |this, cx| {
                            this.close_other_tabs(panel, window, cx);
                        })
                        .ok();
                    });
                }
                if has_right {
                    let this = this.clone();
                    menu =
                        menu.action(IconName::X, "Close tabs to the right", move |window, cx| {
                            this.update(cx, |this, cx| {
                                this.close_tabs_to_right(panel, window, cx);
                            })
                            .ok();
                        });
                }
                menu = menu.rule();
            }
            menu.action(IconName::X, "Close", move |window, cx| {
                this.update(cx, |this, cx| this.close_panel(panel, window, cx))
                    .ok();
            })
        });
        menu.focus_handle(cx).focus(window, cx);
        let closed = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.tab_menu = None;
            this.focus_active(window, cx);
            cx.notify();
        });
        self.tab_menu = Some(TabMenu {
            at,
            menu,
            _closed: closed,
        });
        cx.notify();
    }

    /// What names the terminal, page, file or chat `panel` shows. A chat nothing
    /// was sent in has nothing to see.
    fn tab_link(&self, panel: PanelId, cx: &App) -> Option<TabLink> {
        let view = self.panel(panel, cx)?;
        if let Some(panel) = view.as_any().downcast_ref::<Entity<TerminalPanel>>() {
            let id = panel.read(cx).terminal().read(cx).id().clone();
            return Some(TabLink::Terminal(id));
        }
        if let Some(panel) = view.as_any().downcast_ref::<Entity<BrowserPanel>>() {
            let id = panel.read(cx).page().read(cx).id().clone();
            return Some(TabLink::Page(id));
        }
        if let Some(panel) = view.as_any().downcast_ref::<Entity<ChatPanel>>() {
            let conversation = panel.read(cx).conversation_id().to_owned();
            let started = self.chats.read(cx).standing(&conversation, cx) == Standing::Started;
            return started.then_some(TabLink::Chat {
                conversation,
                message: None,
            });
        }
        match tab::kind_of(&view, cx)? {
            TabKind::File(id) | TabKind::Diff(id, _) => {
                self.document_path(id, cx).map(TabLink::File)
            }
            TabKind::History => None,
        }
    }

    /// The tab `link` names. Files are not looked for: one can have several.
    pub(super) fn linked_tab(&self, link: &TabLink, cx: &App) -> Option<PanelId> {
        match link {
            TabLink::Terminal(id) => self.find_tab(cx, |panel: &TerminalPanel| {
                panel.terminal().read(cx).id() == id
            }),
            TabLink::Page(id) => {
                self.find_tab(cx, |panel: &BrowserPanel| panel.page().read(cx).id() == id)
            }
            TabLink::File(_) | TabLink::Chat { .. } => None,
        }
    }

    /// The chat the user was last in, or one that is on show, and the words
    /// for adding `what` to it, which it isn't itself. They name it when there
    /// are others.
    fn chat_to_add_to(&self, what: PanelId, cx: &App) -> Option<(PanelId, SharedString)> {
        let is_chat = |panel: &PanelId| *panel != what && self.chat_panel(*panel, cx).is_some();
        let panes = self.panes(cx);
        let chats: Vec<PanelId> = panes
            .iter()
            .flat_map(|pane| pane.panels.iter().copied())
            .filter(is_chat)
            .collect();
        let last = self.last_chat.filter(|chat| chats.contains(chat));
        let shown = || {
            panes
                .iter()
                .filter_map(|pane| pane.displayed())
                .find(is_chat)
        };
        let chat = last.or_else(shown).or_else(|| chats.first().copied())?;
        let words = if chats.len() > 1 || self.chat_panel(what, cx).is_some() {
            let (label, ..) = tab::face(&self.panel(chat, cx)?, cx);
            let mut name: String = label.chars().take(LONGEST).collect();
            if name.len() < label.len() {
                name = format!("{}\u{2026}", name.trim_end());
            }
            format!("Add to \u{201c}{name}\u{201d}").into()
        } else {
            "Add to chat".into()
        };
        Some((chat, words))
    }

    fn chat_panel(&self, panel: PanelId, cx: &App) -> Option<Entity<ChatPanel>> {
        let panel = self.panel(panel, cx)?;
        panel.as_any().downcast_ref::<Entity<ChatPanel>>().cloned()
    }

    /// Puts what `link` names in the message being written in `chat`, and
    /// turns to it.
    fn add_to_chat(
        &mut self,
        chat: PanelId,
        link: TabLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.chat_panel(chat, cx) else {
            return;
        };
        self.activate(chat, window, cx);
        panel.update(cx, |panel, cx| panel.add_links(vec![link], window, cx));
    }
}
