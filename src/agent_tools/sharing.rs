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
    /// Whose it is, said to the agent of `conversation`.
    pub(super) fn whose(&self, conversation: &str) -> &'static str {
        match self {
            Self::User => "the user's",
            Self::Agent {
                conversation: owner,
                ..
            } if owner == conversation => "yours",
            Self::Agent { .. } => "opened by another chat",
        }
    }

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

/// The chats whose agents may use a tab because the user sent it to them.
#[derive(Debug, Clone, Default)]
pub(crate) struct Given(Vec<(String, SharedString)>);

impl Given {
    /// Adds the agent of `conversation`, called `chat`.
    pub(crate) fn to(&mut self, conversation: &str, chat: &SharedString) {
        self.0.retain(|(given, _)| given != conversation);
        self.0.push((conversation.to_owned(), chat.clone()));
    }

    pub(crate) fn has(&self, conversation: &str) -> bool {
        self.0.iter().any(|(given, _)| given == conversation)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Takes it back from all of them.
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    /// Whether the agent of `conversation` has it under another name than
    /// `chat`: a chat gets its name after its first message.
    pub(super) fn outdated(&self, conversation: &str, chat: &SharedString) -> bool {
        self.0
            .iter()
            .any(|(given, name)| given == conversation && name != chat)
    }

    /// The chats by name, such as `\u{201c}Fix login\u{201d} and \u{201c}Docs\u{201d}`.
    fn chats(&self) -> String {
        let names: Vec<_> = self
            .0
            .iter()
            .map(|(_, chat)| match chat.as_ref() {
                "" | "New chat" => "a new chat".to_owned(),
                chat => format!("\u{201c}{chat}\u{201d}"),
            })
            .collect();
        match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => names.concat(),
        }
    }
}

/// A line above a tab's content that says an agent works in it. `shared` is
/// the user's word on this tab alone, and `what` it is.
pub(crate) fn sharing_line(
    owner: &Owner,
    shared: Option<bool>,
    given: &Given,
    what: &str,
    stop: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let words: SharedString = match owner {
        Owner::Agent { chat, .. } if given.is_empty() => {
            format!("Opened by the agent in \u{201c}{chat}\u{201d}. It can read this.").into()
        }
        Owner::Agent { chat, .. } => format!(
            "Opened by the agent in \u{201c}{chat}\u{201d}. You also gave it to {}.",
            given.chats()
        )
        .into(),
        Owner::User if shared == Some(true) => what.to_owned().into(),
        Owner::User if !given.is_empty() => {
            format!("You gave this to the agent in {}.", given.chats()).into()
        }
        Owner::User => return None,
    };
    let yours = *owner == Owner::User || !given.is_empty();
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
