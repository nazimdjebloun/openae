//! The line a step of work is on, in the transcript and in the activity
//! panel: a glyph, then words, tied to the next step. And what it unfolds:
//! the lines that were read, what an edit changed, or what was printed.

use std::path::Path;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, FontWeight, SharedString, div, px, relative};

use crate::chat::ui::activity::{ActivityTool, ToolCategory, ToolState, one_line, within};
use crate::ui::{self, color, radius, size, space, text, tight};

/// The size of a step's glyph.
pub const MARK: f32 = 15.;

/// The line every step is on: a glyph, then words.
pub fn step_line() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .h(size::chat_tool_row())
        .flex_shrink_0()
        .px(space::s2())
        .gap(space::s2())
        .items_center()
        .text_size(text::sm())
}

/// One step, tied to the next when it is `joined` to one. The line runs on
/// past whatever the step has unfolded.
pub fn step(joined: bool) -> Div {
    let row = size::chat_tool_row();
    let reach = (row - px(MARK)) / 2. - tight::XS;
    v_flex()
        .relative()
        .w_full()
        .min_w_0()
        .children(joined.then(|| {
            div()
                .absolute()
                .left(space::s2() + px(MARK / 2.) - size::hairline() / 2.)
                .top(row - reach)
                .bottom(-reach)
                .w(size::hairline())
                .bg(color::border())
        }))
}

/// What came of a step, with a button to copy it. `root` is the project's
/// folder.
pub fn step_output(id: &str, tool: &ActivityTool, root: &Path) -> AnyElement {
    let output = tool.output();
    let has_output = !output.trim().is_empty();
    let changed = tool.is_change();
    let label = match tool.state {
        ToolState::Running => "Progress",
        ToolState::Stopped => "Details",
        ToolState::Failed => "Output",
        ToolState::Done => match tool.category {
            ToolCategory::Edit if changed => "What changed",
            ToolCategory::Read if tool.about.is_some() => "Lines read",
            ToolCategory::Search => "Found",
            _ => "Output",
        },
    };
    let about = tool.about.as_deref().filter(|about| !about.is_empty());
    let about = about.map_or_else(|| tool.title(), |about| within(root, &one_line(about)));
    let copy = has_output.then(|| {
        let output = output.clone();
        ui::copy_button(
            SharedString::from(format!("{id}-copy")),
            "Copy output",
            move |_| output.clone(),
        )
    });
    let body: AnyElement = if !has_output {
        "Nothing was kept of what it gave.".into_any_element()
    } else if changed {
        changed_lines(&output, root)
    } else {
        output.into_any_element()
    };
    v_flex()
        // Under the words, clear of the line joining the steps.
        .ml(space::s2() + px(MARK) + space::s2())
        .mr(space::s2())
        .mt(space::s1())
        .mb(space::s2())
        .min_w_0()
        .overflow_hidden()
        .rounded(radius::MD)
        .bg(color::sunken())
        .border_1()
        .border_color(color::border_subtle())
        .child(
            h_flex()
                .min_w_0()
                .h(size::control())
                .pl(space::s3())
                .pr(tight::XXS)
                .gap(space::s1())
                .items_center()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{label} · {about}")),
                )
                .children(copy),
        )
        .child(
            div()
                .min_w_0()
                .when(!changed, |body| body.px(space::s3()))
                .pb(space::s3())
                .font_family(ui::fonts::code())
                .text_size(text::xs())
                .line_height(relative(1.6))
                .text_color(color::text_secondary())
                .child(body),
        )
        .into_any_element()
}

/// What an edit changed, line by line: what is gone on red, what is new on
/// green.
fn changed_lines(change: &str, root: &Path) -> AnyElement {
    let lines: Vec<&str> = change.lines().collect();
    let mut out = v_flex().w_full().min_w_0();
    for (at, line) in lines.iter().enumerate() {
        let row = div().w_full().min_w_0().px(space::s3());
        // A new line of text can start with two more of them.
        let next_is_hunk = lines.get(at + 1).is_some_and(|line| line.starts_with("@@"));
        let row = if let Some(path) = line.strip_prefix("+++ ").filter(|_| next_is_hunk) {
            row.pt(space::s2())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(within(root, path))
        } else if line.starts_with("@@") {
            let Some(start) = first_line(line) else {
                continue;
            };
            row.pt(space::s1())
                .text_color(color::text_tertiary())
                .child(format!("Line {start}"))
        } else {
            let tint = match line.as_bytes().first() {
                Some(b'+') => Some(color::success()),
                Some(b'-') => Some(color::danger()),
                _ => None,
            };
            row.when_some(tint, |row, tint| {
                row.bg(tint.opacity(0.12)).text_color(color::text())
            })
            // An empty line is as tall as any other.
            .child(if line.is_empty() {
                " ".to_owned()
            } else {
                (*line).to_owned()
            })
        };
        out = out.child(row);
    }
    out.into_any_element()
}

/// The first line of the file a hunk is about, from `@@ -39,2 +41,3 @@`: in
/// the new file, unless it is gone.
fn first_line(hunk: &str) -> Option<u32> {
    let number = |sign: char| -> Option<u32> {
        let side = hunk
            .split_whitespace()
            .find_map(|it| it.strip_prefix(sign))?;
        side.split(',').next()?.parse().ok()
    };
    number('+')
        .filter(|line| *line > 0)
        .or_else(|| number('-'))
        .filter(|line| *line > 0)
}

pub fn quiet_time(time: String) -> Div {
    div()
        .flex_shrink_0()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .child(time)
}
