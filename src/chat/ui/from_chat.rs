//! A message the agent of another chat wrote. To the agent that gets it, it
//! comes in like one of the user's, so its first line says whose it is. The
//! conversation shows it as a card of its own: the user didn't write it.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, FontWeight, Role, SharedString, TestSupportExt as _, Window, div,
};

use crate::chat::store::HarnessKind;
use crate::chat::ui::brand::Harness;
use crate::chat::ui::transcript::agent_reply;
use crate::ui::tokens;
use crate::ui::{color, copy_button, radius, size, space, text};

const FROM: &str = "(From ";
const CHAT: &str = " in the chat \u{201c}";
const PROJECT: &str = "\u{201d} of the project \u{201c}";
const LINK: &str = "\u{201d}, openae://chat/";
const RULE: &str =
    ". An agent wrote this, not the user. It reads your answer here, so just reply.)";
/// How it was said before chats had links.
const BEFORE: &str = "(From the agent in the chat \u{201c}";

/// Who wrote a message that isn't the user's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sender {
    pub agent: Option<HarnessKind>,
    /// What its chat is called.
    pub title: String,
    /// The project that chat is in, when it is another one.
    pub project: Option<String>,
    /// The chat's openAE conversation.
    pub conversation: Option<String>,
}

/// `message` as the agent of another chat gets it.
pub fn signed(sender: &Sender, message: &str) -> String {
    let plain = |name: &str| {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        name.replace(['\u{201c}', '\u{201d}'], "'")
    };
    let agent = sender.agent.map_or("an agent", HarnessKind::label);
    let project = sender
        .project
        .as_ref()
        .map(|project| format!("{PROJECT}{}", plain(project)))
        .unwrap_or_default();
    let conversation = sender.conversation.as_deref().unwrap_or_default();
    format!(
        "{FROM}{agent}{CHAT}{}{project}{LINK}{conversation}{RULE}\n\n{message}",
        plain(&sender.title)
    )
}

/// Who wrote `text` and what, when another chat's agent did. Words that read
/// any other way than openAE writes them are the user's.
pub fn from_chat(text: &str) -> Option<(Sender, &str)> {
    let (first, message) = text.split_once("\n\n")?;
    if let Some(title) = first
        .strip_prefix(BEFORE)
        .and_then(|rest| rest.strip_suffix("\u{201d})"))
    {
        let sender = Sender {
            title: title.to_owned(),
            ..Sender::default()
        };
        return Some((sender, message));
    }
    let (named, conversation) = first
        .strip_prefix(FROM)?
        .strip_suffix(RULE)?
        .rsplit_once(LINK)?;
    let (agent, chat) = named.split_once(CHAT)?;
    let (title, project) = match chat.rsplit_once(PROJECT) {
        Some((title, project)) => (title, Some(project.to_owned())),
        None => (chat, None),
    };
    let sender = Sender {
        agent: HarnessKind::ALL
            .into_iter()
            .find(|kind| kind.label() == agent),
        title: title.to_owned(),
        project,
        conversation: Some(conversation.to_owned()).filter(|id| !id.is_empty()),
    };
    Some((sender, message))
}

/// Past this much a message is folded, as agents write long ones.
const LINES: usize = 12;
const LETTERS: usize = 900;

/// How much of `message` shows while it is folded. `None` when all of it
/// does.
fn folded(message: &str) -> Option<String> {
    let mut start: String = message.lines().take(LINES).collect::<Vec<_>>().join("\n");
    if let Some((end, _)) = start.char_indices().nth(LETTERS) {
        start.truncate(end);
        // Not in the middle of a word.
        if let Some(space) = start.rfind(char::is_whitespace) {
            start.truncate(space);
        }
    }
    let start = start.trim_end();
    if start.len() >= message.trim_end().len() {
        return None;
    }
    // Code that is cut off is closed, or what follows would be code too.
    let fences = start
        .lines()
        .filter(|line| line.trim_start().starts_with("```"));
    let close = if fences.count() % 2 == 1 {
        "\n```"
    } else {
        " \u{2026}"
    };
    Some(format!("{start}{close}"))
}

