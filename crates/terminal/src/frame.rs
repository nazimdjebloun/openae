//! The screen at one moment, as runs of same-looking text ready to draw.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape as Shape, NamedColor};

/// A color as the program asked for it. The first sixteen are the theme's to
/// choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    /// The terminal's text color.
    Foreground,
    /// The terminal's background: nothing to draw.
    Background,
    /// One of the sixteen theme colors: black, red, green, yellow, blue,
    /// magenta, cyan, white, then their bright forms.
    Theme(u8),
    /// Exactly this red, green and blue.
    Exact([u8; 3]),
}

/// How a run of text looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    /// The text's color.
    pub ink: Ink,
    /// The color behind it.
    pub paper: Ink,
    /// Bold.
    pub bold: bool,
    /// Italic.
    pub italic: bool,
    /// Fainter than usual.
    pub dim: bool,
    /// Underlined.
    pub underline: bool,
    /// Struck through.
    pub strike: bool,
}

/// Text in one style, starting at a column. Every character is one cell
/// wide, unless `wide`: then it is a single character two cells wide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// The first cell.
    pub column: usize,
    /// How many cells it covers.
    pub cells: usize,
    /// The characters, with any marks that combine with them.
    pub text: String,
    /// A character two cells wide.
    pub wide: bool,
    /// How it looks.
    pub style: Style,
}

/// The selected cells of one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedSpan {
    /// The row in the view.
    pub row: usize,
    /// The first selected cell.
    pub start: usize,
    /// The cell after the last selected one.
    pub end: usize,
}

/// What the cursor looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    /// A filled cell.
    Block,
    /// A line under the cell.
    Underline,
    /// A line before the cell.
    Beam,
}

/// The cursor, when it is in view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// Its cell.
    pub column: usize,
    /// Its row in the view.
    pub row: usize,
    /// On a character two cells wide.
    pub wide: bool,
    /// How it looks.
    pub shape: CursorShape,
}

/// The screen at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The rows in view, top to bottom. Blank cells are left out.
    pub rows: Vec<Vec<Segment>>,
    /// What is selected.
    pub selection: Vec<SelectedSpan>,
    /// The cursor, unless it is hidden or scrolled away.
    pub cursor: Option<Cursor>,
    /// How far the view is scrolled up from the bottom.
    pub offset: usize,
    /// Lines above the screen.
    pub history: usize,
    /// The program takes the mouse itself.
    pub mouse: bool,
}

impl Frame {
    pub(crate) fn of<T: EventListener>(term: &Term<T>) -> Self {
        let content = term.renderable_content();
        let screen = term.screen_lines();
        let offset = content.display_offset;
        let below = i32::try_from(offset).unwrap_or(0);
        let mut rows = vec![Vec::new(); screen];
        let mut selection: Vec<SelectedSpan> = Vec::new();
        for indexed in content.display_iter {
            let row = usize::try_from(indexed.point.line.0 + below).ok();
            let Some(row) = row.filter(|row| *row < screen) else {
                continue;
            };
            let column = indexed.point.column.0;
            if content
                .selection
                .is_some_and(|range| range.contains(indexed.point))
            {
                match selection.last_mut() {
                    Some(span) if span.row == row && span.end == column => span.end += 1,
                    _ => selection.push(SelectedSpan {
                        row,
                        start: column,
                        end: column + 1,
                    }),
                }
            }
            add_cell(&mut rows[row], column, indexed.cell, content.colors);
        }
        for row in &mut rows {
            trim(row);
        }
        let cursor = cursor_shape(content.cursor.shape).and_then(|shape| {
            let point = content.cursor.point;
            let row = usize::try_from(point.line.0 + below).ok();
            Some(Cursor {
                column: point.column.0,
                row: row.filter(|row| *row < screen)?,
                wide: term.grid()[point].flags.contains(Flags::WIDE_CHAR),
                shape,
            })
        });
        Self {
            rows,
            selection,
            cursor,
            offset,
            history: term.history_size(),
            mouse: content.mode.intersects(TermMode::MOUSE_MODE),
        }
    }
}

