//! Who opened a terminal or a page, and whether agents may use it.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, SharedString, Window, div};

use crate::ui::{Button, color, size, space, text};

/// Who opened a terminal or a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The user.
    User,
    /// The agent of a chat.
    Agent {
        /// The openAE conversation it works in.
        conversation: String,
        /// What the chat was called then.
        chat: SharedString,
    },
}

impl Owner {
    /// Whether the agent of `conversation` may use what this one opened: its
    /// own always, the user's when they share it, another chat's never.
    pub(crate) fn lets_in(&self, conversation: &str, shared: bool) -> bool {
        match self {
            Self::Agent {
                conversation: owner,
                ..
            } => owner == conversation,
            Self::User => shared,
        }
    }
}

/// A line above a tab's content that says an agent works in it. `shared` is
/// the user's word on this tab alone, and `what` it is.
pub(crate) fn sharing_line(
    owner: &Owner,
    shared: Option<bool>,
    what: &str,
    stop: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let words: SharedString = match owner {
        Owner::Agent { chat, .. } => {
            format!("Opened by the agent in \u{201c}{chat}\u{201d}. It can read this.").into()
        }
        Owner::User if shared == Some(true) => what.to_owned().into(),
        Owner::User => return None,
    };
    let yours = *owner == Owner::User;
    Some(
        h_flex()
            .flex_shrink_0()
            .gap(space::s2())
            .px(space::s3())
            .py(space::s1())
            .border_b_1()
            .border_color(color::border_subtle())
            .text_size(text::sm())
            .text_color(color::text_secondary())
            .child(Icon::new(IconName::Bot).size(size::icon_sm()))
            .child(div().flex_1().min_w_0().truncate().child(words))
            .children(yours.then(|| {
                Button::new("stop-sharing")
                    .label("Stop sharing")
                    .xsmall()
                    .ghost()
                    .on_click(stop)
            }))
            .into_any_element(),
    )
}