/// Opens the chat a card comes from.
pub type OnOpenChat = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// The card: which agent it is from and out of which chat, over its words.
/// It is as wide as the conversation, unlike the user's own messages on the
/// right and the replies that have no card.
pub fn from_chat_card(
    id: SharedString,
    sender: &Sender,
    message: &str,
    open: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_open: &OnOpenChat,
    follow: impl Fn(&str, &mut App) + Send + Sync + 'static,
) -> AnyElement {
    let agent = sender.agent.map_or("Another agent", HarnessKind::label);
    let mark = match sender.agent {
        Some(kind) => Harness::from(kind).logo(size::icon()).into_any_element(),
        None => Icon::new(IconName::Bot)
            .size(size::icon())
            .text_color(color::text_secondary())
            .into_any_element(),
    };
    let title = SharedString::from(sender.title.clone());
    let name = div().min_w_0().truncate().child(title.clone());
    let name = match sender.conversation.clone() {
        Some(conversation) => {
            let on_open = on_open.clone();
            name.id(SharedString::from(format!("{id}-chat")))
                .test_support()
                .role(Role::Link)
                .aria_label(format!("Open the chat {title}"))
                .cursor_pointer()
                .text_color(color::link())
                .underline()
                .tooltip(|window, cx| Tooltip::new("Open that chat").build(window, cx))
                .on_click(move |_, window, cx| on_open(&conversation, window, cx))
                .into_any_element()
        }
        None => name.text_color(color::text_secondary()).into_any_element(),
    };
    let short = folded(message);
    let shown = short.as_deref().filter(|_| !open).unwrap_or(message);
    let whole = message.to_owned();
    let head = h_flex()
        .w_full()
        .min_w_0()
        .h(size::control_lg())
        .pl(space::s3())
        .pr(space::s2())
        .gap(space::s2())
        .items_center()
        .bg(color::block_surface_header())
        .border_b_1()
        .border_color(color::border_subtle())
        .text_size(text::sm())
        .child(div().flex_shrink_0().child(mark))
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(agent),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(color::text_tertiary())
                .child("wrote from"),
        )
        .child(name)
        .children(sender.project.clone().map(|project| {
            div()
                .flex_shrink_0()
                .max_w(tokens::chat::TOOL_NAME)
                .truncate()
                .text_color(color::text_tertiary())
                .child(format!("in {project}"))
        }))
        .child(div().flex_1())
        .child(copy_button(
            SharedString::from(format!("{id}-copy")),
            "Copy message",
            move |_| whole.clone(),
        ));
    let more = short.is_some().then(|| {
        let words = if open { "Show less" } else { "Show all" };
        div()
            .id(SharedString::from(format!("{id}-more")))
            .test_support()
            .role(Role::Button)
            .aria_label(words)
            .aria_expanded(open)
            .pt(space::s2())
            .cursor_pointer()
            .text_size(text::sm())
            .text_color(color::text_secondary())
            .hover(|more| more.text_color(color::text()))
            .on_click(on_toggle)
            .child(words)
    });
    v_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(radius::LG)
        .border_1()
        .border_color(color::border_subtle())
        .bg(color::block_surface())
        .child(head)
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .px(space::s3())
                .py(space::s3())
                .child(agent_reply(
                    SharedString::from(format!("{id}-words-{open}")),
                    shown,
                    follow,
                ))
                .children(more),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signed_message_is_told_from_the_users_own() {
        let sender = Sender {
            agent: Some(HarnessKind::Codex),
            title: "Fix \u{201c}login\u{201d}, again".to_owned(),
            project: Some("web site".to_owned()),
            conversation: Some("conv-1f-2".to_owned()),
        };
        let text = signed(&sender, "Look at this.\n\nAnd that.");
        let (read, message) = from_chat(&text).expect("signed");
        assert_eq!(message, "Look at this.\n\nAnd that.");
        assert_eq!(read.title, "Fix 'login', again");
        assert_eq!(
            Sender {
                title: sender.title.clone(),
                ..read
            },
            sender
        );

        let before = "(From the agent in the chat \u{201c}Old\u{201d})\n\nHello";
        let (read, message) = from_chat(before).expect("signed before");
        assert_eq!((read.title.as_str(), message), ("Old", "Hello"));
        for own in ["Hello", "(From me)\n\nHello", "(From Codex\n\nin the chat"] {
            assert_eq!(from_chat(own), None, "{own}");
        }
    }

    #[test]
    fn a_long_message_is_folded_with_its_code_closed() {
        assert_eq!(folded("Short."), None);
        let code = format!("Run:\n```\n{}```\nDone.", "cargo test\n".repeat(30));
        assert!(folded(&code).expect("long").ends_with("cargo test\n```"));
        assert!(
            folded(&"word ".repeat(400))
                .expect("long")
                .ends_with('\u{2026}')
        );
    }
}
