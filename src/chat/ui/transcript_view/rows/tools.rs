//! The tool calls of a step, tied together on a line, each unfolding what it
//! printed.

use std::path::PathBuf;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Role, SharedString, WeakEntity, Window, div, px};

use super::{MARK, RowView, TranscriptView, quiet_time, step, step_line};
use crate::chat::ui::activity::{self, ActivityGroup, ActivityTool, ToolState};
use crate::chat::ui::steps::step_output;
use crate::chat::ui::transcript_view::links::{Beside, link_key, open_picture};
use crate::ui::glyph::{Glyph, glyph, resting, shimmer, swap};
use crate::ui::pictures::Picture;
use crate::ui::tokens;
use crate::ui::{self, IconButton, color, radius, space, text, tight};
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
            .children(
                self.group_beside(group)
                    .map(|beside| self.beside_button(format!("group-beside-{index}"), beside)),
            )
            .child(ui::chevron(
                SharedString::from(format!("group-chevron-{}", group.key)),
                open,
            ));

        let fold_key = format!("group-fold-{}", group.key);
        let body = ui::unfold(fold_key, open, window, cx, |window, cx| {
            self.steps(index, group, window, cx)
        });
        // Folded, the group's line stands for all of its steps.
        let looking = group.tools.iter().enumerate().filter(|_| !open);
        let looking = self.looking_at(
            index,
            format!("group-looking-{}", group.key),
            looking,
            window,
            cx,
        );
        v_flex()
            .w_full()
            .child(header)
            .child(looking)
            .child(body)
            .into_any_element()
    }

    /// What a whole group can be opened as: all of its steps that are about
    /// something are about the same.
    fn group_beside(&self, group: &ActivityGroup) -> Option<Beside> {
        let mut all = group.tools.iter().filter_map(|tool| self.beside(tool));
        let first = all.next()?;
        all.all(|other| other == first).then_some(first)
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

    /// One tool call: its glyph, what it did and to what, how long it took,
    /// and a button that opens what it is about beside the chat. A click
    /// anywhere else on it unfolds what came of it.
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
        let detail = tool.row_detail_in(&self.root);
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
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(if tool.state == ToolState::Failed {
                            color::danger()
                        } else {
                            color::text_tertiary()
                        })
                        .child(detail.clone()),
                )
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
            .children(
                self.beside(tool)
                    .map(|beside| self.beside_button(format!("tool-beside-{index}-{at}"), beside)),
            )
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
        // Unfolded, it shows them anyway.
        let looking = (!expanded).then_some((at, tool)).into_iter();
        let looking = self.looking_at(
            index,
            format!("tool-looking-{}-{at}", tool.key),
            looking,
            window,
            cx,
        );
        step(joined)
            .child(header)
            .child(looking)
            .child(output)
            .into_any_element()
    }

    /// What an unfolded tool call shows: the pictures it saw, and what came of
    /// it unless that only named them.
    fn tool_result(&self, index: usize, at: usize, tool: &ActivityTool) -> AnyElement {
        let id = format!("tool-{index}-{at}");
        let seen = self.links.get(&link_key(tool)).map(|named| &named.seen);
        let Some(seen) = seen.filter(|seen| !seen.pictures.is_empty()) else {
            return step_output(&id, tool, &self.root);
        };
        let words = !tool.summary.trim().is_empty() && !seen.bare;
        v_flex()
            .w_full()
            .min_w_0()
            .child(self.previews(index, at, "seen", seen.pictures.clone()))
            .children(words.then(|| step_output(&id, tool, &self.root)))
            .into_any_element()
    }

    /// Pictures under the words of the call at `at`. A click opens the viewer.
    fn previews(&self, index: usize, at: usize, id: &str, pictures: Vec<Picture>) -> Div {
        let view = self.view.clone();
        // Under the words, as the output is.
        div()
            .pl(space::s2() + px(MARK) + space::s2())
            .pr(space::s2())
            .pt(space::s1())
            .pb(space::s2())
            .child(ui::pictures::previews(
                format!("{id}-{index}-{at}"),
                pictures,
                move |picture, window, cx| {
                    open_picture(&view, index, at, picture, window, cx);
                },
            ))
    }

    /// The pictures the agent looks at right now, under the line they belong
    /// to. They fold away by themselves a moment after it is done with them.
    fn looking_at<'a>(
        &self,
        index: usize,
        id: String,
        calls: impl DoubleEndedIterator<Item = (usize, &'a ActivityTool)>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let newest = calls.rev().find_map(|(at, tool)| {
            let pictures = self.pictures.get(&tool.key)?;
            self.clocks
                .showed_pictures(&tool.key)
                .then_some((at, tool, pictures))
        });
        let open = newest.is_some_and(|(_, tool, _)| self.clocks.shows_pictures(&tool.key));
        ui::unfold(id, open, window, cx, |_, _| match newest {
            Some((at, _, pictures)) => self
                .previews(index, at, "looking", pictures.clone())
                .into_any_element(),
            None => div().into_any_element(),
        })
    }

    /// What `tool` can be opened beside the chat as.
    fn beside(&self, tool: &ActivityTool) -> Option<Beside> {
        Beside::of(tool, self.links.get(&link_key(tool)))
    }

    /// The button that opens it, there without unfolding anything.
    fn beside_button(&self, id: String, beside: Beside) -> IconButton {
        let view = self.view.clone();
        ui::icon_button(
            SharedString::from(id),
            Lucide::PanelRightOpen,
            beside.tip(&self.root),
        )
        .compact()
        .on_click(move |_, _, cx| {
            // The line it is on folds at a click.
            cx.stop_propagation();
            beside.open(&view, cx);
        })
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
