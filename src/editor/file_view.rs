//! A file tab: shows one document from [`Documents`] in a syntax-highlighted,
//! read-only code view, and follows it as it reloads. Does no file I/O.
//!
//! The caret's line ends with its inline blame (who last changed it, when,
//! and why), drawn by the editor as an inlay hint from [`LineBlame`].
//!
//! The editor is built the first time the tab is drawn, not when its text
//! arrives: tabs restored behind others cost a background load and nothing
//! more until they are shown. Their blame waits the same way.

use std::cell::RefCell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use files_core::documents::{DocumentId, DocumentState};
use files_core::file_content::{self, Indent};
use gpui_kit::component::input::{
    Editor, EditorState, GutterStyle, LineDecoration, LineDecorationCollection,
    LineDecorationProvider, Position, RopeExt as _,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Div, Entity, FocusHandle, Focusable, FontFeatures, SharedString, Subscription, Window,
    div, relative,
};

use crate::editor::file_view::blame::{BlameHints, BlameNote};
use crate::editor::line_blame::{BlameChanged, LineBlame};
use crate::editor::status_bar::{Caret, TabStatus};
use crate::files::documents::{DocumentEvent, Documents};
use crate::git::repo_store::RepoStore;
use crate::perf;
use crate::ui::{self, color, space};

mod blame;

pub struct FileView {
    id: DocumentId,
    documents: Entity<Documents>,
    /// Built from the first loaded text, then updated in place.
    editor: Option<Entity<EditorState>>,
    /// Stands in for the editor's focus until the text has loaded.
    focus: FocusHandle,
    /// Times the tab from opening to its text on screen (`--features perf`).
    shown: perf::Shown,
    blame: Entity<LineBlame>,
    /// The inline blame is on.
    inline_blame: bool,
    /// The caret's line when last looked at.
    caret_row: Option<u32>,
    /// A line (0-based) to put the caret on once the editor is built.
    pending_row: Option<u32>,
    /// Lines (0-based) to select once the editor is built, without taking
    /// the keyboard.
    pending_lines: Option<(u32, u32)>,
    /// The lines an agent points at, until the caret goes elsewhere.
    pointed: Option<Pointed>,
    /// Shared with the editor's [`BlameHints`].
    note: Rc<RefCell<Option<BlameNote>>>,
    /// How the text indents, worked out when it loads.
    indent: Option<Indent>,
    /// The document text the view last took in, so a reload that read the
    /// same text is spotted without materializing the editor's rope.
    text: Option<Arc<str>>,
    _changes: Subscription,
    _blame_changes: Subscription,
    _caret: Option<Subscription>,
}

