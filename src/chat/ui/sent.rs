//! The files, open tabs and other chats sent along with a message. They travel to the
//! agent as lists under the message's words; the conversation shows them as
//! what they are.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, Window};

use crate::agent_tools::chat_at;
use crate::chat::store::HarnessKind;
use crate::chat::ui::composer::{
    Attachment, AttachmentKind, OnOpen, OnRemove, Removal, attachment_card,
};
use crate::chat::ui::from_chat::{OnOpenChat, from_chat};
use crate::ui::pictures::{Picture, is_picture, previews};
use crate::ui::space;

/// The line over the list of files.
const HEADER: &str = "Attached files:\n";
/// The line over the list of tabs.
const TABS: &str = "Open tabs you can use now, with openAE's terminal_ and browser_ tools:\n";
/// The line over the list of chats.
const CHATS: &str = "Other chats you can look at, read and write to now, with openAE's \
    chat_look, conversation_read and chat_send tools:\n";

/// The text of a message whose own words are `words`, with the lines of the
/// files, tabs and chats sent along.
pub fn with_lists(words: &str, files: &[&str], tabs: &[&str], chats: &[&str]) -> String {
    let list = |header: &str, lines: &[&str]| {
        (!lines.is_empty()).then(|| format!("{header}{}", lines.join("\n")))
    };
    let words = (!words.is_empty()).then(|| words.to_owned());
    [
        words,
        list(HEADER, files),
        list(TABS, tabs),
        list(CHATS, chats),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n\n")
}

/// The line that names an open tab: what the agent's tools know it by, and
/// what it is.
pub fn tab_line(handle: &str, kind: AttachmentKind, name: &str) -> String {
    let name: String = name.chars().filter(|letter| !letter.is_control()).collect();
    format!("- {handle} ({}, {name})", kind.label())
}

/// The line that names another chat: its link, whose it is and what it is
/// called. `project` is the one it is in, when that is another.
pub fn chat_line(
    link: &str,
    kind: HarnessKind,
    project: Option<&str>,
    title: &str,
    one_message: bool,
) -> String {
    let one = if one_message { ONE } else { "" };
    let place = project
        .map(|project| format!(" in {}", project.replace(',', " ")))
        .unwrap_or_default();
    let title: String = title
        .chars()
        .filter(|letter| !letter.is_control())
        .collect();
    format!("- {link} ({one}{} chat{place}, {title})", kind.label())
}

/// In front of what a chat is, when one message of it is meant.
const ONE: &str = "one message of a ";

/// What a linked chat's chip says under its title.
pub fn chat_detail(project: Option<&str>, one_message: bool) -> SharedString {
    let what = if one_message {
        "Message in a chat"
    } else {
        "Chat"
    };
    match project {
        Some(project) => format!("{what} in {project}").into(),
        None => what.into(),
    }
}

/// One line of the list of chats, as [`chat_line`] writes it.
fn chat(line: &str) -> Option<Attachment> {
    let (link, about) = line
        .strip_prefix("- ")?
        .strip_suffix(')')?
        .split_once(" (")?;
    chat_at(link)?;
    let (what, title) = about.split_once(", ")?;
    let one_message = what.starts_with(ONE);
    let (agent, place) = what.strip_prefix(ONE).unwrap_or(what).split_once(" chat")?;
    let kind = HarnessKind::ALL
        .into_iter()
        .find(|kind| kind.label() == agent)?;
    Some(Attachment {
        path: PathBuf::from(link),
        name: title.to_owned().into(),
        detail: chat_detail(place.strip_prefix(" in "), one_message),
        kind: AttachmentKind::Chat(kind),
    })
}

/// The conversations linked in a message.
pub fn linked_chats(message: &str) -> Vec<String> {
    if !message.contains(CHATS) {
        return Vec::new();
    }
    let (_, sent) = split_files(message);
    sent.iter()
        .filter(|sent| matches!(sent.kind, AttachmentKind::Chat(_)))
        .filter_map(|sent| Some(chat_at(&sent.path.to_string_lossy())?.0))
        .collect()
}

/// What a message is called where there is room for one line: its first one
/// with words, without whose it is, or else the names of what was sent.
pub fn headline(message: &str) -> String {
    let own = from_chat(message).map_or(message, |(_, own)| own);
    let (words, sent) = split_files(own);
    let line = words.lines().map(str::trim).find(|line| !line.is_empty());
    match line {
        Some(line) => line.to_owned(),
        None => {
            let names: Vec<&str> = sent.iter().map(|sent| sent.name.as_ref()).collect();
            names.join(", ")
        }
    }
}

/// The list under `header` at the end of `text`, and what is before it.
fn split_list<'a>(text: &'a str, header: &str) -> Option<(&'a str, &'a str)> {
    if let Some(list) = text.strip_prefix(header) {
        return Some(("", list));
    }
    let at = text.rfind(&format!("\n\n{header}"))?;
    Some((&text[..at], &text[at + 2 + header.len()..]))
}

