//! Drawing a terminal's screen: a fixed grid of cells, each run of
//! same-looking text shaped once and placed on its column.

use gpui_kit::{
    App, Bounds, Font, FontFeatures, FontStyle, FontWeight, Hsla, Pixels, Point, Rgba,
    SharedString, StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, fill, font,
    outline, point, px, size,
};
use terminal::{Cursor, CursorShape, Frame, GridSize, Ink, Segment, Style};

use super::icons;
use crate::ui::tokens::terminal as look;
use crate::ui::{color, fonts, size};

/// The size of a cell and the font that fills it.
#[derive(Clone)]
pub(super) struct Cell {
    pub(super) width: Pixels,
    pub(super) height: Pixels,
    font: Font,
    /// The font icons come from. Drawn with by name rather than left as a
    /// fallback: Windows looks for those among installed fonts only.
    icons: Font,
    font_size: Pixels,
}

impl Cell {
    /// The code font at the size the user reads code in. Rows are as high as
    /// the font itself, not the editor's line height: boxes that programs
    /// draw out of characters must close.
    pub(super) fn measure(window: &Window) -> Self {
        let font = Font {
            // Ligatures would pull characters off their columns.
            features: FontFeatures::disable_ligatures(),
            ..font(fonts::code())
        };
        let font_size = px(crate::ui::runtime::with(|runtime| runtime.code_font_size));
        let system = window.text_system();
        let id = system.resolve_font(&font);
        let whole = |length: Pixels| {
            let scale = window.scale_factor();
            px((f32::from(length) * scale).round().max(1.) / scale)
        };
        let width = system
            .advance(id, font_size, 'm')
            .map_or(font_size * 0.6, |advance| advance.width);
        let descent = f32::from(system.descent(id, font_size)).abs();
        Self {
            width: whole(width),
            height: whole(system.ascent(id, font_size) + px(descent)),
            font,
            icons: gpui_kit::font(fonts::icons()),
            font_size,
        }
    }

    /// How many cells fit in `area`.
    pub(super) fn grid(&self, area: Bounds<Pixels>) -> GridSize {
        let count = |room: Pixels, cell: Pixels| (room / cell).floor().clamp(0., 1000.) as u16;
        let pixels = |length: Pixels| f32::from(length).round().max(1.) as u16;
        GridSize {
            cell_width: pixels(self.width),
            cell_height: pixels(self.height),
            ..GridSize::new(
                count(area.size.width, self.width),
                count(area.size.height, self.height),
            )
        }
    }

    /// The cell at `position`, kept inside the grid, and whether its right
    /// half was hit.
    pub(super) fn at(
        &self,
        position: Point<Pixels>,
        area: Bounds<Pixels>,
        grid: GridSize,
    ) -> (usize, usize, bool) {
        let across = ((position.x - area.origin.x) / self.width).max(0.);
        let down = ((position.y - area.origin.y) / self.height).max(0.);
        let last_column = usize::from(grid.columns) - 1;
        let last_row = usize::from(grid.rows) - 1;
        let column = across.floor() as usize;
        (
            column.min(last_column),
            (down.floor() as usize).min(last_row),
            column > last_column || across.fract() >= 0.5,
        )
    }

    /// The bounds of `cells` cells from a column of a row.
    fn cells(
        &self,
        area: Bounds<Pixels>,
        row: usize,
        column: usize,
        cells: usize,
    ) -> Bounds<Pixels> {
        Bounds::new(
            point(
                area.origin.x + self.width * column as f32,
                area.origin.y + self.height * row as f32,
            ),
            size(self.width * cells as f32, self.height),
        )
    }

    /// Where the cursor's cell is.
    pub(super) fn cursor(&self, area: Bounds<Pixels>, cursor: Cursor) -> Bounds<Pixels> {
        let cells = if cursor.wide { 2 } else { 1 };
        self.cells(area, cursor.row, cursor.column, cells)
    }

