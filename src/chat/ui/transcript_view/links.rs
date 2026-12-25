//! Which file each tool row names, which pictures it saw, and which files a
//! reply names. Finding out asks the disk about every word of the tool's
//! output, so it runs off the UI thread, once per output.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use forge::{RemoteRepo, WebItem, WebLink};
use gpui_kit::{App, Context, SharedString, Task, WeakEntity, Window};

use super::TranscriptView;
use crate::agent_tools::{chat_at, github::remote_of};
use crate::agent_tools::{file_address, file_at};
use crate::chat::ui::activity::{ActivityTool, ToolCategory, listed_file, resolve_mention};
use crate::chat::ui::seen::{self, Said, Seen};
use crate::chat::ui::sent;
use crate::chat::ui::transcript::ChatRow;
use crate::ui::pictures::{self, Picture};

/// What a tool's text turned out to name.
#[derive(Clone, Default)]
pub(super) struct Named {
    /// The file it is about and the line to show.
    pub(super) file: Option<(PathBuf, Option<u32>)>,
    pub(super) seen: Seen,
}

/// What a step can be opened beside the chat as.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Beside {
    /// A file, or what changed in it.
    File {
        path: PathBuf,
        line: Option<u32>,
        edited: bool,
    },
    Chat(String),
    Web(WebLink),
}

impl Beside {
    /// What `tool` is about, with what was looked up about it.
    pub(super) fn of(tool: &ActivityTool, named: Option<&Named>) -> Option<Self> {
        if let Some((chat, _)) = tool.chat() {
            return Some(Self::Chat(chat));
        }
        if let Some(link) = tool.web_link() {
            return Some(Self::Web(link));
        }
        let named = named?;
        if let Some((path, line)) = named.file.clone() {
            let edited = tool.category == ToolCategory::Edit;
            return Some(Self::File { path, line, edited });
        }
        // A picture without a file of its own, such as a screenshot.
        let picture = named.seen.pictures.first()?;
        Some(Self::File {
            path: picture.path().to_path_buf(),
            line: None,
            edited: false,
        })
    }

    /// What its button says it does.
    pub(super) fn tip(&self, root: &Path) -> String {
        match self {
            Self::File { path, .. } if host::pictures::is_kept(path) => {
                "Open the picture beside the chat".to_owned()
            }
            Self::File { path, edited, .. } => {
                let name = path.strip_prefix(root).unwrap_or(path).display();
                if *edited {
                    format!("Show what changed in {name} beside the chat")
                } else {
                    format!("Open {name} beside the chat")
                }
            }
            Self::Chat(_) => "Open that chat beside this one".to_owned(),
            Self::Web(link) => match &link.item {
                WebItem::Run(_) => "Open the CI run beside the chat".to_owned(),
                item => format!("Open {} beside the chat", item.label()),
            },
        }
    }

    pub(super) fn open(&self, view: &WeakEntity<TranscriptView>, cx: &mut App) {
        match self.clone() {
            Self::File { path, line, edited } => {
                super::rows::open_listed_file(view, path, line, edited, cx);
            }
            Self::Chat(chat) => open_chat(view, &chat, cx),
            Self::Web(link) => open_web(view, link, cx),
        }
    }
}

/// The answers so far, by [`link_key`].
pub(super) type Links = HashMap<u64, Named>;

/// The lookups of one transcript.
#[derive(Default)]
pub(super) struct FileLinks {
    found: Rc<Links>,
    /// Replies with their files as links, by [`text_key`]. `None` names none.
    replies: Rc<HashMap<u64, Option<SharedString>>>,
    /// The files tools named, which replies often call by name alone, and
    /// whether one changed them.
    files: Vec<(PathBuf, bool)>,
    /// The pictures each call saw, by its key, as last looked up. A call that
    /// ends reads differently and is looked up again; what it showed stays
    /// meanwhile.
    pictures: Rc<HashMap<String, Vec<Picture>>>,
    lookup: Option<Task<()>>,
}

impl FileLinks {
    pub(super) fn found(&self) -> Rc<Links> {
        self.found.clone()
    }

    pub(super) fn pictures(&self) -> Rc<HashMap<String, Vec<Picture>>> {
        self.pictures.clone()
    }