/// A message's own words, and the files, tabs and chats listed under them. A
/// list that reads any other way than openAE writes it stays part of the
/// words.
pub fn split_files(text: &str) -> (&str, Vec<Attachment>) {
    let (text, chats) = listed(text, CHATS, chat);
    let (text, tabs) = listed(text, TABS, tab);
    let (words, mut all) = listed_files(text);
    all.extend(tabs);
    all.extend(chats);
    (words, all)
}

/// What is listed under `header`, and the text before it.
fn listed<'a>(
    text: &'a str,
    header: &str,
    read: impl Fn(&str) -> Option<Attachment>,
) -> (&'a str, Vec<Attachment>) {
    let found = split_list(text, header).and_then(|(rest, list)| {
        let all = list
            .trim_end()
            .lines()
            .map(&read)
            .collect::<Option<Vec<_>>>()?;
        (!all.is_empty()).then_some((rest, all))
    });
    found.unwrap_or((text, Vec::new()))
}

/// One line of the list of tabs, as [`tab_line`] writes it.
fn tab(line: &str) -> Option<Attachment> {
    let (handle, about) = line
        .strip_prefix("- ")?
        .strip_suffix(')')?
        .split_once(" (")?;
    let (kind, name) = about.split_once(", ")?;
    let kind = [AttachmentKind::Terminal, AttachmentKind::Page]
        .into_iter()
        .find(|tab| tab.label() == kind)?;
    Some(Attachment {
        path: PathBuf::from(handle),
        name: name.to_owned().into(),
        detail: kind.label().into(),
        kind,
    })
}

fn listed_files(text: &str) -> (&str, Vec<Attachment>) {
    let Some((words, list)) = split_list(text, HEADER) else {
        return (text, Vec::new());
    };
    let mut files = Vec::new();
    for line in list.trim_end().lines() {
        // What is inside a folder; its own line has the count.
        if line.starts_with("  - ") && !files.is_empty() {
            continue;
        }
        let Some(file) = line.strip_prefix("- ").and_then(file) else {
            return (text, Vec::new());
        };
        files.push(file);
    }
    if files.is_empty() {
        return (text, Vec::new());
    }
    (words, files)
}

/// One line of the list: `PATH (Image, 44kb)`, `PATH (folder, 12 files
/// total)` or the path alone.
fn file(line: &str) -> Option<Attachment> {
    let about = line
        .strip_suffix(')')
        .and_then(|line| line.rsplit_once(" ("))
        .and_then(|(path, about)| Some((path, about.split_once(", ")?)));
    let (path, kind, detail) = match about {
        Some((path, ("folder", inside))) => (
            path,
            Some(AttachmentKind::Folder),
            inside.trim_end_matches(" total"),
        ),
        Some((path, (_, size))) => (path, None, size),
        None => (line, None, ""),
    };
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some(Attachment {
        kind: kind.unwrap_or_else(|| AttachmentKind::from_name(&path)),
        name: name.into(),
        detail: detail.to_owned().into(),
        path,
    })
}

/// The pictures among a message's files, in order.
pub fn pictures(files: &[Attachment]) -> Vec<Picture> {
    files
        .iter()
        .filter(|file| file.kind == AttachmentKind::Image && is_picture(&file.path))
        .map(|file| Picture::new(file.path.clone()))
        .collect()
}

/// Takes a linked chat back from the agent it was sent to.
pub type OnUnlink = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// What the chips of linked chats need.
#[derive(Clone)]
pub struct ChatChips {
    /// The conversations the agent may still see.
    pub shared: Rc<HashSet<String>>,
    /// What they are called now, where that is known.
    pub names: Rc<HashMap<String, String>>,
    /// Opens one.
    pub on_open: OnOpenChat,
    pub on_unlink: OnUnlink,
}

