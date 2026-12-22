//! The agent sidebar beside a chat, both real, over the sample threads.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, Subscription, Window, px};

use crate::chat::panel::ChatPanel;
use crate::chat::sessions::SessionList;
use crate::chat::store::samples::OPENING;
use crate::chat::store::{ChatEvent, ChatStore};
use crate::ui::{color, radius, space};

/// The sidebar's width in the app, and the height the samples get.
const SIDEBAR: f32 = 280.;
const HEIGHT: f32 = 720.;

pub(super) struct Agents {
    list: Entity<SessionList>,
    /// The thread picked in the list.
    chat: Entity<ChatPanel>,
    _opened: Subscription,
}

impl Agents {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.new(ChatStore::sample);
        let list = cx.new(|cx| SessionList::new(store.clone(), window, cx));
        let opened = cx.subscribe_in(&store, window, |this, store, event, window, cx| {
            if let ChatEvent::Opened {
                conversation_id,
                title,
            } = event
                && this.chat.read(cx).conversation_id() != conversation_id
            {
                this.chat = chat(store, conversation_id, title, window, cx);
                cx.notify();
            }
        });
        let title = store
            .read(cx)
            .live(OPENING)
            .map(|live| live.title.clone())
            .unwrap_or_default();
        let chat = chat(&store, OPENING, &title, window, cx);
        Self {
            list,
            chat,
            _opened: opened,
        }
    }
}

fn chat(
    store: &Entity<ChatStore>,
    id: &str,
    title: &str,
    window: &mut Window,
    cx: &mut Context<Agents>,
) -> Entity<ChatPanel> {
    cx.new(|cx| {
        ChatPanel::new(
            store.clone(),
            id.to_owned(),
            title.to_owned().into(),
            window,
            cx,
        )
    })
}

fn frame() -> Div {
    v_flex()
        .h_full()
        .rounded(radius::LG)
        .border_1()
        .border_color(color::border_subtle())
        .bg(color::panel())
        .overflow_hidden()
}

impl Render for Agents {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let live = h_flex()
            .w_full()
            .h(px(HEIGHT))
            .gap(space::s3())
            .child(
                frame()
                    .w(px(SIDEBAR))
                    .flex_shrink_0()
                    .child(self.list.clone()),
            )
            .child(frame().flex_1().min_w_0().child(self.chat.clone()));
        super::exhibit("Sidebar and chat", live)
    }
}