fn cursor_shape(shape: Shape) -> Option<CursorShape> {
    match shape {
        Shape::Block | Shape::HollowBlock => Some(CursorShape::Block),
        Shape::Underline => Some(CursorShape::Underline),
        Shape::Beam => Some(CursorShape::Beam),
        Shape::Hidden => None,
    }
}

/// Adds a cell to its row: to the last run when it looks the same.
fn add_cell(row: &mut Vec<Segment>, column: usize, cell: &Cell, colors: &Colors) {
    if cell
        .flags
        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
    {
        return;
    }
    let style = style(cell, colors);
    let wide = cell.flags.contains(Flags::WIDE_CHAR);
    let character = if cell.flags.contains(Flags::HIDDEN) || cell.c.is_control() {
        ' '
    } else {
        cell.c
    };
    let marks = cell.zerowidth().unwrap_or_default();
    match row.last_mut() {
        Some(last)
            if !wide && !last.wide && last.style == style && last.column + last.cells == column =>
        {
            last.cells += 1;
            last.text.push(character);
            last.text.extend(marks);
        }
        _ => {
            let mut text = String::from(character);
            text.extend(marks);
            row.push(Segment {
                column,
                cells: if wide { 2 } else { 1 },
                text,
                wide,
                style,
            });
        }
    }
}

/// Drops the blank ends of runs that would draw nothing there.
fn trim(row: &mut Vec<Segment>) {
    row.retain_mut(|segment| {
        let style = segment.style;
        if style.paper == Ink::Background && !style.underline && !style.strike {
            let kept = segment.text.trim_end_matches(' ').len();
            segment.cells -= segment.text.len() - kept;
            segment.text.truncate(kept);
        }
        !segment.text.is_empty()
    });
}

fn style(cell: &Cell, colors: &Colors) -> Style {
    let flags = cell.flags;
    let (mut ink, mut paper) = (color(cell.fg, colors), color(cell.bg, colors));
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut ink, &mut paper);
    }
    Style {
        ink,
        paper,
        bold: flags.contains(Flags::BOLD),
        italic: flags.contains(Flags::ITALIC),
        dim: flags.contains(Flags::DIM),
        underline: flags.intersects(Flags::ALL_UNDERLINES) || cell.hyperlink().is_some(),
        strike: flags.contains(Flags::STRIKEOUT),
    }
}

fn color(color: Color, colors: &Colors) -> Ink {
    // A program may have changed what an index means.
    let changed = |index: usize| colors[index].map(|rgb| Ink::Exact([rgb.r, rgb.g, rgb.b]));
    match color {
        Color::Spec(rgb) => Ink::Exact([rgb.r, rgb.g, rgb.b]),
        Color::Indexed(index) => changed(usize::from(index)).unwrap_or_else(|| indexed(index)),
        Color::Named(name) => changed(name as usize).unwrap_or_else(|| named(name)),
    }
}

fn named(name: NamedColor) -> Ink {
    match name {
        NamedColor::Background => Ink::Background,
        NamedColor::DimBlack => Ink::Theme(0),
        NamedColor::DimRed => Ink::Theme(1),
        NamedColor::DimGreen => Ink::Theme(2),
        NamedColor::DimYellow => Ink::Theme(3),
        NamedColor::DimBlue => Ink::Theme(4),
        NamedColor::DimMagenta => Ink::Theme(5),
        NamedColor::DimCyan => Ink::Theme(6),
        NamedColor::DimWhite => Ink::Theme(7),
        name if (name as usize) < 16 => Ink::Theme(name as u8),
        _ => Ink::Foreground,
    }
}

/// The 256-color palette: the theme's sixteen, a 6×6×6 cube, then greys.
fn indexed(index: u8) -> Ink {
    match index {
        0..16 => Ink::Theme(index),
        16..232 => {
            let level = |step: u8| if step == 0 { 0 } else { 55 + step * 40 };
            let index = index - 16;
            Ink::Exact([level(index / 36), level(index / 6 % 6), level(index % 6)])
        }
        232.. => Ink::Exact([8 + (index - 232) * 10; 3]),
    }
}
