//! A column that only builds the rows in sight, for lists that may hold
//! hundreds of moving ones.
//!
//! Unlike GPUI's own lists it takes no part in scrolling: it goes inside any
//! scrolling or folding container, and works out from what is left of it
//! after clipping which rows show. The others are empty space of the height
//! they last had.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::time::{Duration, Instant};

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Pixels, SharedString, Window, canvas, div, px};

/// Up to this many rows are always all built.
const FEW: usize = 16;
/// How far past the edges rows are built, so that scrolling meets them.
const AHEAD: Pixels = px(320.);
/// What is taken to be in sight before the first layout.
const AT_FIRST: Pixels = px(600.);
/// How long a row counts as new.
const FRESH: Duration = Duration::from_millis(500);

/// What a column remembers between frames.
#[derive(Default)]
struct Seen {
    /// The part in sight, from the column's top, as last laid out.
    sight: Option<Range<Pixels>>,
    heights: HashMap<String, Pixels>,
    arrived: HashMap<String, Instant>,
}

/// `keys.len()` rows, `gap` apart. A row that was never laid out counts as
/// `estimate` tall. `row` is told its place and whether it only just joined
/// the list, which is when it may play an entrance: a row that scrolls into
/// view must simply be there.
pub fn lazy_rows(
    id: impl Into<SharedString>,
    keys: &[&str],
    estimate: Pixels,
    gap: Pixels,
    window: &mut Window,
    cx: &mut App,
    mut row: impl FnMut(usize, bool, &mut Window, &mut App) -> AnyElement,
) -> AnyElement {
    let id = id.into();
    let seen = window.use_keyed_state(SharedString::from(format!("lazy:{id}")), cx, |_, _| {
        Seen::default()
    });
    let now = Instant::now();
    let (sight, heights, fresh) = seen.update(cx, |seen, _| {
        for key in keys {
            if !seen.arrived.contains_key(*key) {
                seen.arrived.insert((*key).to_owned(), now);
            }
        }
        if seen.arrived.len() > keys.len() {
            let keys: HashSet<&str> = keys.iter().copied().collect();
            seen.arrived.retain(|key, _| keys.contains(key.as_str()));
            seen.heights.retain(|key, _| keys.contains(key.as_str()));
        }
        let heights: Vec<Pixels> = keys
            .iter()
            .map(|key| seen.heights.get(*key).copied().unwrap_or(estimate))
            .collect();
        let fresh: Vec<bool> = keys
            .iter()
            .map(|key| {
                seen.arrived
                    .get(*key)
                    .is_some_and(|at| now.duration_since(*at) < FRESH)
            })
            .collect();
        (seen.sight.clone(), heights, fresh)
    });

    let sight = sight.unwrap_or(px(0.)..AT_FIRST);
    let reach = (sight.start - AHEAD)..(sight.end + AHEAD);
    let Drawn {
        rows,
        above,
        below,
        span,
    } = drawn(&heights, gap, &reach);
    let children: Vec<AnyElement> = rows
        .map(|at| {
            let (seen, key) = (seen.downgrade(), keys[at].to_owned());
            div()
                .relative()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .child(row(at, fresh[at], window, cx))
                .child(
                    canvas(
                        move |bounds, _, cx| {
                            seen.update(cx, |seen, _| {
                                let height = bounds.size.height;
                                match seen.heights.get_mut(&key) {
                                    Some(known) => *known = height,
                                    None => {
                                        seen.heights.insert(key, height);
                                    }
                                }
                            })
                            .ok();
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element()
        })
        .collect();

    let space = |height: Option<Pixels>| {
        height.map(|height| div().w_full().flex_shrink_0().h(height.max(px(0.))))
    };
    v_flex()
        .relative()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .gap(gap)
        .children(space(above))
        .children(children)
        .children(space(below))
        .child(
            canvas(
                move |bounds, window, cx| {
                    let clip = window.content_mask().bounds;
                    let top = (clip.top() - bounds.top()).max(px(0.));
                    let bottom = (clip.bottom() - bounds.top()).min(bounds.size.height);
                    seen.update(cx, |seen, cx| {
                        seen.sight = Some(top..bottom.max(top));
                        // Scrolled past what was built: once more, with that.
                        if top < bottom && (top < span.start || bottom > span.end) {
                            cx.notify();
                        }
                    });
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .into_any_element()
}

/// Which rows to build, and the empty space standing for the others.
struct Drawn {
    rows: Range<usize>,
    above: Option<Pixels>,
    below: Option<Pixels>,
    /// The part of the column the built rows cover. Unbounded on a side
    /// with no more rows.
    span: Range<Pixels>,
}

fn drawn(heights: &[Pixels], gap: Pixels, reach: &Range<Pixels>) -> Drawn {
    let count = heights.len();
    if count <= FEW {
        return Drawn {
            rows: 0..count,
            above: None,
            below: None,
            span: Pixels::MIN..Pixels::MAX,
        };
    }
    let mut first = count;
    let mut last = 0;
    let mut start = px(0.);
    let mut end = px(0.);
    let mut y = px(0.);
    for (at, height) in heights.iter().enumerate() {
        if y + *height >= reach.start && y <= reach.end {
            if first == count {
                first = at;
                start = y;
            }
            last = at + 1;
            end = y + *height;
        }
        y += *height + gap;
    }
    let total = y - gap;
    if first == count {
        // All of it is out of sight.
        return Drawn {
            rows: 0..0,
            above: Some(total),
            below: None,
            span: px(0.)..px(0.),
        };
    }
    Drawn {
        rows: first..last,
        above: (first > 0).then(|| start - gap),
        below: (last < count).then(|| total - end - gap),
        span: if first == 0 { Pixels::MIN } else { start }..if last == count {
            Pixels::MAX
        } else {
            end
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rows_in_reach_are_built_and_the_height_stays() {
        let heights = vec![px(30.); 100];
        let gap = px(2.);
        let Drawn {
            rows, above, below, ..
        } = drawn(&heights, gap, &(px(640.)..px(960.)));
        assert_eq!(rows, 20..31);
        let built = px(30.) * 11. + gap * 10.;
        let whole = px(30.) * 100. + gap * 99.;
        assert_eq!(above.unwrap() + gap + built + gap + below.unwrap(), whole);
        let few = drawn(&heights[..5], gap, &(px(5000.)..px(6000.)));
        assert_eq!(few.rows, 0..5);
    }
}
