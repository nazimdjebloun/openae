//! Which file each tool row names, which pictures it saw, and which files a
//! reply names. Finding out asks the disk about every word of the tool's
//! output, so it runs off the UI thread, once per output.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::{App, Context, SharedString, Task, WeakEntity, Window};

use super::TranscriptView;
use crate::agent_tools::{file_address, file_at};
use crate::chat::ui::activity::{ActivityTool, ToolCategory, listed_file, resolve_mention};
use crate::chat::ui::seen::{self, Seen};
use crate::chat::ui::sent;
use crate::chat::ui::transcript::ChatRow;
use crate::ui::pictures::{self, Picture};

/// What a tool's text turned out to name.
#[derive(Clone, Default)]
pub(super) struct Named {
    /// A file and the line to show.
    pub(super) file: Option<(PathBuf, Option<u32>)>,
    pub(super) seen: Seen,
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
    lookup: Option<Task<()>>,
}

impl FileLinks {
    pub(super) fn found(&self) -> Rc<Links> {
        self.found.clone()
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

/// `text` with each file it names in `code` made a link to it, or `None`
/// when there are none.
fn with_file_links(text: &str, find: impl Fn(&str) -> Option<String>) -> Option<String> {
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
        // Code, or a line with links of its own.
        if fence.is_some() || (indent >= 4 && !listed) || line.contains("](") {
            linked.push_str(line);
            continue;
        }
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
    }
    any.then_some(linked)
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

/// Goes where a link in a reply leads: a file opens beside the chat, and
/// anything else outside of openAE.
pub(super) fn follow(view: &WeakEntity<TranscriptView>, link: &str, cx: &mut App) {
    let Some(this) = view.upgrade() else {
        return;
    };
    let (address, line) = match link.rsplit_once("#L") {
        Some((address, line)) => (address, line.parse().ok()),
        None => (link, None),
    };
    let file = match file_at(address) {
        Some(path) => Some((path, line)),
        // Agents link files themselves too, by their path.
        None if link.contains("://") => None,
        None => resolve_mention(this.read(cx).store.read(cx).root(), link),
    };
    let Some((path, line)) = file else {
        cx.open_url(link);
        return;
    };
    let files = &this.read(cx).links.files;
    let edited = files.iter().any(|(file, edited)| *edited && *file == path);
    super::rows::open_listed_file(view, path, line, edited, cx);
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
            .map(|(key, tool)| (key, seen::question(tool), tool.row_detail()))
            .collect();
        let replies: Vec<_> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                ChatRow::Assistant {
                    text,
                    streaming: false,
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
        let root = self.store.read(cx).root().to_path_buf();
        let read = cx.background_executor().spawn(async move {
            let links = wanted
                .into_iter()
                .map(|(key, (category, summary, copies), detail)| {
                    let file = listed_file(&root, &summary).or_else(|| listed_file(&root, &detail));
                    if let Some((path, _)) = &file {
                        files.push((path.clone(), category == ToolCategory::Edit));
                    }
                    let seen = seen::seen(&root, category, &summary, &copies);
                    (key, Named { file, seen })
                })
                .collect::<Vec<_>>();
            let replies = replies
                .into_iter()
                .map(|(key, text)| {
                    let find = |code: &str| file_in_reply(&root, &files, code);
                    (key, with_file_links(&text, find).map(SharedString::from))
                })
                .collect::<Vec<_>>();
            (links, replies, files)
        });
        self.links.lookup = Some(cx.spawn(async move |this, cx| {
            let (links, replies, files) = read.await;
            this.update(cx, |this, cx| {
                this.links.lookup = None;
                Rc::make_mut(&mut this.links.found).extend(links);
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
                ChatRow::User { text } => {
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
