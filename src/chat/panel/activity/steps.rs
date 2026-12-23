//! What a sub-agent did, step after step, on the same line as the steps in
//! the transcript.

use agent::activity::{ActivityInfo, ActivityStatus, ActivityToolCall};
use gpui_kit::{AnimationExt as _, Role, Window, ease_out_quint};

use super::super::*;
use super::page::Page;
use crate::chat::ui::activity::{ActivityTool, ToolCategory, ToolState, glyph_of};
use crate::chat::ui::steps::{MARK, step, step_line};
use crate::ui::glyph::{once, swap};
use crate::ui::motion;

/// How many of the newest steps show before "earlier" unfolds the rest.
const NEWEST: usize = 12;

impl Page {
    pub(super) fn steps(
        &self,
        info: &ActivityInfo,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let active = info.status.is_active();
        let tools: Vec<ActivityTool> = info
            .tools
            .iter()
            .map(|call| as_tool(call, active))
            .collect();
        let earlier = tools.len().saturating_sub(NEWEST);
        let hidden = (earlier > 0).then(|| {
            let all = self.is_open("earlier-steps", false);
            let rest = ui::unfold("activity-earlier-steps", all, window, cx, |_, _| {
                v_flex()
                    .w_full()
                    .min_w_0()
                    .children((0..earlier).map(|at| self.step(at, &tools[at], true)))
                    .into_any_element()
            });
            v_flex()
                .w_full()
                .child(self.earlier_steps(earlier, all))
                .child(rest)
        });
        v_flex()
            .w_full()
            .min_w_0()
            .children(hidden)
            .child(self.steps_from(earlier, &tools, info.status))
            .into_any_element()
    }

    /// The last `count` steps, for where there is no room for all.
    pub(super) fn last_steps(&self, info: &ActivityInfo, count: usize) -> Div {
        let active = info.status.is_active();
        let calls = &info.tools[info.tools.len().saturating_sub(count)..];
        let tools: Vec<ActivityTool> = calls.iter().map(|call| as_tool(call, active)).collect();
        self.steps_from(0, &tools, info.status)
    }

    fn steps_from(&self, first: usize, tools: &[ActivityTool], status: ActivityStatus) -> Div {
        // Between two tools the agent thinks.
        let running = tools.last().is_some_and(|tool| tool.state.is_running());
        let thinking = status.is_active() && !running;
        v_flex()
            .w_full()
            .min_w_0()
            .children(
                (first..tools.len())
                    .map(|at| self.step(at, &tools[at], at + 1 < tools.len() || thinking)),
            )
            .children(thinking.then(|| {
                let words = if status == ActivityStatus::Queued {
                    "Waiting to start"
                } else {
                    "Thinking"
                };
                step_line()
                    .child(glyph(
                        "activity-thinking",
                        Glyph::Think,
                        MARK,
                        color::accent(),
                    ))
                    .child(shimmer(
                        "activity-thinking-words",
                        words,
                        color::text_secondary(),
                        color::text(),
                        0.,
                    ))
            }))
    }

    /// The line that unfolds the steps before the newest.
    fn earlier_steps(&self, count: usize, all: bool) -> impl IntoElement {
        let flip = self.on_view(|view, cx| view.flip_section("earlier-steps", cx));
        let label = if all {
            "Hide earlier steps".to_owned()
        } else {
            format!("{count} earlier")
        };
        step_line()
            .id("activity-earlier")
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_expanded(all)
            .tab_index(0)
            .rounded(radius::MD)
            .cursor_pointer()
            .text_size(text::xs())
            .text_color(color::text_tertiary())
            .hover(|row| row.bg(color::hover()).text_color(color::text_secondary()))
            .focus_visible(|row| row.bg(color::selected()))
            .on_click(move |_, _, cx| flip(cx))
            .child(
                h_flex()
                    .w(px(MARK))
                    .flex_shrink_0()
                    .justify_center()
                    .child(ui::chevron("activity-earlier-chevron", all)),
            )
            .child(swap(format!("activity-earlier-{label}"), label))
    }

    fn step(&self, at: usize, tool: &ActivityTool, joined: bool) -> AnyElement {
        let detail = tool.row_detail();
        let mark = match tool.state {
            ToolState::Running => {
                let kind = glyph_of(&tool.name, tool.category, &detail);
                glyph(
                    SharedString::from(format!("activity-step-{}-{}", tool.key, kind.key())),
                    kind,
                    MARK,
                    color::accent(),
                )
            }
            ToolState::Done => {
                resting(tool.done_glyph(), MARK, color::text_tertiary()).into_any_element()
            }
            ToolState::Failed => resting(Glyph::Error, MARK, color::danger()).into_any_element(),
            ToolState::Stopped => {
                resting(Glyph::Stopped, MARK, color::text_tertiary()).into_any_element()
            }
        };
        let line = step_line().child(mark);
        let line = if tool.state.is_running() {
            line.child(div().flex_1().min_w_0().child(shimmer(
                SharedString::from(format!("activity-step-words-{}", tool.key)),
                tool.doing().1,
                color::text_secondary(),
                color::text(),
                0.,
            )))
        } else {
            line.child(
                div()
                    .flex_shrink_0()
                    .max_w(relative(0.5))
                    .truncate()
                    .text_color(color::text())
                    .child(tool.verb.clone()),
            )
            .child(self.step_detail(at, tool, detail))
        };
        step(joined)
            .child(line)
            .with_animation(
                SharedString::from(format!("activity-step-in-{}", tool.key)),
                once(260).with_easing(ease_out_quint()),
                |row, t| row.top(motion::SLIDE * (1. - t)).opacity(t),
            )
            .into_any_element()
    }

    /// What a step worked on. A file opens beside the chat: what changed in
    /// it after an edit, the file itself after a read.
    fn step_detail(&self, at: usize, tool: &ActivityTool, detail: String) -> AnyElement {
        let words = div().flex_1().min_w_0().truncate();
        let edited = tool.category == ToolCategory::Edit;
        let is_file = edited || tool.category == ToolCategory::Read;
        let failed = tool.state == ToolState::Failed;
        if !is_file || failed || tool.summary.trim().is_empty() {
            return words
                .text_color(if failed {
                    color::danger()
                } else {
                    color::text_tertiary()
                })
                .child(detail)
                .into_any_element();
        }
        let tip = if edited {
            format!("Show what changed in {detail}")
        } else {
            format!("Open {detail} beside the chat")
        };
        let (view, named) = (self.view.clone(), tool.summary.clone());
        words
            .id(SharedString::from(format!("activity-step-file-{at}")))
            .test_support()
            .role(Role::Button)
            .aria_label(tip.clone())
            .cursor_pointer()
            .text_color(color::text_secondary())
            .hover(|file| file.text_color(color::accent()))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(move |_, window, cx| {
                let named = named.clone();
                view.update(cx, |view, cx| {
                    view.open_named_file(named, edited, window, cx);
                })
                .ok();
            })
            .child(detail)
            .into_any_element()
    }
}

fn as_tool(call: &ActivityToolCall, active: bool) -> ActivityTool {
    let ok = match call.status {
        ActivityStatus::Completed => Some(true),
        ActivityStatus::Failed => Some(false),
        _ => None,
    };
    ActivityTool::new(
        call.id.clone(),
        call.name.clone(),
        call.summary.clone(),
        ok,
        active && call.status.is_active(),
    )
}
