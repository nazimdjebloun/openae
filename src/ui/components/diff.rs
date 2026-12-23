use gpui_kit::component::diff::{Diff, DiffHunkSeparator, DiffState};
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Entity, Pixels, SharedString, Size, Window, canvas, div};

use super::counts::line_counts;
use crate::ui::tokens::{color, size, space, text};

/// A diff tab's body: gpui-component's patch view, filling its pane. Its
/// added and removed colors are the theme's success and danger, which come
/// from `color::success()` and `color::danger()`.
///
/// It lies clear on what holds it. The widget would fill itself with the
/// window's tint, a second layer of it that shuts out the backdrop.
///
/// The widget's own file header is hidden: [`diff_toolbar`] names the file
/// instead, and a pinned header would make restoring the scroll position
/// after a reload drift by its height. Side by side shows whole files, so
/// the one hunk heading becomes a thin line.
///
/// The widget learns its width while the frame is drawn and asks to be
/// drawn again, but GPUI drops a redraw asked for mid-frame: the rows would
/// keep the width of their text instead of spanning the pane. So the view
/// watches its own size and draws once more whenever that size changes.
///
/// Its colors and changed words arrive from the background after it is first
/// drawn. A tab keeps its last picture until one of its own views changes, and
/// the diff's state isn't a view, so this watches the state for it.
///
/// `extra` adds to the widget, such as gutter markers.
pub fn diff_view(
    state: &Entity<DiffState>,
    side_by_side: bool,
    wrap: bool,
    extra: impl FnOnce(Diff) -> Diff,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let diff = extra(Diff::new(state))
        .header_visible(false)
        .sticky_header(false)
        .soft_wrap(wrap)
        .bg(color::transparent())
        .size_full();
    let diff = if side_by_side {
        diff.hunk_separator(DiffHunkSeparator::Simple)
    } else {
        diff
    };
    window.use_keyed_state(("diff-watch", state.entity_id()), cx, |_, cx| {
        cx.observe(state, |_, _, cx| cx.notify())
    });
    let drawn = window.use_keyed_state(("diff-drawn-size", state.entity_id()), cx, |_, _| {
        Size::<Pixels>::default()
    });
    div().size_full().relative().child(diff).child(
        canvas(
            move |bounds, window, cx| {
                if *drawn.read(cx) != bounds.size {
                    drawn.update(cx, |drawn, _| *drawn = bounds.size);
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full(),
    )
}

/// The bar above a diff: the file's path, the two versions it compares
/// (`old → new`) and its added and removed line counts on the left,
/// `controls` (the view toggles) on the right.
pub fn diff_toolbar(
    path: impl Into<SharedString>,
    (old, new): (SharedString, SharedString),
    counts: Option<(usize, usize)>,
    controls: impl IntoIterator<Item = AnyElement>,
) -> Div {
    h_flex()
        .h(size::toolbar())
        .flex_shrink_0()
        .px(space::s3())
        .gap(space::s2())
        .items_center()
        .border_b_1()
        .border_color(color::border_subtle())
        .text_size(text::sm())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color::text_secondary())
                .child(path.into()),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(format!("{old} → {new}")),
        )
        .children(counts.map(|(added, removed)| line_counts("diff-toolbar-lines", added, removed)))
        .child(h_flex().gap(space::s1()).children(controls))
}
