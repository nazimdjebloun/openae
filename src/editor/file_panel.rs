//! A file tab in the dock: wraps a [`FileView`] so the dock can hold it, and
//! keeps the document open in [`Documents`] for as long as the tab is there.
//! The same file open in two panes is two panels sharing one document.

use std::path::PathBuf;

use crate::tab::{TabKind, TabPanel};
use files_core::documents::DocumentId;
use gpui_kit::AnyElement;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Window, div,
};
use projects::state::relative_path;

use crate::agent_tools::FileNote;
use crate::editor::file_view::FileView;
use crate::editor::notes::{Notes, notes_bar};
use crate::files::documents::Documents;
use crate::git::repo_store::RepoStore;
use crate::tab::TabActivated;

pub struct FilePanel {
    document: DocumentId,
    documents: Entity<Documents>,
    /// The project root, so a saved layout names the file relative to it.
    root: PathBuf,
    view: Entity<FileView>,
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
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, window, cx| {
                let inner = this.view.focus_handle(cx);
                window.focus(&inner, cx);
            }),
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
        ];
        Self {
            document,
            documents,
            root,
            view,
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
            self.view
                .update(cx, |view, cx| view.show_lines(line, line, cx));
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for FilePanel {}
impl EventEmitter<TabActivated> for FilePanel {}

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

    /// Saved as the file's path relative to the root.
    fn dump(&self, cx: &App) -> PanelState {
        let path = self
            .documents
            .read(cx)
            .document(self.document)
            .and_then(|document| relative_path(&self.root, document.path()));
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(serde_json::json!({ "path": path, "repo": self.root }));
        state
    }

    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let document = self.document;
        self.documents
            .update(cx, |documents, _| documents.release(document));
    }
}

impl Render for FilePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            .children(notes)
            .child(div().flex_1().min_h_0().child(self.view.clone()))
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
