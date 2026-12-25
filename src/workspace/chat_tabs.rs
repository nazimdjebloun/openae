//! Chat tabs: one per openAE conversation, turned to when already open. A chat
//! tab is only an observer — closing it never touches the conversation or the
//! provider session, and the session list reopens it. The one exception is a
//! chat nothing was written in, which goes with its tab. The other way round,
//! a conversation that is put away takes its tab along.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable as _, button::Button};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, Window};

use crate::chat::{ChatPanel, PutAway};

use super::Workspace;

/// Marks the notices that offer to undo putting a chat away, one per chat.
struct PutAwayNotice;

impl Workspace {
    /// Turns to the conversation's chat tab, or opens one. Tab identity is
    /// the stable openAE conversation id, so a provider switch keeps the same
    /// tab.
    pub(super) fn open_chat_tab(
        &mut self,
        conversation_id: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.turn_to(window, cx, |chat: &ChatPanel| {
            chat.conversation_id() == conversation_id
        }) {
            return;
        }
        let panel = self.chat_tab(conversation_id, title, window, cx);
        self.open_tab(panel, window, cx);
    }

    /// A new tab for a conversation.
    pub(super) fn chat_tab(
        &mut self,
        conversation_id: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ChatPanel> {
        let panel = cx.new(|cx| {
            ChatPanel::new(
                self.chats.clone(),
                conversation_id,
                title.into(),
                window,
                cx,
            )
        });
        self.watch_panel(&panel, cx);
        panel
    }

    /// A conversation left the list: closes its tab, and offers to undo it
    /// when something would be missed.
    pub(super) fn chat_put_away(
        &mut self,
        conversation_id: &str,
        how: &PutAway,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reopen = self.close_chat_tab(conversation_id, window, cx);
        // Only the window the user is in says so.
        if !self.turned_to_last(window, cx) {
            return;
        }
        let id = conversation_id.to_owned();
        let chats = self.chats.clone();
        match how {
            PutAway::Gone => {}
            PutAway::Discarded(discarded) => {
                let discarded = discarded.clone();
                let name = discarded.name();
                offer_undo("Draft discarded", name, id, window, cx, move |cx| {
                    let discarded = (*discarded).clone();
                    chats.update(cx, |store, cx| store.put_back(discarded, reopen, cx));
                });
            }
            PutAway::Trashed { title } => {
                let undone = id.clone();
                offer_undo("Moved to Trash", title.clone(), id, window, cx, move |cx| {
                    chats.update(cx, |store, cx| {
                        store.restore_conversation(&undone, reopen, cx);
                    });
                });
            }
        }
    }

    /// Closes the chat's tab, if it has one here. The chat goes on.
    fn close_chat_tab(
        &mut self,
        conversation_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tab = self.find_tab(cx, |chat: &ChatPanel| {
            chat.conversation_id() == conversation_id
        });
        let Some(tab) = tab else {
            return false;
        };
        if let Some(chat) = self
            .panel(tab, cx)
            .and_then(|panel| panel.as_any().downcast_ref::<Entity<ChatPanel>>().cloned())
        {
            chat.update(cx, |chat, _| chat.let_go());
        }
        if self.active_panel == Some(tab) {
            self.close_now(tab, window, cx);
        } else {
            self.remove_panel(tab, window, cx);
            cx.notify();
        }
        true
    }

    /// The chats with a tab in this window.
    pub(super) fn open_chats(&self, cx: &App) -> Vec<String> {
        self.panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .filter_map(|panel| self.panel(panel, cx))
            .filter_map(|panel| {
                let chat = panel.as_any().downcast_ref::<Entity<ChatPanel>>()?;
                Some(chat.read(cx).conversation_id().to_owned())
            })
            .collect()
    }

    /// Removes the empty chats an earlier run left behind without a tab.
    pub(super) fn clear_empty_chats(&mut self, window: &Window, cx: &mut Context<Self>) {
        let here = window.window_handle().window_id();
        let mut open = self.open_chats(cx);
        if let Some(project) = &self.project_id {
            for other in crate::windows::others_on(project, here, cx) {
                if let Some(other) = other.upgrade() {
                    open.extend(other.read(cx).open_chats(cx));
                }
            }
        }
        self.chats
            .update(cx, |store, cx| store.clear_left_empty(&open, cx));
    }

    /// Starts a new chat conversation in this project.
    pub(super) fn new_chat(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.chats.update(cx, |store, cx| store.new_chat(cx));
    }
}

/// Says what happened to the chat `name`, with a button that takes it back.
fn offer_undo(
    what: &'static str,
    name: String,
    conversation_id: String,
    window: &mut Window,
    cx: &mut App,
    undo: impl Fn(&mut App) + 'static,
) {
    let undo = std::rc::Rc::new(undo);
    let key = SharedString::from(conversation_id);
    let notice = Notification::new()
        .title(what)
        .message(name)
        .id1::<PutAwayNotice>(key.clone())
        .action(move |_, _, _| {
            let (undo, key) = (undo.clone(), key.clone());
            Button::new("put-away-undo")
                .label("Undo")
                .ghost()
                .small()
                .on_click(move |_, window, cx| {
                    // Once: a second click would have nothing to undo.
                    window.remove_notification1::<PutAwayNotice>(key.clone(), cx);
                    undo(cx);
                })
        })
        .autohide(true);
    window.push_notification(notice, cx);
}
