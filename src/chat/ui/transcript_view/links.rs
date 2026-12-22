//! Which file each tool row names, and which pictures it saw. Finding out
//! asks the disk about every word of the tool's output, so it runs off the UI
//! thread, once per output.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::{App, Context, Task, WeakEntity, Window};

use super::TranscriptView;
use crate::chat::ui::activity::{ActivityTool, listed_file};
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
    lookup: Option<Task<()>>,
}

impl FileLinks {
    pub(super) fn found(&self) -> Rc<Links> {
        self.found.clone()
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
        if wanted.is_empty() {
            return;
        }
        let root = self.store.read(cx).root().to_path_buf();
        let read = cx.background_executor().spawn(async move {
            wanted
                .into_iter()
                .map(|(key, (category, summary, copies), detail)| {
                    let file = listed_file(&root, &summary).or_else(|| listed_file(&root, &detail));
                    let seen = seen::seen(&root, category, &summary, &copies);
                    (key, Named { file, seen })
                })
                .collect::<Vec<_>>()
        });
        self.links.lookup = Some(cx.spawn(async move |this, cx| {
            let links = read.await;
            this.update(cx, |this, cx| {
                this.links.lookup = None;
                Rc::make_mut(&mut this.links.found).extend(links);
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
