//! Notes an agent left on lines of a file: a bar over the file that steps
//! through them, one line at a time.

use gpui_kit::component::{Icon, IconName, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, Div, FontWeight, Window, div};

use crate::agent_tools::FileNote;
use crate::ui::{Button, color, size, space, text};

/// The notes on a file, and the one on show. Never empty.
pub(crate) struct Notes {
    notes: Vec<FileNote>,
    at: usize,
}

impl Notes {
    /// `None` when there is no note.
    pub(crate) fn new(notes: Vec<FileNote>) -> Option<Self> {
        (!notes.is_empty()).then_some(Self { notes, at: 0 })
    }

    pub(crate) fn shown(&self) -> &FileNote {
        &self.notes[self.at]
    }

    /// Goes on to the next note, or back to the one before, around the end.
    pub(crate) fn step(&mut self, back: bool) {
        let count = self.notes.len();
        self.at = (self.at + if back { count - 1 } else { 1 }) % count;
    }
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The bar for `notes`.
pub(crate) fn notes_bar(notes: &Notes, back: Click, next: Click, close: Click) -> Div {
    let (note, count) = (notes.shown(), notes.notes.len());
    let button = |id: &'static str, icon: IconName, tip: &'static str, click: Click| {
        Button::new(id)
            .icon(icon)
            .xsmall()
            .ghost()
            .tooltip(tip)
            .on_click(click)
    };
    let steps = (count > 1).then(|| {
        h_flex()
            .flex_shrink_0()
            .gap(space::s1())
            .child(format!("{} of {count}", notes.at + 1))
            .child(button(
                "note-back",
                IconName::ChevronUp,
                "Previous note",
                back,
            ))
            .child(button(
                "note-next",
                IconName::ChevronDown,
                "Next note",
                next,
            ))
    });
    h_flex()
        .flex_shrink_0()
        .items_start()
        .gap(space::s2())
        .px(space::s3())
        .py(space::s1())
        .border_b_1()
        .border_color(color::border_subtle())
        .text_size(text::sm())
        .line_height(size::control_xs())
        .text_color(color::text_secondary())
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(space::s2())
                .child(Icon::new(IconName::Bot).size(size::icon_sm()))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text())
                        .child(format!("Line {}", note.line)),
                ),
        )
        .child(div().flex_1().min_w_0().child(note.text.clone()))
        .children(steps)
        .child(button(
            "note-close",
            IconName::Close,
            "Close the notes",
            close,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_stepped_through_around_the_end() {
        assert!(Notes::new(Vec::new()).is_none());
        let note = |line| FileNote {
            line,
            text: "why".to_owned(),
        };
        let mut notes = Notes::new(vec![note(3), note(9)]).expect("notes");
        assert_eq!(notes.shown().line, 3);
        notes.step(false);
        assert_eq!(notes.shown().line, 9);
        notes.step(false);
        assert_eq!(notes.shown().line, 3);
        notes.step(true);
        assert_eq!(notes.shown().line, 9);
    }
}