    pub(super) fn replies(&self) -> Rc<HashMap<u64, Option<SharedString>>> {
        self.replies.clone()
    }
}

/// Names one tool row's text. The state counts too: a file an edit is about
/// to create exists only once the tool is done.
pub(super) fn link_key(tool: &ActivityTool) -> u64 {
    let mut hasher = DefaultHasher::new();
    tool.key.hash(&mut hasher);
    tool.about.hash(&mut hasher);
    tool.summary.hash(&mut hasher);
    tool.images.hash(&mut hasher);
    (tool.state as u8).hash(&mut hasher);
    hasher.finish()
}

/// Names one reply's text.
pub(super) fn text_key(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// `text` with what `link` makes of each line that isn't code, or `None`
/// when it changes none.
fn by_line(text: &str, link: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut linked = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    let mut any = false;
    for line in text.split_inclusive('\n') {
        let start = line.trim_start();
        let marks = ["```", "~~~"]
            .into_iter()
            .find(|marks| start.starts_with(marks));
        if let Some(marks) = marks {
            match fence {
                Some(open) if open == marks => fence = None,
                Some(_) => {}
                None => fence = Some(marks),
            }
            linked.push_str(line);
            continue;
        }
        let indent = line.len() - start.len();
        let listed =
            start.starts_with(['-', '*', '+']) || start.starts_with(|c: char| c.is_ascii_digit());
        let changed = if fence.is_some() || (indent >= 4 && !listed) {
            None
        } else {
            link(line)
        };
        any |= changed.is_some();
        linked.push_str(changed.as_deref().unwrap_or(line));
    }
    any.then_some(linked)
}

/// `text` with each file it names in `code` made a link to it, or `None`
/// when there are none.
fn with_file_links(text: &str, find: impl Fn(&str) -> Option<String>) -> Option<String> {
    by_line(text, |line| {
        // A line with links of its own.
        if line.contains("](") {
            return None;
        }
        let mut linked = String::with_capacity(line.len());
        let mut any = false;
        let mut rest = line;
        while let Some(open) = rest.find('`') {
            let ticks = rest[open..]
                .bytes()
                .take_while(|byte| *byte == b'`')
                .count();
            let inside = open + ticks;
            let Some(length) = rest[inside..].find(&rest[open..inside]) else {
                break;
            };
            let end = inside + length + ticks;
            linked.push_str(&rest[..open]);
            let code = &rest[open..end];
            match find(rest[inside..inside + length].trim()) {
                Some(address) => {
                    linked.push_str(&format!("[{code}](<{address}>)"));
                    any = true;
                }
                None => linked.push_str(code),
            }
            rest = &rest[end..];
        }
        linked.push_str(rest);
        any.then_some(linked)
    })
}

/// Makes a pull request or an issue of its number.
type Numbered = fn(u64) -> WebItem;

/// What an agent calls a pull request or an issue, in front of its number.
const NAMES: [(&str, Numbered); 5] = [
    ("PR #", WebItem::Pull),
    ("pull request #", WebItem::Pull),
    ("Pull request #", WebItem::Pull),
    ("issue #", WebItem::Issue),
    ("Issue #", WebItem::Issue),
];

/// `text` with each pull request, issue and CI run it names made a link:
/// their bare addresses, and `PR #12` when the project is `repo` on GitHub.
/// `None` when there are none.
fn with_web_links(text: &str, repo: Option<&RemoteRepo>) -> Option<String> {
    // Most replies name none; reading them letter by letter is a waste.
    if !text.contains(" #") && !text.contains("://") {
        return None;
    }
    by_line(text, |line| {
        let mut linked = String::with_capacity(line.len());
        let mut any = false;
        let mut rest = line;
        let mut before = ' ';
        while let Some(next) = rest.chars().next() {
            let (taken, link) = match next {
                // Code and links stay as they are.
                '`' => (past_code(rest), None),
                '[' => (past_link(rest), None),
                '<' => (rest.find('>').map_or(1, |end| end + 1), None),
                // Inside a word, or where the link of a picture leads.
                _ if before.is_alphanumeric() || linked.ends_with("](") => (next.len_utf8(), None),
                _ => named_here(rest, repo).unwrap_or((next.len_utf8(), None)),
            };
            let words = &rest[..taken];
            match link {
                Some((label, link)) => {
                    linked.push_str(&format!("[{label}](<{}>)", link.url()));
                    any = true;
                }
                None => linked.push_str(words),
            }
            before = words.chars().next_back().unwrap_or(' ');
            rest = &rest[taken..];
        }
        any.then_some(linked)
    })
}

/// What `text` starts with, when that names something on GitHub: how long it
/// is, and the words and address of the link to make of it. An address of
/// anything else is passed over whole.
fn named_here(text: &str, repo: Option<&RemoteRepo>) -> Option<(usize, Option<(String, WebLink)>)> {
    if text.starts_with("https://") || text.starts_with("http://") {
        let end = text
            .find(|ch: char| ch.is_whitespace() || matches!(ch, ')' | '>' | ']' | '"' | '\'' | '`'))
            .unwrap_or(text.len());
        let address = text[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '*']);
        let link = WebLink::parse(address).map(|link| {
            let mut label = link.item.label();
            if repo != Some(&link.repo) {
                label = format!("{} {label}", link.repo.full_name());
            }
            (label, link)
        });
        return Some((address.len(), link));
    }
    let (name, item) = NAMES.iter().find(|(name, _)| text.starts_with(name))?;
    let digits = text[name.len()..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    let end = name.len() + digits;
    let number = text[name.len()..end].parse().ok()?;
    let link = WebLink {
        repo: repo?.clone(),
        item: item(number),
    };
    Some((end, Some((text[..end].to_owned(), link))))
}

/// How long the code `text` starts with is.
fn past_code(text: &str) -> usize {
    let ticks = text.bytes().take_while(|byte| *byte == b'`').count();
    text[ticks..]
        .find(&text[..ticks])
        .map_or(ticks, |inside| ticks + inside + ticks)
}

/// How long the link `text` starts with is, or its bracket when it isn't
/// one.
fn past_link(text: &str) -> usize {
    let Some(middle) = text.find("](") else {
        return 1;
    };
    // Another bracket opens first: this one is just a bracket.
    if text[1..middle].contains('[') {
        return 1;
    }
    text[middle..].find(')').map_or(1, |end| middle + end + 1)
}

/// The file `code` in a reply names: one of the project, or one a tool named
/// before, by the end of its path.
fn file_in_reply(root: &Path, files: &[(PathBuf, bool)], code: &str) -> Option<String> {
    // A name has an ending or a folder; asking about every word is wasteful.
    if code.len() > 300 || !code.contains(['.', '/', '\\']) || code.contains(['\n', '*', '|']) {
        return None;
    }
    let found = resolve_mention(root, code).or_else(|| {
        let (name, line) = match code.rsplit_once(':') {
            Some((name, line)) if line.parse::<u32>().is_ok() => (name, line.parse().ok()),
            _ => (code, None),
        };
        let mut named = files.iter().rev();
        let (path, _) = named.find(|(path, _)| path.ends_with(name) && path.is_file())?;
        Some((path.clone(), line))
    });
    let (path, line) = found?;
    let line = line.map(|line| format!("#L{line}"));
    Some(file_address(&path)? + &line.unwrap_or_default())
}

/// Goes where a link in a reply leads: a file, a pull request, an issue or a
/// CI run opens beside the chat, and anything else outside of openAE.
pub(super) fn follow(view: &WeakEntity<TranscriptView>, link: &str, cx: &mut App) {
    let Some(this) = view.upgrade() else {
        return;
    };
    if let Some(link) = WebLink::parse(link) {
        open_web(view, link, cx);
        return;
    }
    if let Some((chat, _)) = chat_at(link) {
        open_chat(view, &chat, cx);
        return;
    }
    let (address, line) = match link.rsplit_once("#L") {
        Some((address, line)) => (address, line.parse().ok()),
        None => (link, None),
    };
    let file = match file_at(address) {
        Some(path) => Some((path, line)),
        // Agents link files themselves too, by their path.
        None if link.contains("://") => None,
        None => {
            let this = this.read(cx);
            let folder = this.store.read(cx).folder_of(&this.conversation_id);
            resolve_mention(folder, link)
        }
    };
    let Some((path, line)) = file else {
        cx.open_url(link);
        return;
    };
    let files = &this.read(cx).links.files;
    let edited = files.iter().any(|(file, edited)| *edited && *file == path);
    super::rows::open_listed_file(view, path, line, edited, cx);
}

/// Opens another chat beside this one. Looking at it gives this chat's agent
/// nothing.
pub(super) fn open_chat(view: &WeakEntity<TranscriptView>, chat: &str, cx: &mut App) {
    view.update(cx, |view, cx| {
        let conversation_id = view.conversation_id.clone();
        view.store.update(cx, |store, cx| {
            store.request_open_chat(&conversation_id, chat, cx);
        });
    })
    .ok();
}

/// Opens what `link` leads to in a tab beside the chat.
pub(super) fn open_web(view: &WeakEntity<TranscriptView>, link: WebLink, cx: &mut App) {
    view.update(cx, |view, cx| {
        let conversation_id = view.conversation_id.clone();
        view.store.update(cx, |store, cx| {
            store.request_open_web(&conversation_id, link, cx);
        });
    })
    .ok();
}

impl TranscriptView {
    /// Looks up the rows that have no answer yet. While one lookup runs,
    /// newer rows wait for it to finish.
    pub(super) fn look_up_links(&mut self, cx: &mut Context<Self>) {
        if self.links.lookup.is_some() {
            return;
        }
        let wanted: Vec<_> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                ChatRow::Activity(group) => Some(&group.tools),
                _ => None,
            })
            .flatten()
            .map(|tool| (link_key(tool), tool))
            .filter(|(key, _)| !self.links.found.contains_key(key))
            .map(|(key, tool)| {
                let call = (tool.key.clone(), tool.is_of_file(), tool.row_detail());
                (key, Said::of(tool), call)
            })
            .collect();
        let replies: Vec<_> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                ChatRow::Assistant {
                    text,
                    streaming: false,
                    ..
                } => Some((text_key(text), text)),
                _ => None,
            })
            .filter(|(key, _)| !self.links.replies.contains_key(key))
            .map(|(key, text)| (key, text.clone()))
            .collect();
        if wanted.is_empty() && replies.is_empty() {
            return;
        }
        let mut files = self.links.files.clone();
        let root = self
            .store
            .read(cx)
            .folder_of(&self.conversation_id)
            .to_path_buf();
        let read = cx.background_executor().spawn(async move {
            let links = wanted
                .into_iter()
                .map(|(key, said, (call, is_of_file, detail))| {
                    let file = match said.about.as_deref().filter(|_| is_of_file) {
                        Some(about) => listed_file(&root, about),
                        None => listed_file(&root, &said.summary)
                            .or_else(|| listed_file(&root, &detail)),
                    };
                    if let Some((path, _)) = &file {
                        files.push((path.clone(), said.category == ToolCategory::Edit));
                    }
                    let seen = seen::seen(&root, &said);
                    // A listing names many files, and is about none of them.
                    let file = file.filter(|_| is_of_file);
                    (key, call, Named { file, seen })
                })
                .collect::<Vec<_>>();
            // Only a reply that names a number needs it.
            let repo = replies
                .iter()
                .any(|(_, text)| text.contains(" #"))
                .then(|| remote_of(&root, github::DEFAULT_HOST))
                .flatten();
            let replies = replies
                .into_iter()
                .map(|(key, text)| {
                    let find = |code: &str| file_in_reply(&root, &files, code);
                    let files = with_file_links(&text, find);
                    let all = with_web_links(files.as_deref().unwrap_or(&text), repo.as_ref());
                    (key, all.or(files).map(SharedString::from))
                })
                .collect::<Vec<_>>();
            (links, replies, files)
        });
        self.links.lookup = Some(cx.spawn(async move |this, cx| {
            let (links, replies, files) = read.await;
            this.update(cx, |this, cx| {
                this.links.lookup = None;
                let (found, pictures) = (
                    Rc::make_mut(&mut this.links.found),
                    Rc::make_mut(&mut this.links.pictures),
                );
                for (key, call, named) in links {
                    if !named.seen.pictures.is_empty() {
                        pictures.insert(call, named.seen.pictures.clone());
                    }
                    found.insert(key, named);
                }
                Rc::make_mut(&mut this.links.replies).extend(replies);
                this.links.files = files;
                cx.notify();
                this.look_up_links(cx);
            })
            .ok();
        }));
    }
}