impl ChatChips {
    /// For where there is nothing behind them.
    pub fn none() -> Self {
        Self {
            shared: Rc::default(),
            names: Rc::default(),
            on_open: Rc::new(|_, _, _| {}),
            on_unlink: Rc::new(|_, _, _| {}),
        }
    }

    /// The chip of a chat that was sent: a click opens it, and while it is
    /// shared the strip on the right stops that.
    fn card(&self, at: usize, sent: &Attachment) -> Option<AnyElement> {
        let (chat, _) = chat_at(&sent.path.to_string_lossy())?;
        let shared = self.shared.contains(&chat);
        let open = self.on_open.clone();
        let unlink = self.on_unlink.clone();
        let (named, opened) = (chat.clone(), chat.clone());
        let on_open: OnOpen = Rc::new(move |window, cx| open(&opened, window, cx));
        let on_remove: OnRemove = Rc::new(move |_, _, window, cx| unlink(&chat, window, cx));
        let removal = shared.then_some(Removal {
            at,
            words: "Stop sharing",
            icon: IconName::Link2Off,
            on_remove: &on_remove,
        });
        let mut sent = sent.clone();
        if let Some(name) = self.names.get(&named) {
            sent.name = name.clone().into();
        }
        if !shared {
            sent.detail = "No longer shared".into();
        }
        Some(attachment_card(&sent, removal, Some(on_open)).into_any_element())
    }
}

/// The files over a message's bubble: pictures as previews, the rest as
/// chips. `on_open` gets the clicked picture's index among the pictures.
pub fn sent_files(
    id: SharedString,
    files: &[Attachment],
    on_open: impl Fn(usize, &mut Window, &mut App) + 'static,
    chats: &ChatChips,
) -> AnyElement {
    let pictures = pictures(files);
    let others: Vec<_> = files
        .iter()
        .filter(|file| file.kind != AttachmentKind::Image || !is_picture(&file.path))
        .enumerate()
        .map(|(at, file)| {
            chats
                .card(at, file)
                .unwrap_or_else(|| attachment_card(file, None, None).into_any_element())
        })
        .collect();
    v_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .when(!pictures.is_empty(), |list| {
            list.child(previews(id, pictures, on_open).at_end())
        })
        .when(!others.is_empty(), |list| {
            list.child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_end()
                    .gap(space::s2())
                    .children(others),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_tabs_are_split_from_the_words_again() {
        let file = if cfg!(windows) {
            r"C:\a b.rs"
        } else {
            "/a b.rs"
        };
        let file = format!("- {file} (Code, 4kb)");
        let tab = tab_line("t3", AttachmentKind::Terminal, "npm run dev (web)");
        let page = tab_line("p4", AttachmentKind::Page, "localhost:3000");
        let chat = chat_line(
            "openae://chat/conv-1",
            HarnessKind::Codex,
            Some("web, site"),
            "Fix (a), b",
            false,
        );
        let one = chat_line(
            "openae://chat/conv-1#7",
            HarnessKind::Claude,
            None,
            "C",
            true,
        );
        let text = with_lists("Look at\n\nthis", &[&file], &[&tab, &page], &[&chat, &one]);
        let (words, sent) = split_files(&text);
        assert_eq!(words, "Look at\n\nthis");
        let names: Vec<_> = sent.iter().map(|sent| sent.name.as_ref()).collect();
        assert_eq!(
            names,
            [
                "a b.rs",
                "npm run dev (web)",
                "localhost:3000",
                "Fix (a), b",
                "C"
            ]
        );
        assert_eq!(sent[3].kind, AttachmentKind::Chat(HarnessKind::Codex));
        assert_eq!(sent[3].detail.as_ref(), "Chat in web  site");
        assert_eq!(sent[4].detail.as_ref(), "Message in a chat");
        assert_eq!(sent[2].kind, AttachmentKind::Page);

        let alone = with_lists("", &[], &[&tab], &[]);
        assert_eq!(split_files(&alone).0, "");
        assert_eq!(split_files(&alone).1.len(), 1);
        // Words that only look like one stay words.
        let other = format!("Hello\n\n{TABS}- whatever");
        assert_eq!(split_files(&other).0, other);
    }
}
