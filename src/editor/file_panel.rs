//! A file tab in the dock: wraps a [`FileView`] so the dock can hold it, and
//! keeps the document open in [`Documents`] for as long as the tab is there.
//! The same file open in two panes is two panels sharing one document.
//!
//! Pictures and Markdown files have another face besides their text, a
//! [`Preview`], and a bar with the button that turns between the two.

use std::path::PathBuf;

use crate::tab::{TabKind, TabPanel};
use files_core::documents::DocumentId;
use files_core::file_content::language_name;
use gpui_kit::AnyElement;
use gpui_kit::assets::IconName;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Window, div,
};
use projects::state::relative_path;

use crate::agent_tools::FileNote;
use crate::commands::TogglePreview;
use crate::editor::file_view::FileView;
use crate::editor::notes::{Notes, notes_bar};
use crate::editor::preview::{Kind, MarkdownAsks, MarkdownView, Preview};
use crate::editor::status_bar::TabStatus;
use crate::files::documents::{DocumentEvent, Documents};
use crate::git::repo_store::RepoStore;
use crate::tab::TabActivated;
use crate::ui::pictures::PictureStage;
use crate::ui::{self, color, size, space, text};

/// What a file's tab asks the workspace to do.
pub enum FileAsks {
    /// A link leads to this file of the project, and maybe a line of it,
    /// counted from 1.
    Open(PathBuf, Option<u32>),
}

