//! A Markdown file as it reads: headings, lists, tables, code and the
//! project's own pictures. Links open files of the project beside it, and
//! websites in the user's own browser. Nothing is loaded from the web.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use browser::Url;
use files_core::documents::{DocumentId, DocumentState};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::{FrontmatterPlugin, MarkdownExtensions, TextView, TextViewState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, ListOffset, Pixels,
    Render, SharedString, Subscription, Task, Window, canvas, div, px,
};

use crate::chat::ui::transcript;
use crate::files::documents::{DocumentEvent, Documents};
use crate::ui::pictures::{self, Linked};
use crate::ui::{self, size, space};

/// The longest file shown this way.
const LONGEST: usize = 2 * 1024 * 1024;

/// What the preview asks of its tab.
pub(crate) enum MarkdownAsks {
    /// A link leads to a file of the project, and maybe a line of it, counted
    /// from 1.
    Open(PathBuf, Option<u32>),
}

/// See the module's docs.
pub(crate) struct MarkdownView {
    path: PathBuf,
    root: PathBuf,
    document: DocumentId,
    documents: Entity<Documents>,
    /// The text as it is drawn, once there is some.
    state: Option<Entity<TextViewState>>,
    /// Where it was scrolled to before the text changed.
    keep: Option<ListOffset>,
    /// How long the text is.
    length: usize,
    width: Pixels,
    /// Changes when a picture may have.
    version: u32,
    focus: FocusHandle,
    following: Option<Task<()>>,
    _changes: Subscription,
}

impl EventEmitter<MarkdownAsks> for MarkdownView {}

impl Focusable for MarkdownView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MarkdownView {
    pub(crate) fn new(
        path: PathBuf,
        root: PathBuf,
        document: DocumentId,
        documents: Entity<Documents>,
        cx: &mut Context<Self>,
    ) -> Self {
        let changes = cx.subscribe(&documents, move |this, _, event, cx| {
            if matches!(event, DocumentEvent::Changed(changed) if *changed == document) {
                this.sync(cx);
            } else if event.on_disk(pictures::is_picture) {
                this.version += 1;
                cx.notify();
            }
        });
        let mut this = Self {
            path,
            root,
            document,
            documents,
            state: None,
            keep: None,
            length: 0,
            width: px(0.),
            version: 0,
            focus: cx.focus_handle(),
            following: None,
            _changes: changes,
        };
        this.sync(cx);
        this
    }

    /// Takes the file's text, staying where it was scrolled to.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let documents = self.documents.read(cx);
        let Some(DocumentState::Ready { text, .. }) = documents
            .document(self.document)
            .map(|document| document.state())
        else {
            return cx.notify();
        };
        if text.len() > LONGEST {
            self.state = None;
            return cx.notify();
        }
        let text = text.clone();
        self.length = text.len();
        match &self.state {
            Some(state) => {
                self.keep = Some(state.read(cx).list_state().logical_scroll_top());
                state.update(cx, |state, cx| state.set_text(&text, cx));
            }
            None => {
                let state = cx.new(|cx| TextViewState::markdown(&text, cx));
                cx.observe(&state, |_, _, cx| cx.notify()).detach();
                self.state = Some(state);
            }
        }
        cx.notify();
    }

    /// A text with more or fewer blocks starts over from the top: puts back
    /// where it was.
    fn stay(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (Some(keep), Some(state)) = (self.keep, &self.state) else {
            return;
        };
        // A long text is read in the background.
        if state.read(cx).rendered_text().source().len() != self.length {
            return;
        }
        let state = state.downgrade();
        self.keep = None;
        window.on_next_frame(move |_, cx| {
            state
                .update(cx, |state, cx| {
                    let list = state.list_state();
                    if list.logical_scroll_top().item_ix == 0 && keep.item_ix > 0 {
                        list.scroll_to(keep);
                        cx.notify();
                    }
                })
                .ok();
        });
    }

    fn follow(&mut self, link: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = link.strip_prefix('#') {
            return self.jump(name, cx);
        }
        if let Ok(url) = Url::parse(link) {
            // Any other kind could start a program.
            if matches!(url.scheme(), "http" | "https" | "mailto") {
                cx.open_url(url.as_str());
            }
            return;
        }
        let (name, place) = link.split_once('#').unwrap_or((link, ""));
        let line = place
            .strip_prefix('L')
            .and_then(|line| line.split('-').next()?.parse().ok());
        let Some(path) = linked_path(name, &self.path, &self.root) else {
            return missing(name, window, cx);
        };
        let (name, root) = (name.to_owned(), self.root.clone());
        let found = cx.background_spawn(async move {
            let readme = path.join("README.md");
            let path = if path.is_dir() { readme } else { path };
            browser::address::in_project(&path, &root)
        });
        self.following = Some(cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            this.update_in(cx, |_, window, cx| match found {
                Some(path) => cx.emit(MarkdownAsks::Open(path, line)),
                None => missing(&name, window, cx),
            })
            .ok();
        }));
    }

    /// Scrolls to the heading a link such as `#getting-started` names.
    fn jump(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(state) = &self.state else {
            return;
        };
        let name = percent_encoding::percent_decode_str(name)
            .decode_utf8_lossy()
            .to_lowercase();
        state.update(cx, |state, cx| {
            let shown = state.rendered_text();
            let mut before: Vec<String> = Vec::new();
            for line in headings(shown.source()) {
                let Some(place) = shown.range_for_source(line) else {
                    continue;
                };
                let heading = anchor(&shown.as_str()[place.clone()]);
                let same = before.iter().filter(|other| **other == heading).count();
                let own = if same == 0 {
                    heading.clone()
                } else {
                    format!("{heading}-{same}")
                };
                if own == name {
                    // Coming from below puts it at the top.
                    state.list_state().scroll_to_end();
                    let _ = state.reveal_range(place.start..place.start, cx);
                    return;
                }
                before.push(heading);
            }
        });
    }

    fn text(&self, state: &Entity<TextViewState>, cx: &mut Context<Self>) -> TextView {
        let this = cx.weak_entity();
        let (path, root, version) = (self.path.clone(), self.root.clone(), self.version);
        // Held to a width that reads well, and in the middle.
        let side = ((self.width - size::reading_column()) / 2.).max(space::s6());
        let extensions = MarkdownExtensions::default().frontmatter();
        let view = TextView::new(state)
            .markdown_extensions(extensions)
            .plugin(FrontmatterPlugin::new());
        let follow: transcript::Follow = std::sync::Arc::new(move |link, window, cx| {
            this.update(cx, |this, cx| this.follow(link, window, cx))
                .ok();
        });
        let key = format!("markdown-preview:{}", self.path.display());
        transcript::document(view, &key, Some(follow))
            .scrollable(true)
            .px(side)
            .pt(space::s4())
            .image_source(move |address| {
                if Url::parse(address).is_ok() {
                    return pictures::in_text(address);
                }
                pictures::linked(linked_path(address, &path, &root).map(|path| Linked {
                    path,
                    within: root.clone(),
                    version,
                }))
            })
    }
}

