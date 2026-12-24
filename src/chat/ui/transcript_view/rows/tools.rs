//! The tool calls of a step, tied together on a line, each unfolding what it
//! printed.

use std::path::PathBuf;

use forge::WebItem;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Role, SharedString, WeakEntity, Window, div, px, relative};

use super::{MARK, RowView, TranscriptView, quiet_time, step, step_line};
use crate::chat::ui::activity::{self, ActivityGroup, ActivityTool, ToolCategory, ToolState};
use crate::chat::ui::transcript_view::links::{link_key, open_chat, open_picture, open_web};
use crate::ui::glyph::{Glyph, glyph, resting, shimmer, swap};
use crate::ui::tokens;
use crate::ui::{self, color, radius, size, space, text, tight};
use crate::when;

/// How many tool rows an activity group shows before folding the rest behind
/// "Show N more". Keeps a long run of tool calls compact by default.
const ACTIVITY_PREVIEW_ROWS: usize = 4;

impl RowView {
    pub(super) fn group(
        &self,
        index: usize,
        group: &ActivityGroup,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        // A reasoning-only group has no rows to inspect; show only its concise
        // summary, never the reasoning text itself.
        if group.tools.is_empty() {
            return step_line()
                .child(resting(Glyph::Think, MARK, color::text_tertiary()))
                .child(
                    div()
                        .text_color(color::text_tertiary())
                        .child(group.summary()),
                )
                .into_any_element();
        }

        let open = self.opened.unfold_steps != self.opened.turned_groups.contains(&group.key);
        let running = group.tools.iter().find(|tool| tool.state.is_running());
        let steps = group.tools.len();
        let since = running.and_then(|_| {
            let running = |tool: &ActivityTool| self.clocks.running(&tool.key);
            group.tools.iter().filter_map(running).max()
        });
        let (mark, words): (AnyElement, AnyElement) = match running {
            Some(tool) => {
                let (kind, doing) = tool.doing();
                let label = match since {
                    // Folded, this line is all there is to see of it.
                    _ if !open => doing,
                    Some(since) if since.as_secs() > 0 => {
                        format!("Working for {}", brief(since))
                    }
                    _ => "Working".to_owned(),
                };
                (
                    glyph(
                        SharedString::from(format!("group-mark-{}-{}", group.key, kind.key())),
                        kind,
                        MARK,
                        color::accent(),
                    ),
                    shimmer(
                        SharedString::from(format!("group-words-{}", group.key)),
                        label,
                        color::text_secondary(),
                        color::text(),
                        0.,
                    ),
                )
            }
            None => {
                let failed = group.failed_count();
                let mark = if failed == steps {
                    resting(Glyph::Error, MARK, color::danger())
                } else {
                    resting(Glyph::Done, MARK, color::text_tertiary())
                };
                (
                    mark.into_any_element(),
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(color::text_secondary())
                        .child(group.summary())
                        .into_any_element(),
                )
            }
        };
        let summary = group.summary();
        let (click_view, group_key) = (self.view.clone(), group.key.clone());
        let failed = group.failed_count();
        let header = step_line()
            .id(SharedString::from(format!("activity-group-{index}")))
            .role(Role::Button)
            .aria_label(summary)
            .aria_expanded(open)
            .rounded(radius::MD)
            .cursor_pointer()
            .hover(|row| row.bg(color::hover()))
            .active(|row| row.bg(color::pressed()))
            .on_click(move |_, _, cx| {
                click_view
                    .update(cx, |view, cx| view.toggle_group(index, &group_key, cx))
                    .ok();
            })
            .child(mark)
            .child(words)
            .children((running.is_some() && steps > 1).then(|| {
                h_flex()
                    .flex_shrink_0()
                    .gap(tight::SM)
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(ui::rolling(&format!("group-steps-{}", group.key), steps))
                    .child("steps")
            }))
            .children((failed > 0 && failed < steps).then(|| {
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::danger())
                    .child(format!("{failed} failed"))
            }))
            .children(
                match running {
                    // Unfolded, the words say it.
                    Some(_) => since.filter(|since| !open && since.as_secs() > 0),
                    None => self.clocks.total(&group.tools),
                }
                .map(|took| quiet_time(brief(took))),
            )
            .child(ui::chevron(
                SharedString::from(format!("group-chevron-{}", group.key)),
                open,
            ));