/// Opens the viewer at one of a row's pictures; `tool` is the call's place in
/// its group. The viewer goes on through every picture of the conversation,
/// so reading ten screenshots one by one makes one set of ten.
pub(super) fn open_picture(
    view: &WeakEntity<TranscriptView>,
    row: usize,
    tool: usize,
    at: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(view) = view.upgrade() else {
        return;
    };
    let (all, start) = view.read(cx).pictures(row, tool);
    pictures::open(all, start + at, window, cx);
}

impl TranscriptView {
    /// Every picture in the conversation, in order, and where those of one
    /// place start.
    fn pictures(&self, row: usize, tool: usize) -> (Vec<Picture>, usize) {
        let mut all = Vec::new();
        let mut start = 0;
        for (index, chat_row) in self.rows.iter().enumerate() {
            match chat_row {
                ChatRow::User { text, .. } => {
                    if index == row {
                        start = all.len();
                    }
                    all.extend(sent::pictures(&sent::split_files(text).1));
                }
                ChatRow::Activity(group) => {
                    for (place, call) in group.tools.iter().enumerate() {
                        if (index, place) == (row, tool) {
                            start = all.len();
                        }
                        if let Some(named) = self.links.found.get(&link_key(call)) {
                            all.extend(named.seen.pictures.iter().cloned());
                        }
                    }
                }
                _ => {}
            }
        }
        (all, start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_named_in_a_reply_become_links() {
        let find = |code: &str| code.ends_with(".rs").then(|| format!("x:{code}"));
        let linked = |text: &str| with_file_links(text, find);
        assert_eq!(
            linked("Changed `double` in `math.rs`, and `a.rs`.").as_deref(),
            Some("Changed `double` in [`math.rs`](<x:math.rs>), and [`a.rs`](<x:a.rs>).")
        );
        assert_eq!(linked("```\n`math.rs`\n```\n"), None);
        assert_eq!(linked("[`math.rs`](https://example.com)"), None);
        assert_eq!(linked("An `open one.rs"), None);
    }

    #[test]
    fn pull_requests_and_the_like_become_links() {
        let repo = forge::parse_remote("github.com", "octo/app").expect("a repo");
        let linked = |text: &str| with_web_links(text, Some(&repo));
        let page = "https://github.com/octo/app";
        assert_eq!(
            linked("See PR #12, then issue #3.").as_deref(),
            Some(
                format!("See [PR #12](<{page}/pull/12>), then [issue #3](<{page}/issues/3>).")
                    .as_str()
            )
        );
        assert_eq!(
            linked(&format!("It is at {page}/pull/12.")).as_deref(),
            Some(format!("It is at [PR #12](<{page}/pull/12>).").as_str())
        );
        // Another repo's says whose it is.
        let other = "https://github.com/else/lib/actions/runs/7";
        assert_eq!(
            linked(other).as_deref(),
            Some(format!("[else/lib CI run](<{other}>)").as_str())
        );
        for same in [
            "`PR #12`".to_owned(),
            format!("[PR #12]({page}/pull/12)"),
            format!("<{page}/pull/12>"),
            "```\nPR #12\n```\n".to_owned(),
            "a [bracket and `code`".to_owned(),
            "XPR #12, PR #x and https://example.com/PR #".to_owned(),
        ] {
            assert_eq!(linked(&same), None, "{same}");
        }
        // Without a repo a number means nothing.
        assert_eq!(with_web_links("See PR #12", None), None);
    }

    #[test]
    fn a_name_alone_means_the_file_a_tool_named() {
        let folder = assert_fs::TempDir::new().expect("temp dir");
        let path = folder.path().join("src").join("math.rs");
        std::fs::create_dir(folder.path().join("src")).expect("folder");
        std::fs::write(&path, "x").expect("file");
        let files = [(path.clone(), true)];
        let find = |code: &str| file_in_reply(folder.path(), &files, code);
        let address = file_address(&path).expect("an address");
        assert_eq!(find("math.rs"), Some(address.clone()));
        assert_eq!(find("math.rs:7"), Some(format!("{address}#L7")));
        assert_eq!(find("src/math.rs"), Some(address));
        assert_eq!(find("other.rs"), None);
        assert_eq!(find("math"), None);
    }
}
