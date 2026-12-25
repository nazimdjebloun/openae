//! The card above the composer: what runs, at a glance, without the side
//! panel.
//!
//! Folded it is one line, saying how much runs and what the first of it
//! does. Opened, a line for each rises out of it, and a click on one of
//! those shows its latest steps or output in place. The card comes when
//! something starts and leaves a moment after the last of it ended. While
//! the side panel is open it steps aside, since the panel says the same.

use std::time::{Duration, Instant};

use agent::activity::{ActivityKind, ActivityStatus};
use gpui_kit::Role;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};

use super::console::{code, newest_lines};
use super::header::in_order;
use super::*;
use crate::chat::ui::activity_monitor::{progress_bar, step_mark, summarize};
use crate::chat::ui::steps::MARK;
use crate::chat::ui::transcript::AgentStep;
use crate::ui::glyph::swap;
use crate::ui::tight;

/// How long the card still says that everything is over.
const FAREWELL: Duration = Duration::from_secs(6);
/// How long a line that unfolds is kept in sight.
const UNFOLDING: Duration = Duration::from_millis(350);
/// The tallest the list grows before it scrolls.
const TALLEST: Pixels = px(300.);
const LINE: Pixels = px(32.);
/// What a line opened in place shows.
const STEPS: usize = 3;
const LINES: usize = 5;

/// Whether the card was last left open, for every chat.
struct TrayOpen(bool);

impl Global for TrayOpen {}

pub(in crate::chat::panel) struct Tray {
    pub(in crate::chat::panel) open: bool,
    /// The line showing more of itself, by stable id.
    pub(in crate::chat::panel) peeked: Option<String>,
    /// What the card is about: everything that ran since it came.
    batch: HashSet<String>,
    /// All of it ended.
    over: bool,
    /// The card has left, until something else starts.
    gone: bool,
    /// Counts endings, so an old one doesn't take away a new card.
    ending: usize,
    /// When a line was last opened. The list follows it as it unfolds.
    peeked_at: Option<Instant>,
    scroll: ScrollHandle,
}

impl Tray {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            open: cx.try_global::<TrayOpen>().is_some_and(|open| open.0),
            peeked: None,
            batch: HashSet::new(),
            over: false,
            gone: false,
            ending: 0,
            peeked_at: None,
            scroll: ScrollHandle::new(),
        }
    }

    /// Takes in what runs now. True when the last of it just ended.
    fn follow(&mut self, activities: &[ActivityInfo]) -> bool {
        let mut running = activities
            .iter()
            .filter(|activity| activity.status.is_active())
            .peekable();
        if running.peek().is_none() {
            let ended = !self.over && !self.batch.is_empty();
            self.over |= ended;
            return ended;
        }
        if self.over {
            self.batch.clear();
            self.over = false;
            self.gone = false;
            self.peeked = None;
        }
        for activity in running {
            if !self.batch.contains(&activity.id) {
                self.batch.insert(activity.id.clone());
            }
        }
        false
    }
}

/// "2 agents · 1 task · 1 server".
fn running_words(activities: &[ActivityInfo]) -> String {
    let counts = summarize(activities);
    [
        (counts.subagents_active, "agent"),
        (counts.background_active + counts.processes_active, "task"),
        (counts.servers_active, "server"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, noun)| format!("{count} {noun}{}", if count == 1 { "" } else { "s" }))
    .collect::<Vec<_>>()
    .join(" · ")
}

/// How everything the card is about ended.
fn ending_words(batch: &[&ActivityInfo]) -> (Glyph, Rgba, String) {
    let ended = summarize(batch.iter().copied());
    let mark = ended.ending_mark();
    let tint = match mark {
        Glyph::Done => color::success(),
        Glyph::Error => color::danger(),
        _ => color::text_tertiary(),
    };
    (mark, tint, ended.ending())
}

impl ChatPanel {
    fn toggle_tray(&mut self, cx: &mut Context<Self>) {
        let tray = &mut self.activity.tray;
        tray.open = !tray.open;
        // Folding what is over is being done with it.
        tray.gone = tray.over && !tray.open;
        cx.set_global(TrayOpen(self.activity.tray.open));
        cx.notify();
    }

