//! Drawing a commit's graph lanes at the start of its row: the lines in
//! from the row above, the dot, and the lines out to its parents below.
//!
//! The lanes come from [`git::graph`]; each row draws only its own
//! part. The lines run past the row's box by half the gap between rows, so
//! they meet the next row's lines.

use git::{Edge, GraphRow};
use gpui_kit::prelude::*;
use gpui_kit::{Bounds, PathBuilder, Pixels, Rgba, Window, canvas, point, px};

use crate::ui::{color, size};

/// The width of one lane.
const LANE: f32 = 12.;
/// The dot's radius.
const DOT: f32 = 3.5;
/// The lines' width.
const LINE: f32 = 1.5;

/// A lane's color, by the number the graph gave it.
fn lane_color(index: u16) -> Rgba {
    let palette = [
        color::accent(),
        color::git_added(),
        color::git_modified(),
        color::git_renamed(),
        color::danger(),
        color::info(),
        color::warning(),
        color::git_untracked(),
    ];
    palette[usize::from(index) % palette.len()]
}

/// The graph column for `row`, `width` lanes wide.
pub(super) fn lanes(row: GraphRow, width: u16) -> impl IntoElement {
    let width = width.max(1);
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| paint(&row, width, bounds, window),
    )
    .flex_shrink_0()
    .w(px(LANE * f32::from(width)))
    .h(size::commit_row())
}

fn paint(row: &GraphRow, width: u16, bounds: Bounds<Pixels>, window: &mut Window) {
    let reach = size::row_gap() / 2.;
    let top = bounds.origin.y - reach;
    let middle = bounds.origin.y + bounds.size.height / 2.;
    let bottom = bounds.origin.y + bounds.size.height + reach;
    let x = |lane: u16| bounds.origin.x + px(LANE * (f32::from(lane.min(width)) + 0.5));
    let mut line = |edge: &Edge, from_y: Pixels, to_y: Pixels| {
        // Lanes past the cap are folded onto its edge rather than drawn
        // outside the column.
        if edge.from >= width && edge.to >= width {
            return;
        }
        let (start, end) = (point(x(edge.from), from_y), point(x(edge.to), to_y));
        let mut path = PathBuilder::stroke(px(LINE));
        path.move_to(start);
        if edge.from == edge.to {
            path.line_to(end);
        } else {
            // A smooth bend from one lane to the other.
            let half = (to_y - from_y) / 2.;
            path.cubic_bezier_to(
                end,
                point(start.x, start.y + half),
                point(end.x, end.y - half),
            );
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, lane_color(edge.color));
        }
    };
    for edge in &row.top {
        line(edge, top, middle);
    }
    for edge in &row.bottom {
        line(edge, middle, bottom);
    }
    if row.node < width {
        let center = point(x(row.node), middle);
        let mut dot = PathBuilder::fill();
        dot.move_to(point(center.x + px(DOT), center.y));
        dot.arc_to(
            point(px(DOT), px(DOT)),
            px(0.),
            false,
            true,
            point(center.x - px(DOT), center.y),
        );
        dot.arc_to(
            point(px(DOT), px(DOT)),
            px(0.),
            false,
            true,
            point(center.x + px(DOT), center.y),
        );
        dot.close();
        if let Ok(dot) = dot.build() {
            window.paint_path(dot, lane_color(row.color));
        }
    }
}
