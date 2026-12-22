//! Chat tabs: one per openAE conversation, turned to when already open. A chat
//! tab is only an observer — closing it never touches the conversation or the
//! provider session, and the session list reopens it.

use gpui_kit::Window;
use gpui_kit::prelude::*;

use crate::chat::ChatPanel;

use super::Workspace;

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
        self.open_tab(panel, window, cx);
    }

    /// Starts a new chat conversation in this project.
    pub(super) fn new_chat(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.chats.update(cx, |store, cx| {
            store.ensure_connected(cx);
            store.new_chat(cx);
        });
    }
}
