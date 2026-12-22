//! A few lines of a made-up terminal, drawn as a real one draws them: how
//! the chosen fonts look.

use gpui_kit::prelude::*;
use gpui_kit::{Div, Window, canvas, div};
use terminal::{Frame, Ink, Segment, Style};

use super::grid::{self, Cell};
use crate::ui::color;
use crate::ui::tokens::{radius, terminal as look};

const BLACK: Ink = Ink::Theme(0);
const GREEN: Ink = Ink::Theme(2);
const YELLOW: Ink = Ink::Theme(3);
const BLUE: Ink = Ink::Theme(4);

/// The preview, as wide as its place.
pub(crate) fn preview(window: &Window) -> Div {
    let cell = Cell::measure(window);
    let frame = sample();
    let height = cell.height * frame.rows.len() as f32;
    div()
        .p(look::preview_padding())
        .overflow_hidden()
        .rounded(radius::LG)
        .border_1()
        .border_color(color::separator())
        .bg(color::window_opaque())
        .child(
            canvas(
                |_, _, _| (),
                move |area, (), window, cx| {
                    grid::paint(&frame, &cell, area, false, "", window, cx);
                },
            )
            .w_full()
            .h(height),
        )
}

/// A prompt with a command, and what the command printed.
fn sample() -> Frame {
    let rows = vec![
        line(&[
            (" \u{f07b}  openAE ", BLACK, BLUE),
            ("\u{e0b0}", BLUE, GREEN),
            (" \u{e0a0} main ", BLACK, GREEN),
            ("\u{e0b0}", GREEN, Ink::Background),
            (" cargo test", Ink::Foreground, Ink::Background),
        ]),
        line(&[
            ("\u{f00c}  217 passed", GREEN, Ink::Background),
            ("   \u{f071}  0 warnings", YELLOW, Ink::Background),
            ("   \u{f017}  7.2s", Ink::Foreground, Ink::Background),
        ]),
    ];
    Frame {
        rows,
        selection: Vec::new(),
        cursor: None,
        offset: 0,
        history: 0,
        mouse: false,
    }
}

/// A row of pieces, each with its color and the one behind it.
fn line(pieces: &[(&str, Ink, Ink)]) -> Vec<Segment> {
    let mut column = 0;
    pieces
        .iter()
        .map(|(text, ink, paper)| {
            let cells = text.chars().count();
            let start = column;
            column += cells;
            Segment {
                column: start,
                cells,
                text: (*text).to_owned(),
                wide: false,
                style: Style {
                    ink: *ink,
                    paper: *paper,
                    bold: false,
                    italic: false,
                    dim: false,
                    underline: false,
                    strike: false,
                },
            }
        })
        .collect()
}