fn missing(name: &str, window: &mut Window, cx: &mut App) {
    let words = SharedString::from(format!("There is no \"{name}\" in this project."));
    window.push_notification(Notification::warning(words).autohide(true), cx);
}

/// The file a link in `file` names, if it is under `root`: beside the file,
/// or from the root when it starts with a slash. Nothing is read.
fn linked_path(link: &str, file: &Path, root: &Path) -> Option<PathBuf> {
    let name = link.split(['?', '#']).next()?;
    if name.is_empty() || name.contains('\\') {
        return None;
    }
    let name = percent_encoding::percent_decode_str(name)
        .decode_utf8()
        .ok()?;
    let from = if name.starts_with('/') {
        root
    } else {
        file.parent()?
    };
    let mut path = from.to_path_buf();
    for part in Path::new(name.trim_start_matches('/')).components() {
        match part {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                path.pop();
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    path.starts_with(root).then_some(path)
}

/// Where the lines of `text` that are headings are, outside of code.
fn headings(text: &str) -> impl Iterator<Item = Range<usize>> {
    let (mut at, mut code) = (0, None::<char>);
    text.split_inclusive('\n').filter_map(move |line| {
        let start = at;
        at += line.len();
        let words = line.trim();
        let fence = ['`', '~']
            .into_iter()
            .find(|mark| words.starts_with(&mark.to_string().repeat(3)));
        if let Some(mark) = fence {
            match code {
                None => code = Some(mark),
                Some(open) if open == mark => code = None,
                Some(_) => {}
            }
            return None;
        }
        let heading = words.trim_start_matches('#');
        let depth = words.len() - heading.len();
        let is_heading = code.is_none() && (1..=6).contains(&depth) && heading.starts_with(' ');
        is_heading.then(|| start..start + line.trim_end().len())
    })
}

/// The name GitHub gives a heading for links to it.
fn anchor(heading: &str) -> String {
    heading
        .trim()
        .chars()
        .filter(|ch| ch.is_alphanumeric() || matches!(ch, ' ' | '-' | '_'))
        .map(|ch| if ch == ' ' { '-' } else { ch })
        .flat_map(char::to_lowercase)
        .collect()
}

impl Render for MarkdownView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.stay(window, cx);
        let shown: AnyElement = {
            let documents = self.documents.read(cx);
            let document = documents.document(self.document);
            match (document.map(|document| document.state()), &self.state) {
                (Some(DocumentState::Failed(message)), _) => {
                    ui::note_error(SharedString::from(message.clone())).into_any_element()
                }
                (Some(DocumentState::Ready { text, .. }), _) if text.trim().is_empty() => {
                    ui::note("This file is empty").into_any_element()
                }
                (Some(DocumentState::Ready { .. }), Some(state)) => {
                    let state = state.clone();
                    self.text(&state, cx).into_any_element()
                }
                (Some(DocumentState::Ready { .. }), None) => {
                    ui::note("This file is too long to show this way. Its text is a click away.")
                        .into_any_element()
                }
                _ => ui::note("Loading…").into_any_element(),
            }
        };
        let measured = cx.entity();
        let measure = canvas(
            move |room, _, cx| {
                if measured.read(cx).width != room.size.width {
                    // Once this frame is drawn: a view can't ask for the next
                    // one while it is.
                    cx.defer(move |cx| {
                        measured.update(cx, |this, cx| {
                            this.width = room.size.width;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .size_full();
        div()
            .id("markdown-preview")
            .relative()
            .size_full()
            .min_h_0()
            .track_focus(&self.focus)
            .child(measure)
            .child(shown)
    }
}