impl Focusable for FileView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.editor {
            Some(editor) => editor.read(cx).focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl FileView {
    pub fn new(
        id: DocumentId,
        documents: Entity<Documents>,
        repo: Entity<RepoStore>,
        root: PathBuf,
        inline_blame: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let path = documents
            .read(cx)
            .document(id)
            .map(|document| document.path().to_path_buf())
            .unwrap_or_default();
        let blame = cx.new(|cx| LineBlame::new(path, root, repo, cx));
        let blame_changes = cx.subscribe(&blame, |this, _, _: &BlameChanged, cx| {
            this.update_note(cx);
        });
        let changes = cx.subscribe_in(&documents, window, move |this, _, event, window, cx| {
            if matches!(event, DocumentEvent::Changed(changed) if *changed == id) {
                this.sync(window, cx);
            }
        });
        let shown = perf::Shown::default();
        shown.start(
            || {
                let path = documents.read(cx).document(id).map(|doc| doc.path());
                format!(
                    "open {}",
                    path.unwrap_or(std::path::Path::new("?")).display()
                )
            },
            std::time::Instant::now(),
        );
        let mut this = Self {
            id,
            documents,
            editor: None,
            focus: cx.focus_handle(),
            shown,
            blame,
            inline_blame,
            caret_row: None,
            pending_row: None,
            pending_lines: None,
            pointed: None,
            note: Rc::new(RefCell::new(None)),
            indent: None,
            text: None,
            _changes: changes,
            _blame_changes: blame_changes,
            _caret: None,
        };
        this.sync(window, cx);
        this
    }

    /// The text on show, once loaded (and before the tab was first drawn,
    /// the text it will show).
    #[cfg(test)]
    pub fn text(&self, cx: &App) -> Option<String> {
        match &self.editor {
            Some(editor) => Some(editor.read(cx).value().to_string()),
            None => self.text.as_deref().map(str::to_owned),
        }
    }

    /// Puts the caret at the start of line `row` (0-based), for tests.
    #[cfg(test)]
    pub fn set_caret(&mut self, row: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(row, 0), window, cx)
            });
        }
    }

    /// Puts the caret at the start of line `row` (0-based) and scrolls it
    /// into view: now if the text is on show, else once it is.
    pub fn go_to_line(&mut self, row: u32, window: &mut Window, cx: &mut Context<Self>) {
        match &self.editor {
            Some(editor) => editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(row, 0), window, cx);
            }),
            None => self.pending_row = Some(row),
        }
        cx.notify();
    }

    /// Selects lines `from` to `to` (from 1) and scrolls to them, without
    /// taking the keyboard: now if the text is on show, else once it is. One
    /// line gets the caret only.
    pub fn show_lines(&mut self, from: u32, to: u32, cx: &mut Context<Self>) {
        let (from, to) = (from.saturating_sub(1), to.saturating_sub(1));
        match self.editor.clone() {
            Some(editor) => self.point_at(&editor, from, to, cx),
            None => {
                self.pending_row = None;
                self.pending_lines = Some((from, to));
            }
        }
        cx.notify();
    }

    /// Takes the band off the lines [`Self::show_lines`] pointed at.
    pub fn stop_pointing(&mut self, cx: &mut Context<Self>) {
        self.pending_lines = None;
        if let Some(pointed) = self.pointed.take() {
            pointed.band.dispose(cx);
        }
    }

    /// The first and last line (from 1) of what is selected, if anything is.
    pub fn selected_lines(&self, cx: &App) -> Option<(u32, u32)> {
        let editor = self.editor.as_ref()?.read(cx);
        let selected = editor.selected_range();
        if selected.is_empty() {
            return None;
        }
        let text = editor.text();
        let (from, to) = (
            text.offset_to_point(selected.start),
            text.offset_to_point(selected.end),
        );
        // A selection that ends where a line starts doesn't have that line.
        let last = to.row - usize::from(to.column == 0 && to.row > from.row);
        Some((from.row as u32 + 1, last as u32 + 1))
    }

    /// What the status bar shows for this tab: the caret and selection
    /// once the text is on show, and the file's encoding, line endings,
    /// indentation and language.
    pub fn status(&self, cx: &App) -> TabStatus {
        let document = self.documents.read(cx).document(self.id);
        let language = document.map(|document| file_content::language_name(document.path()));
        let file_name = document
            .as_ref()
            .and_then(|document| document.path().file_name().and_then(|n| n.to_str()))
            .map(|s| s.to_owned());
        let Some(DocumentState::Ready {
            encoding,
            line_ending,
            ..
        }) = document.map(|document| document.state())
        else {
            return TabStatus {
                file_name,
                language,
                ..TabStatus::default()
            };
        };
        let caret = self.editor.as_ref().map(|editor| {
            let editor = editor.read(cx);
            let text = editor.text();
            let cursor = editor.cursor();
            let line = text.offset_to_point(cursor).row;
            let column = text.slice(text.line_start_offset(line)..cursor).len_chars();
            let selections = editor.selections().len();
            let selected = editor.selected_range();
            Caret {
                line: line as u32 + 1,
                column: column as u32 + 1,
                selected: text.slice(selected).len_chars(),
                selections,
            }
        });
        TabStatus {
            file_name,
            caret,
            indent: self.indent,
            encoding: Some(*encoding),
            line_ending: Some(*line_ending),
            language,
        }
    }

    /// Brings the view up to date with the document's text. The editor
    /// itself is built on the first draw ([`Self::build_editor`]).
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let documents = self.documents.read(cx);
        let Some(document) = documents.document(self.id) else {
            return;
        };
        let DocumentState::Ready { text, .. } = document.state() else {
            cx.notify();
            return;
        };
        // A reload that read the same text (a save that changed nothing, a
        // touch): nothing to redo. One memcmp, no rope, indent scan or blame.
        if self
            .text
            .as_ref()
            .is_some_and(|shown| Arc::ptr_eq(shown, text) || **shown == **text)
        {
            return;
        }
        let text = text.clone();
        let label = document.path().display().to_string();
        self.text = Some(text.clone());
        self.indent = file_content::detect_indent(&text);
        self.blame
            .update(cx, |blame, cx| blame.set_text(text.clone(), cx));
        if let Some(editor) = &self.editor {
            // `set_value` scrolls to the top, so put the scroll position back.
            perf::span(
                || format!("reload editor {label}"),
                || {
                    editor.update(cx, |editor, cx| {
                        let scroll = editor.scroll_offset();
                        editor.set_value(text, window, cx);
                        editor.set_scroll_offset(scroll, cx);
                    })
                },
            );
        } else {
            // Build the editor after this update, never inside a draw: the
            // first file of a session used to pause the whole frame here.
            cx.defer_in(window, |this, window, cx| {
                if this.editor.is_none() && this.text.is_some() {
                    this.build_editor(window, cx);
                    cx.notify();
                }
            });
        }
        cx.notify();
    }

    /// Builds the editor over the loaded text: the tab is being drawn for
    /// the first time since its text arrived.
    fn build_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorState>> {
        let text = self.text.clone()?;
        let path = self
            .documents
            .read(cx)
            .document(self.id)?
            .path()
            .to_path_buf();
        let language = file_content::language_for(&path).into_owned();
        let hints = Rc::new(BlameHints(self.note.clone()));
        let editor = perf::span(
            || format!("build editor {}", path.display()),
            || {
                cx.new(|cx| {
                    let mut editor = EditorState::new(window, cx)
                        .language(language)
                        .default_value(text);
                    perf::span(
                        || "highlighter factory".into(),
                        || editor.set_highlighter_factory(crate::editor::highlight::factory(), cx),
                    );
                    editor.lsp_mut().inlay_hint_provider = Some(hints);
                    editor
                })
            },
        );
        // The placeholder held focus until now; hand it on once this frame
        // is done, so the caret lands in the editor.
        if self.focus.is_focused(window) {
            let handle = editor.read(cx).focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&handle, cx));
        }
        self._caret = Some(cx.observe(&editor, |this, editor, cx| {
            this.follow_caret(cx);
            let selected = editor.read(cx).selected_range();
            if let Some(pointed) = this.pointed.take_if(|pointed| pointed.selected != selected) {
                pointed.band.dispose(cx);
            }
        }));
        if let Some(row) = self.pending_row.take() {
            editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(row, 0), window, cx);
            });
        }
        if let Some((from, to)) = self.pending_lines.take() {
            self.point_at(&editor, from, to, cx);
        }
        self.editor = Some(editor.clone());
        if self.inline_blame {
            self.blame.update(cx, |blame, cx| blame.activate(cx));
        }
        self.follow_caret(cx);
        Some(editor)
    }

    /// Selects lines `from` to `to` (from 0), and puts a band over them: what
    /// is selected only shows in the tab that has the keyboard.
    fn point_at(
        &mut self,
        editor: &Entity<EditorState>,
        from: u32,
        to: u32,
        cx: &mut Context<Self>,
    ) {
        self.stop_pointing(cx);
        self.pointed = Some(editor.update(cx, |editor, cx| {
            let text = editor.text();
            let last = text.lines_len().saturating_sub(1);
            let (from, to) = ((from as usize).min(last), (to as usize).min(last));
            let start = text.line_start_offset(from);
            let end = if from == to {
                start
            } else {
                text.line_end_offset(to)
            };
            editor.set_selected_range(start..end, cx);
            Pointed {
                selected: editor.selected_range(),
                band: editor.create_line_decorations_collection(Rc::new(Band(from..to + 1)), cx),
            }
        }));
    }
}

