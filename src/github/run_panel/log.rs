//! A step's log: numbered lines colored by kind, drawn as they scroll into
//! view, so a log of a hundred thousand lines opens like one of ten. A
//! failed step's log starts at its first error.

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::ScrollBounce;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Div, ListHorizontalSizingBehavior, Pixels, Rgba, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window, div, uniform_list,
};

use crate::github::job_log::{JobLog, LineKind, LogLine};
use crate::ui::tokens;
use crate::ui::{self, chip, color, fonts, size, space, text};

/// What a log keeps between frames.
#[derive(Default)]
struct View {
    scroll: UniformListScrollHandle,
    /// It was brought to its first error once.
    placed: bool,
}

fn row_height() -> Pixels {
    (text::xs() * 1.7).round()
}

fn kind_tint(kind: LineKind) -> Rgba {
    match kind {
        LineKind::Error => color::danger(),
        LineKind::Warning => color::warning(),
        LineKind::Notice => color::info(),
        LineKind::Command => color::accent(),
        LineKind::Debug => color::text_tertiary(),
        LineKind::Group => color::text(),
        LineKind::Plain => color::text_secondary(),
    }
}

/// The line's own words, said the way the runner means them.
fn words(line: &LogLine) -> String {
    let prefix = match line.kind {
        LineKind::Error => "Error: ",
        LineKind::Warning => "Warning: ",
        LineKind::Notice => "Notice: ",
        LineKind::Group => "▸ ",
        _ => "",
    };
    format!("{prefix}{}", line.text.replace('\t', "    "))
}

fn line_row(ix: usize, line: &LogLine) -> Div {
    let tint = kind_tint(line.kind);
    let wash = matches!(line.kind, LineKind::Error | LineKind::Warning);
    h_flex()
        .h(row_height())
        .min_w_full()
        .pr(space::s4())
        .items_center()
        .whitespace_nowrap()
        .when(wash, |row| row.bg(tint.opacity(0.1)))
        .child(
            h_flex()
                .w(tokens::github::LOG_NUMBER)
                .pr(space::s3())
                .flex_shrink_0()
                .justify_end()
                .text_color(if wash { tint } else { color::text_tertiary() })
                .child((ix + 1).to_string()),
        )
        .child(div().flex_shrink_0().text_color(tint).child(words(line)))
}

/// Step `number`'s log out of `log`, under a bar with how long it is, how
/// many errors it has and the way to them. `failed` starts it at the first.
pub(super) fn log_view(
    id: SharedString,
    log: &Arc<JobLog>,
    number: u64,
    failed: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let lines = log.step(number);
    let count = lines.len();
    let errors = lines
        .iter()
        .filter(|line| line.kind == LineKind::Error)
        .count();
    let first_error = lines.iter().position(|line| line.kind == LineKind::Error);
    // The list measures one line for its width: the longest.
    let widest = lines
        .iter()
        .enumerate()
        .max_by_key(|(_, line)| line.text.chars().count())
        .map(|(ix, _)| ix);
    let view = window.use_keyed_state(SharedString::from(format!("{id}-view")), cx, |_, _| {
        View::default()
    });
    let scroll = view.update(cx, |view, _| {
        if !view.placed {
            view.placed = true;
            // A failed step without a marked error still ends on it.
            let target = first_error.or(failed.then(|| count.saturating_sub(1)));
            if let Some(target) = target.filter(|_| failed) {
                view.scroll.scroll_to_item(target, ScrollStrategy::Center);
            }
        }
        view.scroll.clone()
    });
    let inset = space::s1();
    let height = (row_height() * count as f32).min(size::log_height()) + inset * 2.;
    let jump = first_error.map(|ix| {
        let scroll = scroll.clone();
        ui::icon_button(
            SharedString::from(format!("{id}-jump")),
            Lucide::Crosshair,
            "Go to the first error",
        )
        .compact()
        .on_click(move |_, window, _| {
            scroll.scroll_to_item(ix, ScrollStrategy::Center);
            window.refresh();
        })
    });
    let copied = log.clone();
    let bar = h_flex()
        .h(tokens::github::STEP_ROW)
        .flex_shrink_0()
        .px(space::s3())
        .gap(space::s2())
        .items_center()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .child(match count {
            1 => "1 line".to_owned(),
            count => format!("{count} lines"),
        })
        .when(errors > 0, |bar| {
            bar.child(chip(
                match errors {
                    1 => "1 error".to_owned(),
                    errors => format!("{errors} errors"),
                },
                color::danger(),
            ))
        })
        .child(div().flex_1())
        .children(jump)
        .child(ui::copy_button(
            SharedString::from(format!("{id}-copy")),
            "Copy the log",
            move |_| {
                copied
                    .step(number)
                    .iter()
                    .map(words)
                    .collect::<Vec<_>>()
                    .join("\n")
            },
        ));
    let shown = log.clone();
    let wheel = SharedString::from(format!("{id}-wheel"));
    let list = uniform_list(id, count, move |range: Range<usize>, _, _| {
        let lines = shown.step(number);
        range
            .filter_map(|ix| Some(line_row(ix, lines.get(ix)?)))
            .collect::<Vec<_>>()
    })
    .size_full()
    .py(inset)
    .track_scroll(&scroll)
    .with_width_from_item(widest)
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained);
    v_flex()
        .w_full()
        .min_w_0()
        .bg(color::sunken())
        .border_t_1()
        .border_color(color::border_subtle())
        .child(bar)
        .child(
            div()
                .relative()
                .w_full()
                .h(height)
                .font_family(fonts::code())
                .text_size(text::xs())
                // Scrolls before the page around it does.
                .child(ScrollBounce::new(wheel, &scroll, list))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&scroll).mode(ScrollbarMode::Scrolling)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::horizontal(&scroll).mode(ScrollbarMode::Scrolling)),
                ),
        )
        .into_any_element()
}