        let fold_key = format!("group-fold-{}", group.key);
        let body = ui::unfold(fold_key, open, window, cx, |window, cx| {
            self.steps(index, group, window, cx)
        });
        v_flex()
            .w_full()
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// The steps under a group's line, and what shows the ones left out.
    fn steps(
        &self,
        index: usize,
        group: &ActivityGroup,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let all = self.opened.show_all_groups.contains(&group.key);
        let count = group.tools.len();
        let first = count.min(ACTIVITY_PREVIEW_ROWS);
        let hidden = count - first;
        let mut rows = v_flex().w_full().min_w_0();
        for (at, tool) in group.tools[..first].iter().enumerate() {
            let joined = at + 1 < first || hidden > 0;
            rows = rows.child(self.tool(index, at, tool, joined, window, cx));
        }
        if hidden == 0 {
            return rows.into_any_element();
        }
        let more = ui::unfold(
            format!("group-more-{}", group.key),
            all,
            window,
            cx,
            |window, cx| {
                let mut more = v_flex().w_full().min_w_0();
                for (at, tool) in group.tools.iter().enumerate().skip(first) {
                    more = more.child(self.tool(index, at, tool, true, window, cx));
                }
                more.into_any_element()
            },
        );
        let label = if all {
            "Show less".to_owned()
        } else {
            format!("Show {hidden} more")
        };
        let (more_view, more_key) = (self.view.clone(), group.key.clone());
        rows.child(more)
            .child(
                step_line()
                    .id(SharedString::from(format!("activity-more-{index}")))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .rounded(radius::MD)
                    .cursor_pointer()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .hover(|row| row.bg(color::hover()).text_color(color::text_secondary()))
                    .on_click(move |_, _, cx| {
                        more_view
                            .update(cx, |view, cx| view.toggle_show_all(index, &more_key, cx))
                            .ok();
                    })
                    .child(
                        div()
                            .w(px(MARK))
                            .flex_shrink_0()
                            .flex()
                            .justify_center()
                            .child(ui::chevron(
                                SharedString::from(format!("more-chevron-{}", group.key)),
                                all,
                            )),
                    )
                    .child(swap(format!("more-{}-{label}", group.key), label)),
            )
            .into_any_element()
    }

    /// One tool call: its glyph, what it did and to what, and how long it
    /// took. A click unfolds its output.
    fn tool(
        &self,
        index: usize,
        at: usize,
        tool: &ActivityTool,
        joined: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let expanded = self.opened.tools.contains(&tool.key);
        let detail = tool.row_detail();
        let seen = self.clocks.took(&tool.key);
        let mark_id =
            |kind: Glyph| SharedString::from(format!("tool-mark-{}-{at}-{}", tool.key, kind.key()));
        let ended = |kind: Glyph, tint| {
            // Only what plays once: the others would never come to rest.
            if seen.is_some() && matches!(kind, Glyph::Done | Glyph::Error) {
                glyph(mark_id(kind), kind, MARK, tint)
            } else {
                resting(kind, MARK, tint).into_any_element()
            }
        };
        let mark = match tool.state {
            ToolState::Running => {
                let kind = activity::glyph_of(&tool.name, tool.category, &detail);
                glyph(mark_id(kind), kind, MARK, color::accent())
            }
            ToolState::Done => ended(tool.done_glyph(), color::text_tertiary()),
            ToolState::Failed => ended(Glyph::Error, color::danger()),
            ToolState::Stopped => {
                resting(Glyph::Stopped, MARK, color::text_tertiary()).into_any_element()
            }
        };
        let words: AnyElement = if tool.state.is_running() {
            let (_, words) = tool.doing();
            div()
                .flex_1()
                .min_w_0()
                .child(shimmer(
                    SharedString::from(format!("tool-words-{}-{at}", tool.key)),
                    words,
                    color::text_secondary(),
                    color::text(),
                    (at as f32 * 0.37).fract(),
                ))
                .into_any_element()
        } else {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(space::s2())
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(tokens::chat::TOOL_NAME)
                        .truncate()
                        .text_color(color::text())
                        .child(tool.verb.clone()),
                )
                .child(self.tool_detail(index, at, tool, detail.clone()))
                .into_any_element()
        };
        let time = seen
            .or_else(|| self.clocks.running(&tool.key))
            .filter(|took| seen.is_some() || took.as_secs() > 0)
            .map(|took| quiet_time(brief(took)));

