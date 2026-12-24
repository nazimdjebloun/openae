//! Links to open tabs, for handing one to an agent. A link only names a tab:
//! what lets an agent use it is the user sending it, as a chip, in a message.

use std::fmt;
use std::path::{Path, PathBuf};

use browser::{Url, address};
use gpui_kit::{App, Entity, SharedString};

use super::{Caller, Owner};
use crate::browser::live::WebPage;
use crate::terminals::Terminal;
use crate::{browser as pages, terminals};

const TERMINAL: &str = "openae://terminal/";
const PAGE: &str = "openae://page/";
const CHAT: &str = "openae://chat/";
/// Before a file's address, in the place of its `file://`.
const FILE: &str = "openae://file";

/// Names a tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TabLink {
    /// A terminal, by its id.
    Terminal(SharedString),
    /// A browser page, by its id.
    Page(SharedString),
    /// A file, which may be open or not.
    File(PathBuf),
    /// A chat, of any project.
    Chat {
        conversation: String,
        /// The one message meant, by its row.
        message: Option<i64>,
    },
}

/// The chat `link` names, and the message of it, also between the angle
/// brackets some put around an address.
pub(crate) fn chat_at(link: &str) -> Option<(String, Option<i64>)> {
    let link = link.trim().trim_start_matches('<').trim_end_matches('>');
    match TabLink::read(link)? {
        TabLink::Chat {
            conversation,
            message,
        } => Some((conversation, message)),
        _ => None,
    }
}

/// The link to the file at the file at `path`.
pub(crate) fn file_address(path: &Path) -> Option<String> {
    let url = Url::from_file_path(path).ok()?;
    Some(format!("{FILE}{}", url.path()))
}

/// The file a link names, never one on another computer.
pub(crate) fn file_at(link: &str) -> Option<PathBuf> {
    let path = link.strip_prefix(FILE)?;
    if !path.starts_with('/') || path.starts_with("//") {
        return None;
    }
    let url = Url::parse(&format!("file://{path}")).ok()?;
    url.to_file_path().ok()
}

impl fmt::Display for TabLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Terminal(id) => write!(f, "{TERMINAL}{id}"),
            Self::Page(id) => write!(f, "{PAGE}{id}"),
            Self::File(path) => match file_address(path) {
                Some(address) => f.write_str(&address),
                None => write!(f, "{}", path.display()),
            },
            Self::Chat {
                conversation,
                message,
            } => {
                write!(f, "{CHAT}{conversation}")?;
                message.map_or(Ok(()), |message| write!(f, "#{message}"))
            }
        }
    }
}

impl TabLink {
    fn read(link: &str) -> Option<Self> {
        let id = |id: &str| {
            let plain = |letter: char| letter.is_ascii_alphanumeric() || letter == '-';
            (!id.is_empty() && id.chars().all(plain)).then(|| SharedString::from(id.to_owned()))
        };
        if let Some(rest) = link.strip_prefix(TERMINAL) {
            return id(rest).map(Self::Terminal);
        }
        if let Some(rest) = link.strip_prefix(PAGE) {
            return id(rest).map(Self::Page);
        }
        if let Some(rest) = link.strip_prefix(CHAT) {
            let (chat, message) = match rest.split_once('#') {
                Some((chat, message)) => (chat, Some(message.parse().ok()?)),
                None => (rest, None),
            };
            return id(chat).map(|chat| Self::Chat {
                conversation: chat.to_string(),
                message,
            });
        }
        file_at(link).map(Self::File)
    }

    /// The links `text` is made of. Empty when it holds anything else, so
    /// one hidden in something copied elsewhere stays plain text.
    pub(crate) fn read_all(text: &str) -> Vec<Self> {
        text.split_whitespace()
            .map(Self::read)
            .collect::<Option<_>>()
            .unwrap_or_default()
    }
}

/// An open terminal or page, as a message to an agent names it.
pub(crate) struct OpenTab {
    /// What the agent's tools know it by, such as `t3`.
    pub(crate) handle: String,
    /// A short name. Never one a page or a program chose: it goes in the
    /// user's own message.
    pub(crate) name: String,
    pub(crate) page: bool,
    /// The user may be signed in there, and the agent would be too.
    pub(crate) signed_in: bool,
}

