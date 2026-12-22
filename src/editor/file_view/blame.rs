//! The caret line's inline blame: worked out from [`LineBlame`] as the
//! caret moves, and drawn by the editor as an inlay hint.
//!
//! [`LineBlame`]: crate::editor::line_blame::LineBlame

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use git::CommitId;
use gpui_kit::component::input::{InlayHintProvider, Position, Rope, RopeExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{App, Task, Window};
use lsp_types::{InlayHint, InlayHintLabel};

use super::FileView;
use crate::editor::line_blame::LineOrigin;
use crate::when::{ago, unix_now};

/// The inline blame on show: its line and its text.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct BlameNote {
    row: u32,
    label: String,
}

/// Hands the editor the inline blame as an inlay hint at the end of its
/// line. The view sets the note; the editor asks after a refresh.
pub(super) struct BlameHints(pub(super) Rc<RefCell<Option<BlameNote>>>);

impl InlayHintProvider for BlameHints {
    fn inlay_hints(
        &self,
        text: &Rope,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Task<anyhow::Result<Vec<InlayHint>>> {
        let hint = self.0.borrow().as_ref().map(|note| {
            // After the line's last character, before a `\r` if it has one.
            let line = text.slice_line(note.row as usize);
            let mut end = line.len_chars();
            if end > 0 && line.char(end - 1) == '\r' {
                end -= 1;
            }
            InlayHint {
                position: Position::new(note.row, end as u32),
                label: InlayHintLabel::String(note.label.clone()),
                kind: None,
                text_edits: None,
                tooltip: None,
                padding_left: None,
                padding_right: None,
                data: None,
            }
        });
        Task::ready(Ok(hint.into_iter().collect()))
    }
}

/// The inline blame's text for a line from `origin`.
fn blame_label(origin: &LineOrigin, now: i64) -> String {
    /// Space between the code and the note.
    const GAP: &str = "      ";
    /// Longer subjects are cut, so the note stays one glance long.
    const SUBJECT_CHARS: usize = 72;
    match origin {
        LineOrigin::Commit {
            author,
            seconds,
            subject,
            ..
        } => {
            let subject = match subject.char_indices().nth(SUBJECT_CHARS) {
                Some((cut, _)) => format!("{}…", &subject[..cut]),
                None => subject.clone(),
            };
            format!("{GAP}{author}, {} · {subject}", ago(now - seconds))
        }
        LineOrigin::Uncommitted => format!("{GAP}Not committed yet"),
    }
}

impl FileView {
    /// The inline blame on show, for tests: its line (0-based) and its text
    /// without the gap before it.
    #[cfg(test)]
    pub fn blame_note(&self) -> Option<(u32, String)> {
        let note = self.note.borrow();
        note.as_ref()
            .map(|note| (note.row, note.label.trim_start().to_owned()))
    }

    /// Turns the inline blame on or off.
    pub fn set_inline_blame(&mut self, on: bool, cx: &mut Context<Self>) {
        self.inline_blame = on;
        if on && self.editor.is_some() {
            self.blame.update(cx, |blame, cx| blame.activate(cx));
        }
        self.update_note(cx);
    }

    /// The commit that last changed the caret's line, if it is committed.
    pub fn line_commit(&self, cx: &App) -> Option<CommitId> {
        let row = self.editor.as_ref()?.read(cx).cursor_position().line;
        match self.blame.read(cx).line(row as usize)? {
            LineOrigin::Commit { id, .. } => Some(id),
            LineOrigin::Uncommitted => None,
        }
    }

    /// [`Self::line_commit`], once the blame is worked out: with the inline
    /// blame off it hasn't been read yet, so this reads it first.
    pub fn line_commit_when_ready(&mut self, cx: &mut Context<Self>) -> Task<Option<CommitId>> {
        if let Some(commit) = self.line_commit(cx) {
            return Task::ready(Some(commit));
        }
        let settled = self.blame.update(cx, |blame, cx| blame.settled(cx));
        cx.spawn(async move |this, cx| {
            settled.await;
            this.read_with(cx, |this, cx| this.line_commit(cx))
                .ok()
                .flatten()
        })
    }

    /// Follows the caret to another line.
    pub(super) fn follow_caret(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let row = editor.read(cx).cursor_position().line;
        if self.caret_row != Some(row) {
            self.caret_row = Some(row);
            self.update_note(cx);
        }
    }

    /// Works out the inline blame for the caret's line, and has the editor
    /// draw it again when it changed.
    pub(super) fn update_note(&mut self, cx: &mut Context<Self>) {
        let note = if self.inline_blame {
            self.caret_row.and_then(|row| {
                let origin = self.blame.read(cx).line(row as usize)?;
                Some(BlameNote {
                    row,
                    label: blame_label(&origin, unix_now()),
                })
            })
        } else {
            None
        };
        if *self.note.borrow() == note {
            return;
        }
        *self.note.borrow_mut() = note;
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.refresh(cx));
        }
    }
}