    #[allow(clippy::too_many_arguments)]
    fn write(
        &self,
        text: impl Into<SharedString>,
        style: Style,
        ink: Hsla,
        cells: Option<Pixels>,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let text = text.into();
        let run = TextRun {
            len: text.len(),
            font: Font {
                weight: if style.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                style: if style.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
                ..self.font.clone()
            },
            color: ink,
            background_color: None,
            underline: style.underline.then(|| UnderlineStyle {
                thickness: size::hairline(),
                color: Some(ink),
                wavy: false,
            }),
            strikethrough: style.strike.then(|| StrikethroughStyle {
                thickness: size::hairline(),
                color: Some(ink),
            }),
        };
        let line = window
            .text_system()
            .shape_line(text, self.font_size, &[run], cells);
        // A glyph that can't be drawn leaves its cell empty.
        let _ = line.paint(origin, self.height, TextAlign::Left, None, window, cx);
    }

    /// Draws the icons of `text`, which starts at a column of a row and has
    /// `cells` cells for each character.
    #[allow(clippy::too_many_arguments)]
    fn draw_icons(
        &self,
        frame: &Frame,
        text: &str,
        (row, column): (usize, usize),
        cells: usize,
        ink: Hsla,
        area: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for (index, icon) in icons::placed(text).filter(|(_, icon)| icons::is_icon(*icon)) {
            let column = column + index * cells;
            let bounds = self.cells(area, row, column, cells);
            if icons::paint_shape(icon, bounds, ink, window) {
                continue;
            }
            let system = window.text_system();
            let id = system.resolve_font(&self.icons);
            let (left, width) = system
                .typographic_bounds(id, self.font_size, icon)
                .map_or((px(0.), bounds.size.width), |ink| {
                    (ink.origin.x, ink.size.width)
                });
            let blank = is_blank(frame, row, column + cells);
            let (scale, inset) = icons::fit(width, bounds.size.width, blank);
            let text = SharedString::from(icon.to_string());
            let run = TextRun {
                len: text.len(),
                font: self.icons.clone(),
                color: ink,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let origin = point(bounds.origin.x + inset - left * scale, bounds.origin.y);
            let line = system.shape_line(text, self.font_size * scale, &[run], None);
            // As above.
            let _ = line.paint(origin, self.height, TextAlign::Left, None, window, cx);
        }
    }
}

/// Draws `frame` in `area`. `composing` is text an input method is still
/// putting together at the cursor.
pub(super) fn paint(
    frame: &Frame,
    cell: &Cell,
    area: Bounds<Pixels>,
    focused: bool,
    composing: &str,
    window: &mut Window,
    cx: &mut App,
) {
    for (row, segments) in frame.rows.iter().enumerate() {
        for segment in segments {
            if let Some(paper) = paper(segment.style) {
                let bounds = cell.cells(area, row, segment.column, segment.cells);
                window.paint_quad(fill(bounds, paper));
            }
        }
    }
    for span in &frame.selection {
        let bounds = cell.cells(area, span.row, span.start, span.end - span.start);
        window.paint_quad(fill(bounds, color::selection()));
    }
    let cursor = frame.cursor.filter(|_| composing.is_empty());
    if let Some(cursor) = cursor {
        paint_cursor(cell, area, cursor, focused, window);
    }
    for (row, segments) in frame.rows.iter().enumerate() {
        for segment in segments {
            if segment.text.trim().is_empty() && !segment.style.underline && !segment.style.strike {
                continue;
            }
            let origin = cell.cells(area, row, segment.column, 1).origin;
            // A wide character sits in its two cells as its font draws it.
            let width = (!segment.wide).then_some(cell.width);
            let ink = ink(segment.style);
            if !segment.text.contains(icons::is_icon) {
                let text = segment.text.clone();
                cell.write(text, segment.style, ink, width, origin, window, cx);
                continue;
            }
            let text = icons::without_icons(&segment.text);
            cell.write(text, segment.style, ink, width, origin, window, cx);
            let start = (row, segment.column);
            let cells = if segment.wide { 2 } else { 1 };
            cell.draw_icons(frame, &segment.text, start, cells, ink, area, window, cx);
        }
    }
    // The character under a solid cursor, in the color behind the text.
    if let Some(cursor) = cursor
        && focused
        && cursor.shape == CursorShape::Block
        && let Some((text, style)) = under(frame, cursor)
    {
        let style = Style {
            underline: false,
            strike: false,
            ..style
        };
        let origin = cell.cursor(area, cursor).origin;
        let ink = color::window_opaque().into();
        if text.contains(icons::is_icon) {
            let start = (cursor.row, cursor.column);
            let cells = if cursor.wide { 2 } else { 1 };
            cell.draw_icons(frame, &text, start, cells, ink, area, window, cx);
        } else {
            cell.write(text, style, ink, None, origin, window, cx);
        }
    }
    if !composing.is_empty()
        && let Some(cursor) = frame.cursor
    {
        let bounds = cell.cursor(area, cursor);
        let style = Style {
            ink: Ink::Foreground,
            paper: Ink::Background,
            bold: false,
            italic: false,
            dim: false,
            underline: true,
            strike: false,
        };
        let ink = color::text().into();
        cell.write(
            composing.to_owned(),
            style,
            ink,
            None,
            bounds.origin,
            window,
            cx,
        );
    }
}

fn paint_cursor(
    cell: &Cell,
    area: Bounds<Pixels>,
    cursor: Cursor,
    focused: bool,
    window: &mut Window,
) {
    let bounds = cell.cursor(area, cursor);
    let shade = color::terminal_cursor();
    let quad = match cursor.shape {
        _ if !focused => outline(
            bounds,
            color::text_tertiary(),
            gpui_kit::BorderStyle::default(),
        )
        .border_widths(size::hairline()),
        CursorShape::Block => fill(bounds, shade),
        CursorShape::Beam => fill(
            Bounds::new(bounds.origin, size(look::stroke(), bounds.size.height)),
            shade,
        ),
        CursorShape::Underline => fill(
            Bounds::new(
                point(bounds.origin.x, bounds.bottom() - look::stroke()),
                size(bounds.size.width, look::stroke()),
            ),
            shade,
        ),
    };
    window.paint_quad(quad);
}

/// Whether nothing is written in a cell. Those past a row's end are blank.
fn is_blank(frame: &Frame, row: usize, column: usize) -> bool {
    let segment = frame.rows.get(row).and_then(|segments| {
        segments
            .iter()
            .find(|segment| (segment.column..segment.column + segment.cells).contains(&column))
    });
    segment.is_none_or(|segment| {
        icons::placed(&segment.text)
            .nth(column - segment.column)
            .is_some_and(|(_, character)| character == ' ')
    })
}

/// The character the cursor is on, and how it looks.
fn under(frame: &Frame, cursor: Cursor) -> Option<(String, Style)> {
    let segment: &Segment = frame.rows.get(cursor.row)?.iter().find(|segment| {
        (segment.column..segment.column + segment.cells).contains(&cursor.column)
    })?;
    if segment.wide {
        return Some((segment.text.clone(), segment.style));
    }
    // With combining marks the characters no longer count the cells.
    (segment.text.chars().count() == segment.cells)
        .then(|| segment.text.chars().nth(cursor.column - segment.column))?
        .map(|character| (character.to_string(), segment.style))
}

fn resolve(ink: Ink) -> Rgba {
    match ink {
        Ink::Foreground => color::text(),
        Ink::Background => color::window_opaque(),
        Ink::Theme(index) => look::ansi(index),
        Ink::Exact([r, g, b]) => Rgba {
            r: f32::from(r) / 255.,
            g: f32::from(g) / 255.,
            b: f32::from(b) / 255.,
            a: 1.,
        },
    }
}

fn ink(style: Style) -> Hsla {
    let mut ink = resolve(style.ink);
    if style.dim {
        ink.a *= look::FAINT;
    }
    ink.into()
}

/// The color behind a run, unless it is the terminal's own background.
fn paper(style: Style) -> Option<Rgba> {
    (style.paper != Ink::Background).then(|| resolve(style.paper))
}

/// The text and background colors, for programs that ask.
pub(super) fn own_colors() -> [[u8; 3]; 2] {
    let bytes = |color: Rgba| [color.r, color.g, color.b].map(|part| (part * 255.).round() as u8);
    [bytes(color::text()), bytes(color::window_opaque())]
}