        let (click_view, tool_key) = (self.view.clone(), tool.key.clone());
        let header = step_line()
            .id(SharedString::from(format!("tool-row-{index}-{at}")))
            .role(Role::Button)
            .aria_label(format!("{} {}, {}", tool.verb, detail, tool.state.word()))
            .aria_expanded(expanded)
            .rounded(radius::MD)
            .cursor_pointer()
            .hover(|row| row.bg(color::hover()))
            .active(|row| row.bg(color::pressed()))
            .on_click(move |_, _, cx| {
                click_view
                    .update(cx, |view, cx| view.toggle_tool(index, &tool_key, cx))
                    .ok();
            })
            .child(mark)
            .child(words)
            .children(time)
            .child(ui::chevron(
                SharedString::from(format!("tool-chevron-{}-{at}", tool.key)),
                expanded,
            ));
        let output = ui::unfold(
            format!("tool-output-{}-{at}", tool.key),
            expanded,
            window,
            cx,
            |_, _| self.tool_result(index, at, tool),
        );
        step(joined).child(header).child(output).into_any_element()
    }

    /// What an unfolded tool call shows: the pictures it saw, and what it
    /// printed unless that only named them.
    fn tool_result(&self, index: usize, at: usize, tool: &ActivityTool) -> AnyElement {
        let seen = self.links.get(&link_key(tool)).map(|named| &named.seen);
        let Some(seen) = seen.filter(|seen| !seen.pictures.is_empty()) else {
            return tool_output(index, at, tool);
        };
        let view = self.view.clone();
        let words = !tool.summary.trim().is_empty() && !seen.bare;
        v_flex()
            .w_full()
            .min_w_0()
            .child(
                // Under the words, as the output is.
                div()
                    .pl(space::s2() + px(MARK) + space::s2())
                    .pr(space::s2())
                    .pt(space::s1())
                    .pb(space::s2())
                    .child(ui::pictures::previews(
                        format!("seen-{index}-{at}"),
                        seen.pictures.clone(),
                        move |picture, window, cx| {
                            open_picture(&view, index, at, picture, window, cx);
                        },
                    )),
            )
            .children(words.then(|| tool_output(index, at, tool)))
            .into_any_element()
    }

    /// What the tool worked on. A file that exists opens at a click, and so
    /// does a pull request, an issue or a CI run, which look like the links
    /// they are.
    fn tool_detail(
        &self,
        index: usize,
        at: usize,
        tool: &ActivityTool,
        detail: String,
    ) -> AnyElement {
        let words = div().min_w_0().truncate();
        if let Some((chat, _)) = tool.chat() {
            let tip = "Open that chat";
            let click_view = self.view.clone();
            return words
                .id(SharedString::from(format!("tool-chat-{index}-{at}")))
                .role(Role::Link)
                .aria_label(tip)
                .cursor_pointer()
                .text_color(color::link())
                .underline()
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .on_click(move |_, _, cx| {
                    open_chat(&click_view, &chat, cx);
                    cx.stop_propagation();
                })
                .child(detail)
                .into_any_element();
        }
        if let Some(link) = tool.web_link() {
            let what = match link.item {
                WebItem::Run(_) => "the CI run".to_owned(),
                item => item.label(),
            };
            let tip = format!("Open {what} beside the chat");
            let click_view = self.view.clone();
            return words
                .id(SharedString::from(format!("tool-web-{index}-{at}")))
                .role(Role::Link)
                .aria_label(tip.clone())
                .cursor_pointer()
                .text_color(color::link())
                .underline()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, _, cx| {
                    open_web(&click_view, link.clone(), cx);
                    cx.stop_propagation();
                })
                .child(detail)
                .into_any_element();
        }
        let named = self.links.get(&link_key(tool));
        // What GitHub gave can name files too: they aren't what this is about.
        let named = named.filter(|_| tool.category != ToolCategory::GitHub);
        let Some((path, line)) = named.and_then(|named| named.file.clone()) else {
            return words
                .text_color(if tool.state == ToolState::Failed {
                    color::danger()
                } else {
                    color::text_tertiary()
                })
                .child(detail)
                .into_any_element();
        };
        let label = path
            .strip_prefix(&self.root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let edited = tool.category == ToolCategory::Edit;
        let tip = if edited {
            format!("Show what changed in {label}")
        } else {
            format!("Open {label} beside the chat")
        };
        let click_view = self.view.clone();
        words
            .id(SharedString::from(format!("tool-file-{index}-{at}")))
            .role(Role::Button)
            .aria_label(tip.clone())
            .cursor_pointer()
            .text_color(color::text_secondary())
            .hover(|file| file.text_color(color::accent()))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(move |_, _, cx| {
                open_listed_file(&click_view, path.clone(), line, edited, cx);
                cx.stop_propagation();
            })
            .child(detail)
            .into_any_element()
    }
}

