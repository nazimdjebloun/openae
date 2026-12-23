//! All activities: what runs as cards by kind, and at the bottom what is
//! over, in a drawer that opens upwards.

use agent::activity::{ActivityInfo, ActivityKind, ActivityStatus};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar, ScrollbarMode};
use gpui_kit::{AnimationExt as _, Role, Window};

use super::super::*;
use super::page::{Page, Section};
use crate::chat::ui::activity_monitor::{progress_bar, step_mark};
use crate::chat::ui::transcript::AgentStep;
use crate::ui::glyph::{once, swap};
use crate::ui::tokens;
use crate::ui::{SegmentItem, motion, segmented_control, tight};

/// How much of the tab's height the list of what is over takes at most.
const OVER_SHARE: f32 = 0.42;

/// Which activities the overview lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Filter {
    All,
    Agents,
    Tasks,
    Servers,
}

impl Filter {
    const KINDS: [Self; 3] = [Self::Agents, Self::Tasks, Self::Servers];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Agents => "Agents",
            Self::Tasks => "Tasks",
            Self::Servers => "Servers",
        }
    }

    fn takes(self, kind: ActivityKind) -> bool {
        match self {
            Self::All => true,
            Self::Agents => kind == ActivityKind::Subagent,
            Self::Tasks => matches!(kind, ActivityKind::BackgroundTask | ActivityKind::Process),
            Self::Servers => kind == ActivityKind::DevServer,
        }
    }

    fn count(self, activities: &[ActivityInfo]) -> usize {
        activities
            .iter()
            .filter(|activity| self.takes(activity.kind))
            .count()
    }
}

impl Page {
    pub(super) fn overview(
        &self,
        activities: &[ActivityInfo],
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if activities.is_empty() {
            return blank(
                Glyph::Agents(3),
                "Nothing running",
                "Sub-agents, background tasks and dev servers show up here as the agent starts them.",
            );
        }
        let filters: Vec<Filter> = std::iter::once(Filter::All)
            .chain(
                Filter::KINDS
                    .into_iter()
                    .filter(|filter| filter.count(activities) > 0),
            )
            .collect();
        // A filter whose last activity went away shows everything again.
        let picked = filters
            .iter()
            .position(|filter| *filter == self.filter)
            .unwrap_or(0);
        let filter = filters[picked];

        let mut sections: Vec<AnyElement> = Vec::new();
        let mut at = 0;
        for kind in ActivityKind::ALL {
            let running: Vec<&ActivityInfo> = activities
                .iter()
                .filter(|activity| activity.kind == kind && activity.status.is_active())
                .collect();
            if running.is_empty() || !filter.takes(kind) {
                continue;
            }
            let first = at;
            at += running.len();
            let title =
                Section::new(kind.as_persisted(), kind.section_title()).count(running.len());
            sections.push(self.section(title, window, cx, |window, cx| {
                self.rows(kind.as_persisted(), &running, first, window, cx)
            }));
        }
        let running = if sections.is_empty() {
            blank(
                Glyph::Agents(3),
                "Nothing running",
                "What has finished is listed below.",
            )
        } else {
            v_flex()
                .id("activity-overview-scroll")
                .size_full()
                .min_w_0()
                .overflow_y_scrollbar()
                .p(space::s3())
                .gap(space::s3())
                .children(sections)
                .into_any_element()
        };
        let mut over: Vec<&ActivityInfo> = activities
            .iter()
            .filter(|activity| activity.status.is_terminal() && filter.takes(activity.kind))
            .collect();
        // What ended last is what there is to look at.
        over.sort_by_key(|activity| {
            std::cmp::Reverse(activity.completed_at_ms.or(activity.started_at_ms))
        });
        v_flex()
            .size_full()
            .min_h_0()
            .children((filters.len() > 2).then(|| self.filters(filters, picked, activities)))
            .child(div().flex_1().min_h_0().w_full().min_w_0().child(running))
            .children((!over.is_empty()).then(|| self.over(&over, at, window, cx)))
            .into_any_element()
    }

    /// What is over, at the bottom of the panel: its title stays put, and the
    /// list opens up from it to a part of the height and scrolls by itself.
    fn over(
        &self,
        over: &[&ActivityInfo],
        first: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let title = Section::new("over", "Finished").count(over.len());
        let scrollbar = Scrollbar::vertical(&self.over)
            .viewport_from_layout()
            .mode(ScrollbarMode::Scrolling);
        let list = self.section(title, window, cx, |window, cx| {
            div()
                .relative()
                .w_full()
                .min_w_0()
                .child(
                    div()
                        .id("activity-over-scroll")
                        .w_full()
                        .min_w_0()
                        .max_h(self.tall * OVER_SHARE)
                        .overflow_y_scroll()
                        .track_scroll(&self.over)
                        .child(self.rows("over", over, first, window, cx)),
                )
                .child(div().absolute().inset_0().child(scrollbar))
                .into_any_element()
        });
        div()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .px(space::s3())
            .py(space::s2())
            .border_t_1()
            .border_color(color::border_subtle())
            .child(list)
            .into_any_element()
    }