/// Lines an agent points at.
struct Pointed {
    /// What was selected for it.
    selected: Range<usize>,
    band: LineDecorationCollection,
}

/// A band over some lines, from 0.
struct Band(Range<usize>);

impl LineDecorationProvider for Band {
    fn line_decorations(&self, rows: Range<usize>, _: &App) -> Vec<LineDecoration> {
        (self.0.start.max(rows.start)..self.0.end.min(rows.end))
            .map(|row| LineDecoration::new(row).with_background(color::hover().into()))
            .collect()
    }
}

impl Render for FileView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self
            .documents
            .read(cx)
            .document(self.id)
            .map(|document| document.state());
        // Until the editor exists, `focus` stands in for it, so it has to be
        // in the tree too.
        let placeholder = |note: Div| note.track_focus(&self.focus).into_any_element();
        match (state, &self.editor) {
            (Some(DocumentState::Failed(message)), _) => {
                placeholder(ui::note_error(SharedString::from(message.clone())))
            }
            (Some(DocumentState::Ready { .. }), Some(editor)) => {
                let (line_height, ligatures) =
                    crate::ui::runtime::with(|runtime| (runtime.line_height, runtime.ligatures));
                let mut view = Editor::new(editor)
                    .appearance(false)
                    .readonly(true)
                    .size_full()
                    .gutter_style(
                        GutterStyle::default()
                            .with_line_number_color(crate::ui::color::line_number().into()),
                    )
                    .line_height(relative(line_height));
                if !ligatures {
                    view = view.font_features(FontFeatures::disable_ligatures());
                }
                div()
                    .size_full()
                    .pt(space::s1())
                    .child(view)
                    .children(self.shown.element())
                    .into_any_element()
            }
            _ => placeholder(ui::note("Loading…")),
        }
    }
}
