//! The icons shell prompts use. Letters come from the code font, which seldom
//! has icons; these come from a font of their own, sized to the cells, and
//! the arrows and rounded ends between a prompt's parts are drawn here so
//! they fill their row whatever the font.

use gpui_kit::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, point, px};

use crate::ui::tokens::terminal as look;

/// How many cells an icon may cover when the one after it is blank.
pub(super) const ROOMY: f32 = 1.5;

/// Whether a character is one the "Nerd Fonts" put an icon on: those left for
/// private use, and the power symbols.
pub(super) fn is_icon(character: char) -> bool {
    matches!(
        character,
        '\u{e000}'..='\u{f8ff}'
            | '\u{f0000}'..='\u{ffffd}'
            | '\u{23fb}'..='\u{23fe}'
            | '\u{2b58}'
    )
}

/// Whether a character shares the cell of the one before it.
fn joins(character: char) -> bool {
    matches!(
        character,
        '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}'
    )
}

/// The characters of `text` that have a cell of their own, by its place.
pub(super) fn placed(text: &str) -> impl Iterator<Item = (usize, char)> {
    text.chars()
        .filter(|character| !joins(*character))
        .enumerate()
}

/// `text` with a blank in place of each icon.
pub(super) fn without_icons(text: &str) -> String {
    text.chars()
        .map(|character| if is_icon(character) { ' ' } else { character })
        .collect()
}

/// How an icon whose ink is `width` wide fits a cell: how much smaller to
/// draw it, and how far from the cell's left edge its ink starts.
pub(super) fn fit(width: Pixels, cell: Pixels, blank_after: bool) -> (f32, Pixels) {
    let room = if blank_after { cell * ROOMY } else { cell };
    let scale = if width > room { room / width } else { 1. };
    (scale, ((cell - width * scale) / 2.).max(px(0.)))
}

/// Draws `character` over the whole of `bounds` when it is one of the shapes
/// that join a prompt's parts. False when it isn't.
pub(super) fn paint_shape(
    character: char,
    bounds: Bounds<Pixels>,
    ink: Hsla,
    window: &mut Window,
) -> bool {
    let at = |x: f32, y: f32| {
        point(
            bounds.origin.x + bounds.size.width * x,
            bounds.origin.y + bounds.size.height * y,
        )
    };
    let corners = |points: [(f32, f32); 3]| points.map(|(x, y)| at(x, y));
    let path = match character {
        '\u{e0b0}' => lines(
            PathBuilder::fill(),
            corners([(0., 0.), (1., 0.5), (0., 1.)]),
        ),
        '\u{e0b1}' => lines(outline(), corners([(0., 0.), (1., 0.5), (0., 1.)])),
        '\u{e0b2}' => lines(
            PathBuilder::fill(),
            corners([(1., 0.), (0., 0.5), (1., 1.)]),
        ),
        '\u{e0b3}' => lines(outline(), corners([(1., 0.), (0., 0.5), (1., 1.)])),
        '\u{e0b4}' => round(PathBuilder::fill(), |x, y| at(x, y)),
        '\u{e0b5}' => round(outline(), |x, y| at(x, y)),
        '\u{e0b6}' => round(PathBuilder::fill(), |x, y| at(1. - x, y)),
        '\u{e0b7}' => round(outline(), |x, y| at(1. - x, y)),
        '\u{e0b8}' => lines(PathBuilder::fill(), corners([(0., 0.), (1., 1.), (0., 1.)])),
        '\u{e0ba}' => lines(PathBuilder::fill(), corners([(1., 0.), (1., 1.), (0., 1.)])),
        '\u{e0bc}' => lines(PathBuilder::fill(), corners([(0., 0.), (1., 0.), (0., 1.)])),
        '\u{e0be}' => lines(PathBuilder::fill(), corners([(0., 0.), (1., 0.), (1., 1.)])),
        _ => return false,
    };
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
    true
}

fn outline() -> PathBuilder {
    PathBuilder::stroke(look::shape_line())
}

fn lines(mut path: PathBuilder, [start, middle, end]: [Point<Pixels>; 3]) -> PathBuilder {
    path.move_to(start);
    path.line_to(middle);
    path.line_to(end);
    path
}

/// Half an ellipse, flat on the left of the cell `at` places points in.
fn round(mut path: PathBuilder, at: impl Fn(f32, f32) -> Point<Pixels>) -> PathBuilder {
    /// How far the handles of a curve reach to make a quarter of a circle.
    const REACH: f32 = 0.552_3;
    let half = REACH / 2.;
    path.move_to(at(0., 0.));
    path.cubic_bezier_to(at(1., 0.5), at(REACH, 0.), at(1., 0.5 - half));
    path.cubic_bezier_to(at(0., 1.), at(1., 0.5 + half), at(REACH, 1.));
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_leave_the_text_and_keep_their_cells() {
        let text = "e\u{301} \u{f07b} main \u{f024b}";
        assert_eq!(without_icons(text), "e\u{301}   main  ");
        let icons: Vec<_> = placed(text).filter(|(_, it)| is_icon(*it)).collect();
        assert_eq!(icons, [(2, '\u{f07b}'), (9, '\u{f024b}')]);
        assert!(!is_icon('é') && !is_icon('│') && !is_icon('你'));
    }

    #[test]
    fn icons_fit_their_cell_unless_there_is_room() {
        let cell = px(8.);
        assert_eq!(fit(px(6.), cell, false), (1., px(1.)));
        assert_eq!(fit(px(16.), cell, false), (0.5, px(0.)));
        assert_eq!(fit(px(12.), cell, true), (1., px(0.)));
        assert_eq!(fit(px(16.), cell, true), (0.75, px(0.)));
    }
}