    fn peek(&mut self, id: String, cx: &mut Context<Self>) {
        let tray = &mut self.activity.tray;
        if tray.peeked.as_ref() == Some(&id) {
            tray.peeked = None;
        } else {
            tray.peeked = Some(id);
            tray.peeked_at = Some(Instant::now());
        }
        cx.notify();
    }

    fn say_farewell(&mut self, cx: &mut Context<Self>) {
        self.activity.tray.ending += 1;
        let ending = self.activity.tray.ending;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FAREWELL).await;
            this.update(cx, |this, cx| {
                let tray = &mut this.activity.tray;
                // Open, somebody is reading it: it goes when they fold it.
                if tray.over && tray.ending == ending && !tray.open {
                    tray.gone = true;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The card in the column the composer is in, folded away while there
    /// is nothing to say.
    pub(in crate::chat::panel) fn activity_tray(
        &mut self,
        snapshot: &PanelSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.activity.tray.follow(&snapshot.activities) {
            self.say_farewell(cx);
        }
        let page = self.activity_page(cx);
        let tray = &self.activity.tray;
        let batch: Vec<&ActivityInfo> = in_order(&snapshot.activities)
            .into_iter()
            .filter(|activity| tray.batch.contains(&activity.id))
            .collect();
        let shown = !batch.is_empty() && !tray.gone && !self.activity.side.open;
        ui::unfold("activity-tray", shown, window, cx, |window, cx| {
            v_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .px(space::s4())
                .child(
                    v_flex()
                        .id("activity-tray-card")
                        .w_full()
                        .max_w(COLUMN_WIDTH)
                        .min_w_0()
                        .overflow_hidden()
                        .rounded(radius::XL)
                        .bg(color::raised())
                        .border_1()
                        .border_color(color::border_subtle())
                        .child(page.tray_list(tray, &batch, window, cx))
                        .child(page.tray_bar(tray, &batch, &snapshot.activities)),
                )
                .into_any_element()
        })
    }
}

impl Page {
    /// The card's own line, under the list so that it stays put as that
    /// opens: what runs, and the ways to more.
    fn tray_bar(
        &self,
        tray: &Tray,
        batch: &[&ActivityInfo],
        activities: &[ActivityInfo],
    ) -> AnyElement {
        let open = tray.open;
        let (mark, words) = if tray.over {
            let (kind, tint, words) = ending_words(batch);
            let id = SharedString::from(format!("tray-ending-{}", tray.ending));
            (glyph(id, kind, 16., tint), words)
        } else {
            let running = batch
                .iter()
                .filter(|activity| activity.status.is_active())
                .count();
            let orbit = Glyph::Agents(running.clamp(1, 6) as u8);
            (
                glyph("tray-orbit", orbit, 16., color::accent()),
                running_words(activities),
            )
        };
        // Folded, the first of them speaks for all.
        let doing = batch
            .first()
            .filter(|activity| !open && activity.status.is_active())
            .map(|activity| AgentStep::new(activity))
            .map(|step| {
                let words = if step.detail.is_empty() {
                    step.title
                } else {
                    step.detail
                };
                swap(
                    format!("tray-doing-{}-{words}", step.id),
                    shimmer(
                        "tray-doing-words",
                        words,
                        color::text_tertiary(),
                        color::text_secondary(),
                        0.,
                    ),
                )
            });
        let toggle = self.on_view(ChatPanel::toggle_tray);
        let beside = self.on_view(|view, cx| view.open_activity_panel(None, cx));
        // As tall and as far from the card's border as the lines above it, so
        // that they light up alike.
        let bar = h_flex()
            .id("activity-tray-toggle")
            .test_support()
            .role(Role::Button)
            .aria_label("Agents, tasks and servers")
            .aria_expanded(open)
            .tab_index(0)
            .w_full()
            .min_w_0()
            .h(LINE)
            .flex_shrink_0()
            .pl(space::s2())
            .pr(tight::XS)
            .gap(space::s2())
            .items_center()
            .rounded(radius::LG)
            .cursor_pointer()
            .hover(|bar| bar.bg(color::hover()))
            .active(|bar| bar.bg(color::pressed()))
            .focus_visible(|bar| bar.bg(color::selected()))
            // The composer keeps the keyboard.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, _, cx| toggle(cx))
            .child(mark)
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(text::sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color::text())
                    .child(swap(format!("tray-words-{words}"), words)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(text::xs())
                    .children(doing),
            )
            .child(
                ui::icon_button(
                    "activity-tray-beside",
                    Lucide::PanelRight,
                    "Open beside the chat",
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    beside(cx);
                }),
            )
            .child(end_chevron("tray-chevron".into(), open));
        div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .p(space::s1())
            .child(bar)
            .into_any_element()
    }

    fn tray_list(
        &self,
        tray: &Tray,
        batch: &[&ActivityInfo],
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        ui::unfold("activity-tray-list", tray.open, window, cx, |window, cx| {
            let keys: Vec<&str> = batch.iter().map(|info| info.id.as_str()).collect();
            let lines = ui::lazy_rows(
                "activity-tray-lines",
                &keys,
                LINE,
                tight::XXS,
                window,
                cx,
                |at, fresh, window, cx| self.tray_line(at, batch[at], tray, fresh, window, cx),
            );
            let scrolls = LINE * batch.len() as f32 > TALLEST;
            let scrollbar = Scrollbar::vertical(&tray.scroll)
                .viewport_from_layout()
                .mode(ScrollbarMode::Scrolling);
            div()
                .relative()
                .w_full()
                .min_w_0()
                .border_b_1()
                .border_color(color::border_subtle())
                .child(
                    div()
                        .id("activity-tray-scroll")
                        .w_full()
                        .min_w_0()
                        .max_h(TALLEST)
                        .overflow_y_scroll()
                        .track_scroll(&tray.scroll)
                        .p(space::s1())
                        .when(scrolls, |list| list.pr(size::scrollbar_lane()))
                        .child(lines),
                )
                .child(div().absolute().inset_0().child(scrollbar))
                .into_any_element()
        })
    }

    /// One activity's line, with its latest steps or output under it once
    /// it is clicked.
    fn tray_line(
        &self,
        at: usize,
        info: &ActivityInfo,
        tray: &Tray,
        fresh: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let id = info.id.clone();
        let peeked = tray.peeked.as_ref() == Some(&id);
        let step = AgentStep::new(info);
        let active = step.status.is_active();
        let peek = {
            let id = id.clone();
            self.on_view(move |view, cx| view.peek(id.clone(), cx))
        };
        let beside = {
            let id = id.clone();
            self.on_view(move |view, cx| view.open_activity_panel(Some(id.clone()), cx))
        };
        let browse = info
            .url
            .clone()
            .filter(|url| active && !url.is_empty())
            .map(|url| {
                ui::icon_button(
                    SharedString::from(format!("tray-open-{id}")),
                    Lucide::ExternalLink,
                    "Open in browser",
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url);
                })
            });
        let detail = if active && !step.detail.is_empty() {
            swap(
                format!("tray-detail-{id}-{}", step.detail),
                shimmer(
                    SharedString::from(format!("tray-detail-words-{id}")),
                    step.detail.clone(),
                    color::text_tertiary(),
                    color::text_secondary(),
                    (at as f32 * 0.37).fract(),
                ),
            )
        } else {
            div()
                .truncate()
                .text_color(if step.status == ActivityStatus::Failed {
                    color::danger()
                } else {
                    color::text_tertiary()
                })
                .child(step.detail.clone())
                .into_any_element()
        };
        // Alone, the title has the whole line.
        let title = if step.detail.is_empty() {
            div().flex_1().min_w_0()
        } else {
            div().flex_shrink_0().max_w(relative(0.5))
        };
        let detail = (!step.detail.is_empty())
            .then(|| div().flex_1().min_w_0().text_size(text::xs()).child(detail));
        let time = step.seconds(self.now).map(when::elapsed);
        let bar = progress_bar(info).filter(|_| active).map(|bar| {
            div()
                .w_full()
                .pl(px(MARK) + space::s2())
                .pr(space::s2())
                .pb(tight::LG)
                .child(bar)
        });
        let line = h_flex()
            .w_full()
            .min_w_0()
            .h(LINE)
            .gap(space::s2())
            .items_center()
            .child(step_mark("tray", &step))
            .child(
                title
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
            .children(detail)
            .children(time.map(|time| {
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(time)
            }))
            .children(browse)
            .child(
                ui::icon_button(
                    SharedString::from(format!("tray-beside-{id}")),
                    Lucide::PanelRight,
                    "Open beside the chat",
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    beside(cx);
                }),
            )
            .child(end_chevron(format!("tray-line-chevron-{id}"), peeked));
        v_flex()
            .relative()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .child(
                v_flex()
                    .id(SharedString::from(format!("activity-tray-line-{id}")))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("Peek at {}", step.title))
                    .aria_expanded(peeked)
                    .tab_index(0)
                    .w_full()
                    .min_w_0()
                    .pl(space::s2())
                    .pr(tight::XS)
                    .rounded(radius::LG)
                    .cursor_pointer()
                    .hover(|line| line.bg(color::hover()))
                    .active(|line| line.bg(color::pressed()))
                    .focus_visible(|line| line.bg(color::selected()))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(move |_, _, cx| peek(cx))
                    .child(line)
                    .children(bar),
            )
            .child(ui::unfold(
                format!("tray-peek-{id}"),
                peeked,
                window,
                cx,
                |window, cx| self.glimpse(info, window, cx),
            ))
            .children(
                tray.peeked_at
                    .filter(|at| peeked && at.elapsed() < UNFOLDING)
                    .map(|_| keep_in_sight(tray.scroll.clone())),
            )
            .with_animation(
                SharedString::from(format!("tray-line-in-{id}")),
                once(320),
                move |line, t| {
                    if !fresh {
                        return line;
                    }
                    let t = ((t - at.min(6) as f32 * 0.06) / 0.6).clamp(0., 1.);
                    line.opacity(1. - (1. - t).powi(3))
                },
            )
            .into_any_element()
    }

    /// The latest of one activity: a sub-agent's steps, then its answer; the
    /// end of anything else's output.
    fn glimpse(&self, info: &ActivityInfo, window: &mut Window, cx: &mut App) -> AnyElement {
        let slot = div()
            .w_full()
            .min_w_0()
            .pl(px(MARK) + space::s2())
            .pr(space::s2())
            .pt(tight::XXS)
            .pb(space::s2());
        let active = info.status.is_active();
        let is_agent = info.kind == ActivityKind::Subagent;
        let answered = !info.output.trim().is_empty();
        if is_agent && (active || (!answered && !info.tools.is_empty())) {
            return slot
                .child(self.last_steps(info, STEPS, window, cx))
                .into_any_element();
        }
        if !answered {
            return slot
                .child(
                    div()
                        .px(space::s2())
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(if is_agent {
                            "It left no answer"
                        } else {
                            "Nothing printed yet"
                        }),
                )
                .into_any_element();
        }
        let lines = |text: &str| {
            text.lines()
                .take(LINES)
                .map(|line| {
                    let line = if line.trim().is_empty() { " " } else { line };
                    div().w_full().truncate().child(line.to_owned())
                })
                .collect::<Vec<_>>()
        };
        let words = if is_agent {
            // The start of an answer says more than its end.
            div()
                .px(space::s2())
                .text_size(text::sm())
                .line_height(relative(1.5))
                .text_color(color::text_secondary())
                .children(lines(info.output.trim()))
        } else {
            code()
                .px(space::s3())
                .py(space::s2())
                .rounded(radius::MD)
                .bg(color::sunken())
                .children(lines(newest_lines(&info.output, LINES).0))
        };
        slot.child(words.w_full().min_w_0().overflow_hidden())
            .into_any_element()
    }
}

/// Scrolls `list` so that all of what this is laid over shows.
fn keep_in_sight(list: ScrollHandle) -> impl IntoElement {
    canvas(
        move |line, _, _| {
            let sight = list.bounds();
            let below = line.bottom() + space::s1() - sight.bottom();
            // Its own first line matters most.
            let down = below.min(line.top() - space::s1() - sight.top());
            if below > px(0.) || down < px(0.) {
                let at = list.offset();
                list.set_offset(gpui_kit::point(at.x, (at.y - down).min(px(0.))));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}

/// The mark at the end of a line that folds.
fn end_chevron(id: String, open: bool) -> Div {
    h_flex()
        .size(size::icon_button())
        .flex_shrink_0()
        .justify_center()
        .child(ui::chevron(SharedString::from(id), open))
}