enum Found {
    Terminal(Entity<Terminal>),
    Page(Entity<WebPage>),
}

impl TabLink {
    fn find(&self, root: &Path, cx: &App) -> Option<Found> {
        match self {
            Self::Terminal(id) => terminals::list::find(id, cx)
                .filter(|terminal| terminal.read(cx).root() == root)
                .map(Found::Terminal),
            Self::Page(id) => pages::list::find(id, cx)
                .filter(|page| page.read(cx).root() == root)
                .map(Found::Page),
            Self::File(_) | Self::Chat { .. } => None,
        }
    }

    /// The tab, if it is open in the project at `root`.
    pub(crate) fn open_tab(&self, root: &Path, cx: &App) -> Option<OpenTab> {
        Some(match self.find(root, cx)? {
            Found::Terminal(terminal) => {
                let terminal = terminal.read(cx);
                OpenTab {
                    handle: terminal.handle(),
                    name: terminal.plain_name(),
                    page: false,
                    signed_in: false,
                }
            }
            Found::Page(page) => {
                let page = page.read(cx);
                let url = page.url();
                OpenTab {
                    handle: page.handle(),
                    name: url.as_ref().map_or_else(|| "New page".to_owned(), place),
                    page: true,
                    signed_in: *page.owner() == Owner::User
                        && url.is_some_and(|url| !address::is_local(&url)),
                }
            }
        })
    }

    /// Lets the agent of `conversation`, called `chat`, use the tab.
    pub(crate) fn give(&self, root: &Path, conversation: &str, chat: &SharedString, cx: &mut App) {
        match self.find(root, cx) {
            Some(Found::Terminal(terminal)) => {
                terminal.update(cx, |terminal, cx| terminal.give(conversation, chat, cx));
            }
            Some(Found::Page(page)) => {
                page.update(cx, |page, cx| page.give(conversation, chat, cx));
            }
            None => {}
        }
    }
}

/// Has the tabs the user sent to `caller`'s chat call it what it is called
/// now.
pub(super) fn rename(caller: &Caller, cx: &mut App) {
    let (conversation, chat) = (&caller.conversation, &caller.chat);
    for terminal in terminals::list::of(&caller.root, cx) {
        if terminal.read(cx).given().outdated(conversation, chat) {
            terminal.update(cx, |terminal, cx| terminal.give(conversation, chat, cx));
        }
    }
    for page in pages::list::of(&caller.root, cx) {
        if page.read(cx).given().outdated(conversation, chat) {
            page.update(cx, |page, cx| page.give(conversation, chat, cx));
        }
    }
}

/// A page's site, or its file's name.
fn place(url: &Url) -> String {
    if url.has_host() {
        return address::site(url);
    }
    url.to_file_path()
        .ok()
        .and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_else(|| address::site(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_read_back_and_only_alone() {
        let file = if cfg!(windows) {
            r"C:\my files\a%b.rs"
        } else {
            "/my files/a%b.rs"
        };
        let links = [
            TabLink::Terminal("19c-3".into()),
            TabLink::Page("19c-4".into()),
            TabLink::File(file.into()),
            TabLink::Chat {
                conversation: "conv-19c-5".into(),
                message: None,
            },
            TabLink::Chat {
                conversation: "conv-19c-5".into(),
                message: Some(-7),
            },
        ];
        for link in &links {
            assert_eq!(
                TabLink::read_all(&link.to_string()),
                std::slice::from_ref(link)
            );
        }
        let all = links.each_ref().map(ToString::to_string).join("\n");
        assert_eq!(TabLink::read_all(&all), links);
        assert!(TabLink::read_all(&format!("look at {}", links[0])).is_empty());
        for other in [
            "",
            "openae://terminal/",
            "openae://terminal/a/b",
            "openae://chat/a#b",
            "openae://file//server/share/a.txt",
            "https://example.com",
        ] {
            assert!(TabLink::read_all(other).is_empty(), "{other}");
        }
    }
}