/// `0.4s`, `12s` or `1:32`.
fn brief(time: std::time::Duration) -> String {
    let seconds = time.as_secs();
    if seconds < 10 {
        format!("{:.1}s", time.as_secs_f32())
    } else if seconds < 60 {
        format!("{seconds}s")
    } else {
        when::elapsed(seconds as i64)
    }
}

/// What a tool call printed, with a button to copy it.
fn tool_output(index: usize, at: usize, tool: &ActivityTool) -> AnyElement {
    let output = tool.output();
    let has_output = !output.trim().is_empty();
    let label = match tool.state {
        ToolState::Running => "Progress",
        ToolState::Stopped => "Details",
        ToolState::Done | ToolState::Failed => "Output",
    };
    let copy = has_output.then(|| {
        let output = output.clone();
        ui::copy_button(
            SharedString::from(format!("tool-copy-{index}-{at}")),
            "Copy output",
            move |_| output.clone(),
        )
    });
    v_flex()
        // Under the words, clear of the line joining the steps.
        .ml(space::s2() + px(MARK) + space::s2())
        .mr(space::s2())
        .mt(space::s1())
        .mb(space::s2())
        .min_w_0()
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
                        .child(format!("{label} · {}", tool.title())),
                )
                .children(copy),
        )
        .child(
            div()
                .min_w_0()
                .px(space::s3())
                .pb(space::s3())
                .font_family(ui::fonts::code())
                .text_size(text::xs())
                .line_height(relative(1.6))
                .text_color(color::text_secondary())
                .child(if has_output {
                    output
                } else {
                    "No output was recorded.".to_owned()
                }),
        )
        .into_any_element()
}

pub(in crate::chat::ui::transcript_view) fn open_listed_file(
    view: &WeakEntity<TranscriptView>,
    path: PathBuf,
    line: Option<u32>,
    edited: bool,
    cx: &mut App,
) {
    view.update(cx, |view, cx| {
        let conversation_id = view.conversation_id.clone();
        view.store.update(cx, |store, cx| {
            store.request_open_listed_file(&conversation_id, path, line, edited, cx);
        });
    })
    .ok();
}
