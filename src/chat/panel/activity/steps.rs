//! What a sub-agent did, step after step, on the same line as the steps in
//! the transcript.

use agent::activity::{ActivityInfo, ActivityStatus, ActivityToolCall};
use gpui_kit::{AnimationExt as _, Role, Window, ease_out_quint};

use super::super::*;
use super::page::Page;
use crate::chat::ui::activity::{
    ActivityTool, ToolCategory, ToolState, glyph_of, one_line, within,
};
use crate::chat::ui::steps::{MARK, step, step_line, step_output};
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
            let rest = ui::unfold("activity-earlier-steps", all, window, cx, |window, cx| {
                v_flex()
                    .w_full()
                    .min_w_0()
                    .children((0..earlier).map(|at| self.step(at, &tools[at], true, window, cx)))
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
            .child(self.steps_from(earlier, &tools, info.status, window, cx))
            .into_any_element()
    }

    /// The last `count` steps, for where there is no room for all.
    pub(super) fn last_steps(
        &self,
        info: &ActivityInfo,
        count: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let active = info.status.is_active();
        let calls = &info.tools[info.tools.len().saturating_sub(count)..];
        let tools: Vec<ActivityTool> = calls.iter().map(|call| as_tool(call, active)).collect();
        self.steps_from(0, &tools, info.status, window, cx)
    }

    fn steps_from(
        &self,
        first: usize,
        tools: &[ActivityTool],
        status: ActivityStatus,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        // Between two tools the agent thinks.
        let running = tools.last().is_some_and(|tool| tool.state.is_running());
        let thinking = status.is_active() && !running;
        v_flex()
            .w_full()
            .min_w_0()
            .children((first..tools.len()).map(|at| {
                let joined = at + 1 < tools.len() || thinking;
                self.step(at, &tools[at], joined, window, cx)
            }))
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

    /// One step. A click unfolds what came of it.
    fn step(
        &self,
        at: usize,
        tool: &ActivityTool,
        joined: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let detail = tool.row_detail_in(&self.root);
        let failed = tool.state == ToolState::Failed;
        let key = SharedString::from(format!("step:{}", tool.key));
        let open = self.is_open(&key, false);
        let flip = {
            let key = key.clone();
            self.on_view(move |view, cx| view.flip_section(key.clone(), cx))
        };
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
        let line = step_line()
            .id(SharedString::from(format!(
                "activity-step-row-{}",
                tool.key
            )))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{} {}, {}", tool.verb, detail, tool.state.word()))
            .aria_expanded(open)
            .rounded(radius::MD)
            .cursor_pointer()
            .hover(|row| row.bg(color::hover()))
            .active(|row| row.bg(color::pressed()))
            .on_click(move |_, _, cx| flip(cx))
            .child(mark);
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
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if failed {
                        color::danger()
                    } else {
                        color::text_tertiary()
                    })
                    .child(detail),
            )
        };
        let line = line.children(self.step_beside(at, tool)).child(ui::chevron(
            SharedString::from(format!("activity-step-chevron-{}", tool.key)),
            open,
        ));
        let id = format!("activity-step-{at}");
        let output = ui::unfold(
            format!("activity-step-fold-{}", tool.key),
            open,
            window,
            cx,
            |_, _| step_output(&id, tool, &self.root),
        );
        step(joined)
            .child(line)
            .child(output)
            .with_animation(
                SharedString::from(format!("activity-step-in-{}", tool.key)),
                once(260).with_easing(ease_out_quint()),
                |row, t| row.top(motion::SLIDE * (1. - t)).opacity(t),
            )
            .into_any_element()
    }

    /// The button that opens the file a step is about beside the chat: what
    /// changed in it after an edit, the file itself after a read.
    fn step_beside(&self, at: usize, tool: &ActivityTool) -> Option<impl IntoElement> {
        let edited = tool.category == ToolCategory::Edit;
        let is_file = edited || tool.category == ToolCategory::Read;
        let about = tool.about.as_ref().unwrap_or(&tool.summary);
        if !is_file || tool.state == ToolState::Failed || about.trim().is_empty() {
            return None;
        }
        let name = within(&self.root, &one_line(about));
        let tip = if edited {
            format!("Show what changed in {name} beside the chat")
        } else {
            format!("Open {name} beside the chat")
        };
        let (view, named) = (self.view.clone(), about.clone());
        Some(
            ui::icon_button(
                SharedString::from(format!("activity-step-beside-{at}")),
                Lucide::PanelRightOpen,
                tip,
            )
            .compact()
            .on_click(move |_, window, cx| {
                // The line it is on folds at a click.
                cx.stop_propagation();
                let named = named.clone();
                view.update(cx, |view, cx| {
                    view.open_named_file(named, edited, window, cx);
                })
                .ok();
            }),
        )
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
