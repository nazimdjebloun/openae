//! What a task or a server printed, and the command that started it.

use agent::activity::ActivityInfo;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};

use super::super::*;
use super::page::Page;
use crate::ui::tight;

/// The newest lines a console draws. Its copy button takes all of them.
const LINES: usize = 300;

/// The last `lines` lines of `output`, and how many come before them.
pub(super) fn newest_lines(output: &str, lines: usize) -> (&str, usize) {
    let output = output.trim_end();
    let mut cut = output.len();
    for _ in 0..lines {
        match output[..cut].rfind('\n') {
            Some(at) => cut = at,
            None => return (output, 0),
        }
    }
    let left = output[..cut].matches('\n').count() + 1;
    (&output[cut + 1..], left)
}

/// A sunken box for code, with `bar` on top of it.
fn well(bar: Div) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .rounded(radius::LG)
        .bg(color::sunken())
        .border_1()
        .border_color(color::border_subtle())
        .overflow_hidden()
        .child(
            bar.w_full()
                .min_w_0()
                .h(size::control_lg())
                .flex_shrink_0()
                .pl(space::s3())
                .pr(tight::SM)
                .gap(space::s2())
                .items_center()
                .text_size(text::xs())
                .text_color(color::text_tertiary()),
        )
}

pub(super) fn code() -> Div {
    div()
        .w_full()
        .min_w_0()
        .font_family(ui::fonts::code())
        .text_size(text::xs())
        .line_height(relative(1.6))
        .text_color(color::text_secondary())
}

/// A command line in a box of its own.
pub(super) fn command(line: &str) -> AnyElement {
    let copied = line.to_owned();
    well(
        h_flex()
            .child(
                Icon::new(Lucide::Terminal)
                    .size(size::icon_sm())
                    .flex_shrink_0()
                    .text_color(color::text_tertiary()),
            )
            .child(div().flex_1().child("Command"))
            .child(ui::copy_button(
                "activity-copy-command",
                "Copy command",
                move |_| copied.clone(),
            )),
    )
    .child(
        code()
            .px(space::s3())
            .pb(space::s3())
            .child(line.to_owned()),
    )
    .into_any_element()
}

impl Page {
    /// The output, scrolled to its end while it grows.
    pub(super) fn console(&self, info: &ActivityInfo) -> AnyElement {
        let (shown, left) = newest_lines(&info.output, LINES);
        let count = shown.lines().count() + left;
        let words = format!("{count} {}", if count == 1 { "line" } else { "lines" });
        let copied = info.output.clone();
        let mark = if info.status.is_active() {
            glyph("activity-console-mark", Glyph::Stream, 13., color::accent())
        } else {
            resting(Glyph::Stream, 13., color::text_tertiary()).into_any_element()
        };
        let log = code()
            .id(SharedString::from(format!("activity-output-{}", info.id)))
            .max_h(size::log_height())
            .overflow_y_scroll()
            .track_scroll(&self.console)
            .pl(space::s3())
            .pr(size::scrollbar_lane())
            .pb(space::s3())
            .children((left > 0).then(|| {
                div()
                    .pb(space::s1())
                    .text_color(color::text_tertiary())
                    .child(format!("{left} earlier lines not shown"))
            }))
            .child(shown.to_owned());
        let scrollbar = Scrollbar::vertical(&self.console)
            .viewport_from_layout()
            .mode(ScrollbarMode::Scrolling);
        well(
            h_flex()
                .child(mark)
                .child(div().child("Output"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(color::text_tertiary())
                        .child(ui::rolling("activity-lines", words)),
                )
                .child(ui::copy_button(
                    "activity-copy-output",
                    "Copy output",
                    move |_| copied.clone(),
                )),
        )
        .child(
            div()
                .relative()
                .w_full()
                .child(log)
                .child(div().absolute().inset_0().child(scrollbar)),
        )
        .into_any_element()
    }
}
