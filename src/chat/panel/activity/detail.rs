//! One activity in full. What it is and how it stands comes first, then
//! what a person opens it for: a sub-agent's steps and answer, a server's
//! address, a task's output. The rest is folded away under "Details", and
//! stopping it has a bar of its own at the bottom.

use agent::activity::{ActivityConfidence, ActivityInfo, ActivityKind, ActivityStatus};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{Role, Window};

use super::super::*;
use super::console::command;
use super::page::{Page, Section};
use crate::chat::ui::activity_monitor::{
    duration_text, meta_row, model_line, progress_bar, progress_line, provider_mark, provider_name,
    state_glyph, status_tint, step_mark,
};
use crate::chat::ui::transcript::{AgentStep, agent_message_with_id, animated_error_detail};
use crate::ui::tight;
use crate::ui::tokens;
use crate::ui::wash_chip;

/// A task longer than this starts cut off.
const LONG_TASK: usize = 420;
const TASK_LINES: usize = 7;

/// What a provider said, unless it said nothing.
fn said(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|text| !text.trim().is_empty())
}

impl Page {
    pub(super) fn detail(
        &self,
        info: &ActivityInfo,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let active = info.status.is_active();
        let is_agent = info.kind == ActivityKind::Subagent;
        let mut parts: Vec<AnyElement> = Vec::new();
        parts.extend(self.address(info));
        if let Some(error) = said(&info.error) {
            let key = format!("activity-error-{}", info.id);
            parts.push(animated_error_detail(key, error));
        }
        parts.extend(said(&info.command).map(command));
        let task = said(&info.prompt).filter(|task| said(&info.command) != Some(*task));
        if let Some(task) = task {
            let title = Section::new("task", "Task");
            parts.push(self.section(title, window, cx, |_, _| self.task(task)));
        }
        if is_agent && (active || !info.tools.is_empty()) {
            let mut title = Section::new("steps", "Steps");
            if !info.tools.is_empty() {
                title = title.count(info.tools.len());
            }
            parts.push(self.section(title, window, cx, |window, cx| self.steps(info, window, cx)));
        }
        if !info.output.trim().is_empty() {
            parts.push(if is_agent {
                let copied = info.output.clone();
                let title = Section::new("answer", if active { "So far" } else { "Answer" })
                    .action(ui::copy_button("activity-copy-output", "Copy", move |_| {
                        copied.clone()
                    }));
                self.section(title, window, cx, |_, _| answer(info))
            } else {
                self.console(info)
            });
        }
        if !info.resources.is_empty() {
            let title = Section::new("files", "Files").count(info.resources.len());
            parts.push(self.section(title, window, cx, |_, _| self.files(&info.resources)));
        }
        let title = Section::new("facts", "Details").starts_open(false);
        parts.push(self.section(title, window, cx, |_, _| self.facts(info)));
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                v_flex()
                    .id(SharedString::from(format!("activity-detail-{}", info.id)))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .min_w_0()
                    .overflow_y_scrollbar()
                    .px(space::s3())
                    .pt(space::s4())
                    .pb(space::s6())
                    .gap(space::s3())
                    .child(self.head(info))
                    .children(parts),
            )
            .children(self.stop_bar(info))
            .into_any_element()
    }

    /// The name, how it stands, and who does it.
    fn head(&self, info: &ActivityInfo) -> Div {
        let step = AgentStep::new(info);
        let active = step.status.is_active();
        let about = said(&info.description)
            .filter(|about| *about != info.title && said(&info.command) != Some(*about))
            .map(str::to_owned);
        // The session's model is no fact about this one; "Details" has it.
        let model = said(&info.model)
            .filter(|_| info.model_reported)
            .map(display_model_name)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| provider_name(&info.provider));
        let inferred = info.confidence == ActivityConfidence::Inferred;
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .px(space::s2())
            .gap(space::s2())
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(space::s2())
                    .items_start()
                    .child(
                        div()
                            .flex_shrink_0()
                            .mt(tight::XS)
                            .child(step_mark("activity-head", &step)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(text::base())
                            .line_height(relative(1.4))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text())
                            .line_clamp(3)
                            .child(step.title.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .mt(tight::XS)
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(duration_text(info, self.now)),
                    ),
            )
            .children(about.map(|about| {
                div()
                    .text_size(text::xs())
                    .line_height(relative(1.5))
                    .text_color(color::text_secondary())
                    .line_clamp(4)
                    .child(about)
            }))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(space::s1())
                    .child(ui::state_chip(
                        SharedString::from(format!("activity-state-{}", info.status.word())),
                        info.status.word(),
                        state_glyph(info.status),
                        status_tint(info.status),
                    ))
                    .child(ui::mark_chip(
                        model,
                        provider_mark(info, size::icon_xs()),
                        color::text_secondary(),
                    ))
                    .children(
                        said(&info.agent_type)
                            .map(|kind| wash_chip(kind.to_owned(), color::text_secondary(), None)),
                    )
                    .children(inferred.then(|| {
                        let label = if info.kind == ActivityKind::DevServer {
                            "Looks like a server"
                        } else {
                            "Inferred"
                        };
                        wash_chip(label, color::warning(), Some(Lucide::Info))
                    })),
            )
            .children(progress_bar(info).filter(|_| active))
            .children(progress_line(info).filter(|_| active).map(|line| {
                div()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(ui::rolling("activity-progress", line))
            }))
    }

    /// Where a server answers, with the way there.
    fn address(&self, info: &ActivityInfo) -> Option<AnyElement> {
        let url = said(&info.url)?.to_owned();
        let active = info.status.is_active();
        let (copied, open) = (url.clone(), url.clone());
        let (mark, ink) = if active {
            (
                glyph("activity-address", Glyph::Run, 14., color::success()),
                color::text(),
            )
        } else {
            (
                resting(Glyph::Stopped, 14., color::text_tertiary()).into_any_element(),
                color::text_tertiary(),
            )
        };
        Some(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .h(tokens::chat::ADDRESS_BAR)
                .pl(space::s3())
                .pr(space::s2())
                .gap(space::s2())
                .items_center()
                .rounded(radius::LG)
                .border_1()
                .border_color(color::border_subtle())
                .bg(color::block_surface())
                .child(mark)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(ui::fonts::code())
                        .text_size(text::xs())
                        .text_color(ink)
                        .child(url),
                )
                .child(ui::copy_button(
                    "activity-copy-url",
                    "Copy address",
                    move |_| copied.clone(),
                ))
                .children(active.then(|| {
                    Button::new("activity-open-url")
                        .label("Open")
                        .icon(Lucide::ExternalLink)
                        .secondary()
                        .xsmall()
                        .on_click(move |_, _, cx| cx.open_url(&open))
                }))
                .into_any_element(),
        )
    }

    /// What it was asked to do.
    fn task(&self, task: &str) -> AnyElement {
        let task = task.trim();
        let long = task.len() > LONG_TASK || task.lines().count() > TASK_LINES;
        let whole = !long || self.is_open("whole-task", false);
        let flip = self.on_view(|view, cx| view.flip_section("whole-task", cx));
        v_flex()
            .w_full()
            .min_w_0()
            .px(space::s2())
            .pt(space::s1())
            .gap(space::s1())
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .pl(space::s3())
                    .border_l_2()
                    .border_color(color::border())
                    .text_size(text::sm())
                    .line_height(relative(1.55))
                    .text_color(color::text_secondary())
                    .when(!whole, |text| text.line_clamp(TASK_LINES))
                    .child(task.to_owned()),
            )
            .children(long.then(|| {
                h_flex().child(
                    Button::new("activity-whole-task")
                        .label(if whole { "Show less" } else { "Show all" })
                        .ghost()
                        .xsmall()
                        .on_click(move |_, _, cx| flip(cx)),
                )
            }))
            .into_any_element()
    }

    /// The files and other things it named, each opening beside the chat.
    fn files(&self, files: &[String]) -> AnyElement {
        v_flex()
            .w_full()
            .min_w_0()
            .children(files.iter().enumerate().map(|(ix, file)| {
                let name = file.rsplit(['/', '\\']).next().unwrap_or(file).to_owned();
                let (view, named, tip) = (self.view.clone(), file.clone(), file.clone());
                h_flex()
                    .id(("activity-file", ix))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("Open {file}"))
                    .tab_index(0)
                    .w_full()
                    .min_w_0()
                    .h(size::control())
                    .px(space::s2())
                    .gap(space::s2())
                    .items_center()
                    .rounded(radius::MD)
                    .cursor_pointer()
                    .hover(|row| row.bg(color::hover()))
                    .active(|row| row.bg(color::pressed()))
                    .focus_visible(|row| row.bg(color::selected()))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(move |_, window, cx| {
                        let named = named.clone();
                        view.update(cx, |view, cx| {
                            view.open_named_file(named, false, window, cx);
                        })
                        .ok();
                    })
                    .child(ui::file_icon(&name))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(text::sm())
                            .text_color(color::text_secondary())
                            .child(name),
                    )
            }))
            .into_any_element()
    }

    /// What is known about it that nobody opens it for.
    fn facts(&self, info: &ActivityInfo) -> AnyElement {
        let ago = |at: i64| when::ago(((self.now - at) / 1000).max(0));
        let mut facts: Vec<(&'static str, String)> = vec![
            ("Provider", provider_name(&info.provider)),
            (
                "Model",
                model_line(info).unwrap_or_else(|| "Not reported by the provider".to_owned()),
            ),
        ];
        if info.confidence == ActivityConfidence::Inferred {
            let why = "Worked out by openAE from the command or its output";
            facts.push(("Kind", why.to_owned()));
        }
        let ended = match info.status {
            ActivityStatus::Failed => "Failed",
            ActivityStatus::Completed => "Finished",
            _ => "Stopped",
        };
        facts.extend(info.started_at_ms.map(|at| ("Started", ago(at))));
        facts.extend(info.completed_at_ms.map(|at| (ended, ago(at))));
        facts.extend(info.exit_code.map(|code| ("Exit code", code.to_string())));
        facts.extend(info.pid.map(|pid| ("Process", pid.to_string())));
        facts.extend(info.port.map(|port| ("Port", port.to_string())));
        facts.extend(said(&info.cwd).map(|cwd| ("Folder", cwd.to_owned())));
        facts.extend(said(&info.native_id).map(|id| ("ID", id.to_owned())));
        v_flex()
            .w_full()
            .min_w_0()
            .px(space::s2())
            .pt(space::s1())
            .gap(space::s2())
            .children(facts.iter().map(|(label, value)| meta_row(label, value)))
            .into_any_element()
    }

    /// The bar that stops it, when openAE really can. It has to be held, as
    /// what is stopped doesn't come back.
    fn stop_bar(&self, info: &ActivityInfo) -> Option<Div> {
        if !info.can_stop || !info.status.is_active() {
            return None;
        }
        let id = info.id.clone();
        let stop = self.on_view(move |view, cx| {
            let conversation = view.conversation_id.clone();
            view.store.update(cx, |store, cx| {
                store.stop_activity(&conversation, &id, cx);
            });
        });
        let time = duration_text(info, self.now);
        let words = if time.is_empty() {
            info.status.word().to_owned()
        } else {
            format!("Running for {time}")
        };
        Some(
            h_flex()
                .flex_shrink_0()
                .w_full()
                .h(tokens::chat::STOP_BAR)
                .pl(space::s3() + space::s2())
                .pr(space::s3())
                .gap(space::s2())
                .items_center()
                .border_t_1()
                .border_color(color::border_subtle())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(words),
                )
                .child(
                    ui::hold_button("activity-stop", "Hold to stop", move |_, cx| stop(cx))
                        .icon(Lucide::CircleStop),
                ),
        )
    }
}

/// What a sub-agent answered.
fn answer(info: &ActivityInfo) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .px(space::s2())
        .pt(space::s1())
        .child(agent_message_with_id(
            SharedString::from(format!("activity-answer-{}", info.id)),
            info.output.trim(),
        ))
        .into_any_element()
}