    fn filters(
        &self,
        filters: Vec<Filter>,
        picked: usize,
        activities: &[ActivityInfo],
    ) -> impl IntoElement {
        let items: Vec<SegmentItem> = filters
            .iter()
            .map(|filter| {
                let label = filter.label();
                SegmentItem::new(
                    SharedString::from(format!("activity-filter-{label}")),
                    label,
                )
                .compact()
                .trailing(
                    div()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(ui::rolling(
                            &format!("activity-filter-count-{label}"),
                            filter.count(activities),
                        )),
                )
            })
            .collect();
        let view = self.view.clone();
        div()
            .flex_shrink_0()
            .w_full()
            .px(space::s3())
            .pt(space::s3())
            .child(segmented_control(items, picked, true, move |ix, _, cx| {
                let filter = filters[ix];
                view.update(cx, |view, cx| view.filter_activities(filter, cx))
                    .ok();
            }))
    }

    fn rows(
        &self,
        key: &str,
        activities: &[&ActivityInfo],
        first: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let keys: Vec<&str> = activities.iter().map(|info| info.id.as_str()).collect();
        let rows = ui::lazy_rows(
            format!("activity-{key}"),
            &keys,
            tokens::chat::ACTIVITY_ROW_GUESS,
            space::s1(),
            window,
            cx,
            |ix, fresh, _, _| self.activity(first + ix, activities[ix], fresh),
        );
        div()
            .w_full()
            .min_w_0()
            .pt(space::s1())
            .child(rows)
            .into_any_element()
    }

    /// One activity: a card while it runs, a quiet row once it is over.
    /// `fresh` once, when it joins the list, to play its entrance.
    fn activity(&self, at: usize, info: &ActivityInfo, fresh: bool) -> AnyElement {
        let id = info.id.clone();
        let step = AgentStep::new(info);
        let active = step.status.is_active();
        let open = {
            let id = id.clone();
            self.on_view(move |view, cx| view.open_activity_panel(Some(id.clone()), cx))
        };
        let browse = info
            .url
            .clone()
            .filter(|url| active && !url.is_empty())
            .map(|url| {
                ui::icon_button(
                    SharedString::from(format!("activity-open-{id}")),
                    Lucide::ExternalLink,
                    "Open in browser",
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url);
                })
            });
        let detail = (!step.detail.is_empty()).then(|| {
            let line = div().w_full().min_w_0().text_size(text::xs());
            if active {
                return line.child(swap(
                    format!("activity-doing-{id}-{}", step.detail),
                    shimmer(
                        SharedString::from(format!("activity-words-{id}")),
                        step.detail.clone(),
                        color::text_tertiary(),
                        color::text_secondary(),
                        (at as f32 * 0.37).fract(),
                    ),
                ));
            }
            line.truncate()
                .text_color(if step.status == ActivityStatus::Failed {
                    color::danger()
                } else {
                    color::text_tertiary()
                })
                .child(step.detail.clone())
        });
        let time = step.seconds(self.now).map(when::elapsed);
        let title = h_flex()
            .w_full()
            .min_w_0()
            .gap(space::s2())
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active {
                        color::text()
                    } else {
                        color::text_secondary()
                    })
                    .child(step.title.clone()),
            )
            .children(time.map(|time| {
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(time)
            }));
        let bar = progress_bar(info)
            .filter(|_| active)
            .map(|bar| div().w_full().pt(tight::MD).pb(tight::XXS).child(bar));
        h_flex()
            .id(SharedString::from(format!("activity-row-{id}")))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("Show {}", step.title))
            .tab_index(0)
            .relative()
            .w_full()
            .min_w_0()
            .items_start()
            .px(space::s3())
            .py(space::s2())
            .gap(space::s2())
            .rounded(radius::LG)
            .border_1()
            .border_color(if active {
                color::border_subtle()
            } else {
                gpui_kit::rgba(0)
            })
            .when(active, |row| row.bg(color::block_surface()))
            .cursor_pointer()
            .hover(|row| row.bg(color::hover()))
            .active(|row| row.bg(color::pressed()))
            .focus_visible(|row| row.border_color(color::accent()))
            .on_click(move |_, _, cx| open(cx))
            .child(
                div()
                    .flex_shrink_0()
                    .mt(tight::XXS)
                    .child(step_mark("activity", &step)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(tight::XXS)
                    .child(title)
                    .children(detail)
                    .children(bar),
            )
            .children(browse.map(|button| div().flex_shrink_0().child(button)))
            .with_animation(
                SharedString::from(format!("activity-row-in-{id}")),
                once(380),
                move |row, t| {
                    if !fresh {
                        return row;
                    }
                    // One after the other, the first few at least.
                    let t = ((t - at.min(6) as f32 * 0.07) / 0.55).clamp(0., 1.);
                    let shown = 1. - (1. - t).powi(3);
                    row.top(motion::RISE * (1. - shown)).opacity(shown)
                },
            )
            .into_any_element()
    }

    /// Shown when the selected activity is not in the list any more.
    pub(super) fn missing(&self) -> AnyElement {
        blank(
            Glyph::Stopped,
            "This one is gone",
            "It finished and aged out of the history, or its provider stopped reporting it.",
        )
    }
}

/// A page with nothing on it but why.
fn blank(mark: Glyph, title: &'static str, about: &'static str) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(space::s1())
        .px(space::s8())
        .pb(space::s8())
        .text_center()
        .child(
            div()
                .mb(space::s2())
                .size(tokens::chat::BLANK_MARK)
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius::LG)
                .bg(color::hover())
                .child(glyph("activity-blank", mark, 22., color::text_tertiary())),
        )
        .child(
            div()
                .text_size(text::sm())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text_secondary())
                .child(title),
        )
        .child(
            div()
                .max_w(tokens::chat::BLANK_WIDTH)
                .text_size(text::xs())
                .line_height(relative(1.5))
                .text_color(color::text_tertiary())
                .child(about),
        )
        .into_any_element()
}