pub struct FilePanel {
    document: DocumentId,
    documents: Entity<Documents>,
    /// The project root, so a saved layout names the file relative to it.
    root: PathBuf,
    view: Entity<FileView>,
    path: PathBuf,
    /// The preview the file has, if it has one.
    kind: Option<Kind>,
    /// The preview is on show, not the text.
    previewed: bool,
    /// Made when it is first shown, so restored tabs cost nothing until they
    /// are looked at.
    preview: Option<Preview>,
    /// What an agent has to say about its lines.
    notes: Option<Notes>,
    /// Held by the panel's root. Focusing it passes focus on to the view.
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl FilePanel {
    /// A tab for `document`, which the caller has already opened for it.
    /// `inline_blame` turns the caret line's blame on.
    pub fn new(
        document: DocumentId,
        documents: Entity<Documents>,
        repo: Entity<RepoStore>,
        root: PathBuf,
        inline_blame: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.new(|cx| {
            FileView::new(
                document,
                documents.clone(),
                repo,
                root.clone(),
                inline_blame,
                window,
                cx,
            )
        });
        let path = documents
            .read(cx)
            .document(document)
            .map(|document| document.path().to_path_buf())
            .unwrap_or_default();
        let kind = Kind::of(&path);
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, window, cx| {
                this.focus_inner(window, cx);
            }),
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            cx.subscribe(&documents, |this, _, event, cx| this.on_disk(event, cx)),
        ];
        Self {
            document,
            documents,
            root,
            view,
            path,
            kind,
            previewed: kind.is_some(),
            preview: None,
            notes: None,
            focus,
            _subscriptions: subscriptions,
        }
    }

    pub fn document(&self) -> DocumentId {
        self.document
    }

    /// The file's name, for its tab.
    pub fn file_name(&self, cx: &App) -> SharedString {
        self.documents
            .read(cx)
            .document(self.document)
            .map(|document| {
                let path = document.path();
                path.file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.display().to_string())
            })
            .unwrap_or_default()
            .into()
    }

    pub fn view(&self) -> &Entity<FileView> {
        &self.view
    }

    /// Shows the preview, or the text, when the file has both.
    pub fn show_preview(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.previewed == on || !self.kind.is_some_and(Kind::has_text) {
            return;
        }
        self.previewed = on;
        cx.emit(PanelEvent::LayoutChanged);
        cx.notify();
    }

    /// Turns between the preview and the text.
    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus.contains_focused(window, cx);
        self.show_preview(!self.previewed, cx);
        if focused {
            // What had the keyboard is gone once the other face is drawn.
            cx.on_next_frame(window, |this, window, cx| this.focus_inner(window, cx));
        }
    }

    /// Puts the caret on a row of the text, counted from 0.
    pub fn go_to_line(&mut self, row: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.show_preview(false, cx);
        self.view
            .update(cx, |view, cx| view.go_to_line(row, window, cx));
    }

    /// Points at lines of the text, counted from 1.
    pub fn show_lines(&mut self, from: u32, to: u32, cx: &mut Context<Self>) {
        self.show_preview(false, cx);
        self.view
            .update(cx, |view, cx| view.show_lines(from, to, cx));
    }

    /// The lines selected in the text, while that is on show.
    pub fn selected_lines(&self, cx: &App) -> Option<(u32, u32)> {
        if self.previewed {
            return None;
        }
        self.view.read(cx).selected_lines(cx)
    }

    /// What the status bar says of it.
    pub fn status(&self, cx: &App) -> TabStatus {
        if !self.previewed {
            return self.view.read(cx).status(cx);
        }
        TabStatus {
            file_name: Some(self.file_name(cx).to_string()),
            language: self
                .kind
                .is_some_and(Kind::has_text)
                .then(|| language_name(&self.path)),
            ..TabStatus::default()
        }
    }

    fn focus_inner(&self, window: &mut Window, cx: &mut App) {
        let inner = match &self.preview {
            _ if !self.previewed => self.view.focus_handle(cx),
            Some(Preview::Markdown(view)) => view.focus_handle(cx),
            Some(Preview::Picture(_)) | None => return,
        };
        window.focus(&inner, cx);
    }

    /// Files changed: a picture reads its own again.
    fn on_disk(&mut self, event: &DocumentEvent, cx: &mut Context<Self>) {
        if let Some(Preview::Picture(stage)) = &self.preview
            && event.on_disk(|file| file == self.path)
        {
            stage.update(cx, PictureStage::reload);
        }
    }

    /// Makes the preview, when it is on show for the first time.
    fn make_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self
            .kind
            .filter(|_| self.previewed && self.preview.is_none())
        else {
            return;
        };
        // A file from elsewhere gets no more than its own folder.
        let root = if self.path.starts_with(&self.root) {
            self.root.clone()
        } else {
            self.path.parent().unwrap_or(&self.path).to_path_buf()
        };
        let path = self.path.clone();
        self.preview = Some(match kind {
            Kind::Picture | Kind::Drawing => {
                let stage = cx.new(|cx| PictureStage::new(path, cx));
                // The bar shows its size and zoom.
                cx.observe(&stage, |_, _, cx| cx.notify()).detach();
                Preview::Picture(stage)
            }
            Kind::Markdown => {
                let (document, documents) = (self.document, self.documents.clone());
                let view = cx.new(|cx| MarkdownView::new(path, root, document, documents, cx));
                cx.subscribe(&view, |_, _, asks, cx| {
                    let MarkdownAsks::Open(path, line) = asks;
                    cx.emit(FileAsks::Open(path.clone(), *line));
                })
                .detach();
                Preview::Markdown(view)
            }
        });
        if self.focus.is_focused(window) {
            cx.on_next_frame(window, |this, window, cx| this.focus_inner(window, cx));
        }
    }

    /// The bar over a file that has a preview: what it is on the left, the
    /// preview's own buttons and the one that turns it around on the right.
    fn bar(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = self.kind?;
        let shown = self.preview.as_ref().filter(|_| self.previewed);
        let about = match shown {
            Some(Preview::Picture(stage)) => stage.read(cx).about(),
            _ => None,
        };
        let about = about.unwrap_or_else(|| {
            relative_path(&self.root, &self.path).unwrap_or_else(|| self.path.display().to_string())
        });
        let mut controls = match shown {
            Some(Preview::Picture(stage)) => PictureStage::controls(stage, window, cx),
            Some(Preview::Markdown(_)) | None => Vec::new(),
        };
        if kind != Kind::Markdown {
            let (path, words) = (self.path.clone(), "Open in the default app");
            controls.push(
                ui::icon_button("preview-elsewhere", IconName::ExternalLink, words)
                    .on_click(move |_, _, cx| cx.open_with_system(&path))
                    .into_any_element(),
            );
        }
        if kind.has_text() {
            // Another id each way, or a press leaves the old tooltip up.
            let (id, icon, words) = match (self.previewed, kind) {
                (true, _) => ("show-text", IconName::CodeXml, "Show the text"),
                (false, Kind::Markdown) => ("show-preview", IconName::Eye, "Show as Markdown"),
                (false, _) => ("show-preview", IconName::Eye, "Show the picture"),
            };
            controls.push(
                ui::icon_button(id, icon, words)
                    .action(Box::new(TogglePreview))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_preview(window, cx)))
                    .into_any_element(),
            );
        }
        let bar = h_flex()
            .flex_shrink_0()
            // As tall as a chat's header, so that the line under it carries on
            // from the chat beside it.
            .h(size::chat_header())
            .items_center()
            .pl(space::s3())
            .pr(space::s2())
            .gap(space::s1())
            .border_b_1()
            .border_color(color::border_subtle())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(about),
            )
            .children(controls);
        Some(bar.into_any_element())
    }

    /// Shows an agent's notes on the file, from the first on, in place of
    /// those there were.
    pub fn set_notes(&mut self, notes: Vec<FileNote>, cx: &mut Context<Self>) {
        self.notes = Notes::new(notes);
        self.show_note(cx);
    }

    fn step_note(&mut self, back: bool, cx: &mut Context<Self>) {
        if let Some(notes) = &mut self.notes {
            notes.step(back);
        }
        self.show_note(cx);
    }

    fn show_note(&mut self, cx: &mut Context<Self>) {
        if let Some(notes) = &self.notes {
            let line = notes.shown().line;
            self.show_lines(line, line, cx);
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for FilePanel {}
impl EventEmitter<TabActivated> for FilePanel {}
impl EventEmitter<FileAsks> for FilePanel {}

impl Focusable for FilePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for FilePanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "file"
    }

    /// Saved as the file's path relative to the root, and whether its preview
    /// is on show when that isn't what the tab starts with.
    fn dump(&self, cx: &App) -> PanelState {
        let path = self
            .documents
            .read(cx)
            .document(self.document)
            .and_then(|document| relative_path(&self.root, document.path()));
        let mut state = PanelState::new(self.panel_name());
        let mut info = serde_json::json!({ "path": path, "repo": self.root });
        if !self.previewed && self.kind.is_some() {
            info["face"] = "text".into();
        }
        state.info = PanelInfo::panel(info);
        state
    }

    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let document = self.document;
        self.documents
            .update(cx, |documents, _| documents.release(document));
    }
}

impl Render for FilePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.make_preview(window, cx);
        let bar = self.bar(window, cx);
        let face: AnyElement = match self.preview.as_ref().filter(|_| self.previewed) {
            Some(Preview::Picture(stage)) => stage.clone().into_any_element(),
            Some(Preview::Markdown(view)) => view.clone().into_any_element(),
            None => self.view.clone().into_any_element(),
        };
        let notes = self.notes.as_ref().map(|notes| {
            notes_bar(
                notes,
                Box::new(cx.listener(|this, _, _, cx| this.step_note(true, cx))),
                Box::new(cx.listener(|this, _, _, cx| this.step_note(false, cx))),
                Box::new(cx.listener(|this, _, _, cx| {
                    this.notes = None;
                    this.view.update(cx, |view, cx| view.stop_pointing(cx));
                    cx.notify();
                })),
            )
        });
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .children(bar)
            .children(notes)
            .child(div().flex_1().min_h_0().child(face))
    }
}

impl TabPanel for FilePanel {
    fn tab_face(&self, cx: &App) -> (SharedString, AnyElement) {
        let name = self.file_name(cx);
        let icon = crate::ui::file_icon(&name).into_any_element();
        (name, icon)
    }

    fn tab_kind(&self) -> Option<TabKind> {
        Some(TabKind::File(self.document()))
    }
}
