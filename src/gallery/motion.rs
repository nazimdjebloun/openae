//! The moving parts: what the agent is doing, what a thread needs, and what
//! a click gives back. Sending, stopping, permissions and tool calls play in
//! the agent sidebar section's chat.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Role, Window, div, px};

use super::{columns, exhibit};
use crate::ui::glyph::{Glyph, glyph, shimmer, swap};
use crate::ui::{
    Button, Picked, check_box, chevron, color, copy_button, hold_button, line_counts, radius,
    retry_icon, rolling, skeleton, space, text, unfold,
};

/// The width the samples are drawn at.
const SAMPLE: f32 = 272.;

const FILES: [(&str, usize, usize); 3] = [
    ("sidebar.rs", 8, 6),
    ("scroll_anchor.rs", 23, 0),
    ("scrolling.md", 3, 2),
];

const ACTIVITY: [(Glyph, &str); 13] = [
    (Glyph::Think, "Thinking"),
    (Glyph::Search, "Searching the codebase"),
    (Glyph::Read, "Reading sidebar.rs"),
    (Glyph::Edit, "Editing sidebar.rs"),
    (Glyph::Run, "Running cargo check"),
    (Glyph::Test, "Testing the sidebar"),
    (Glyph::Compact, "Compacting context"),
    (Glyph::Stream, "Writing the reply"),
    (Glyph::Diff, "Applying the patch"),
    (Glyph::Terminal, "Starting npm run dev"),
    (Glyph::Browser, "Opening localhost:3000"),
    (Glyph::Agents(3), "3 sub-agents working"),
    (Glyph::Spin, "Loading"),
];

/// What the click samples show.
#[derive(Default)]
pub(super) struct Motion {
    step: usize,
    retries: usize,
    open: bool,
    staged: [bool; 3],
    discarded: usize,
    /// Which state the walking tab is in.
    pub(super) tab_state: usize,
}

impl Motion {
    fn states() -> Vec<AnyElement> {
        [
            (Glyph::Waiting, color::text_secondary(), "Waiting on agents"),
            (Glyph::Permission, color::permission(), "Needs permission"),
            (Glyph::Ask, color::info(), "Has a question"),
            (Glyph::Limit(0.35), color::warning(), "Limit hit"),
            (Glyph::Error, color::danger(), "Error"),
            (Glyph::Queued, color::text_tertiary(), "Queued"),
            (Glyph::Paused, color::text_tertiary(), "Paused"),
            (Glyph::Stopped, color::text_tertiary(), "Interrupted"),
            (Glyph::Draft, color::draft(), "Draft"),
            (Glyph::Done, color::success(), "Done"),
        ]
        .into_iter()
        .enumerate()
        .map(|(ix, (kind, tint, label))| {
            cell(
                glyph(("motion-state", ix), kind, 16., tint),
                div()
                    .text_color(color::text_secondary())
                    .child(label)
                    .into_any_element(),
            )
        })
        .collect()
    }

    fn activity() -> Vec<AnyElement> {
        ACTIVITY
            .into_iter()
            .enumerate()
            .map(|(ix, (kind, label))| {
                cell(
                    glyph(("motion-activity", ix), kind, 16., color::accent()),
                    shimmer(
                        ("motion-activity-words", ix),
                        label,
                        color::text_secondary(),
                        color::text(),
                        (ix as f32 * 0.37).fract(),
                    ),
                )
            })
            .collect()
    }

    /// One line that becomes the next step's.
    fn status_line(&self, cx: &mut Context<Self>) -> AnyElement {
        let (kind, label) = ACTIVITY[self.step % ACTIVITY.len()];
        h_flex()
            .gap(space::s3())
            .items_center()
            .child(glyph("motion-line", kind, 16., color::accent()))
            .child(div().flex_1().min_w_0().child(swap(
                format!("motion-line-{label}"),
                shimmer(
                    "motion-line-words",
                    label,
                    color::text_secondary(),
                    color::text(),
                    0.,
                ),
            )))
            .child(
                Button::new("motion-line-next")
                    .label("Next step")
                    .secondary()
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step += 1;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn fold(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        const LINES: [&str; 3] = [
            "Checking app v0.1.0",
            "Finished dev profile",
            "0 errors, 2 warnings",
        ];
        v_flex()
            .w_full()
            .rounded(radius::LG)
            .border_1()
            .border_color(color::border_subtle())
            .bg(color::sunken())
            .overflow_hidden()
            .child(
                h_flex()
                    .id("motion-fold")
                    .role(Role::Button)
                    .aria_label("Show the output")
                    .aria_expanded(self.open)
                    .h(px(34.))
                    .px(space::s3())
                    .gap(space::s2())
                    .items_center()
                    // Inside the card's border: clipping is square, so the
                    // hover fill has to have the card's corners itself.
                    .rounded_t(radius::LG - px(1.))
                    .when(!self.open, |row| row.rounded_b(radius::LG - px(1.)))
                    .cursor_pointer()
                    .hover(|row| row.bg(color::hover()))
                    .active(|row| row.bg(color::pressed()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open = !this.open;
                        cx.notify();
                    }))
                    .child(chevron("motion-fold-mark", self.open))
                    .child(div().flex_1().child("Ran cargo check"))
                    .child(div().text_color(color::text_tertiary()).child("1.2s")),
            )
            .child(unfold("motion-fold-body", self.open, window, cx, |_, _| {
                v_flex()
                    .pl(px(32.))
                    .pb(space::s2())
                    .gap(px(4.))
                    .text_size(text::xs())
                    .text_color(color::text_secondary())
                    .children(LINES)
                    .into_any_element()
            }))
            .into_any_element()
    }

    /// Files to tick, with the box over them that stands for all three.
    fn staging(&self, cx: &mut Context<Self>) -> AnyElement {
        let picked = self.staged.iter().filter(|staged| **staged).count();
        let sum = |count: fn(&(&str, usize, usize)) -> usize| {
            FILES
                .iter()
                .zip(self.staged)
                .filter(|(_, staged)| *staged)
                .map(|(file, _)| count(file))
                .sum::<usize>()
        };
        let row = |id: usize| {
            h_flex()
                .id(("motion-stage", id))
                .role(Role::CheckBox)
                .h(px(28.))
                .px(space::s2())
                .gap(space::s2())
                .items_center()
                .rounded(radius::MD)
                .cursor_pointer()
                .hover(|row| row.bg(color::hover()))
        };
        v_flex()
            .w_full()
            .child(
                row(FILES.len())
                    .aria_label("All files")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let all = this.staged.iter().all(|staged| *staged);
                        this.staged = [!all; 3];
                        cx.notify();
                    }))
                    .child(check_box(
                        "motion-stage-all",
                        match picked {
                            0 => Picked::None,
                            3 => Picked::All,
                            _ => Picked::Some,
                        },
                    ))
                    .child(
                        h_flex()
                            .flex_1()
                            .gap(px(4.))
                            .child(rolling("motion-stage-count", picked))
                            .child("staged"),
                    )
                    .child(line_counts(
                        "motion-stage-lines",
                        sum(|file| file.1),
                        sum(|file| file.2),
                    )),
            )
            .children(FILES.into_iter().enumerate().map(|(ix, (file, _, _))| {
                row(ix)
                    .aria_label(file)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.staged[ix] = !this.staged[ix];
                        cx.notify();
                    }))
                    .child(check_box(
                        ("motion-stage-box", ix),
                        if self.staged[ix] {
                            Picked::All
                        } else {
                            Picked::None
                        },
                    ))
                    .child(file)
            }))
            .into_any_element()
    }

    fn small_clicks(&self, cx: &mut Context<Self>) -> AnyElement {
        let discarded = cx.weak_entity();
        h_flex()
            .gap(space::s2())
            .items_center()
            .child(copy_button("motion-copy", "Copy", |_| {
                "Copied from the design system".to_owned()
            }))
            .child(
                h_flex()
                    .id("motion-retry")
                    .role(Role::Button)
                    .aria_label("Try again")
                    .size(px(24.))
                    .items_center()
                    .justify_center()
                    .rounded(radius::MD)
                    .cursor_pointer()
                    .hover(|button| button.bg(color::hover()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.retries += 1;
                        cx.notify();
                    }))
                    .child(retry_icon(
                        "motion-retry-icon",
                        self.retries,
                        14.,
                        color::text_secondary(),
                    )),
            )
            .child(hold_button(
                "motion-hold",
                "Hold to discard",
                move |_, cx| {
                    discarded
                        .update(cx, |this, cx| {
                            this.discarded += 1;
                            cx.notify();
                        })
                        .ok();
                },
            ))
            .children((self.discarded > 0).then(|| {
                h_flex()
                    .gap(px(4.))
                    .text_color(color::text_tertiary())
                    .child(rolling("motion-hold-count", self.discarded))
                    .child("discarded")
            }))
            .into_any_element()
    }
}

impl Render for Motion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let samples = [
            ("One line, step after step", self.status_line(cx)),
            ("Copy, try again, hold to discard", self.small_clicks(cx)),
            ("Stage files", self.staging(cx)),
            ("Open a tool call", self.fold(window, cx)),
            ("Still being read", loading_rows()),
        ];
        v_flex()
            .gap(space::s4())
            .child(super::tab_states::tab_states(self.tab_state, cx))
            .child(exhibit("What the agent is doing", grid(Self::activity())))
            .child(exhibit("What a thread needs", grid(Self::states())))
            .child(columns(
                samples
                    .into_iter()
                    .map(|(name, sample)| {
                        exhibit(
                            name,
                            div()
                                .w(px(SAMPLE))
                                .max_w_full()
                                .text_size(text::sm())
                                .text_color(color::text())
                                .child(sample),
                        )
                    })
                    .collect(),
            ))
    }
}

fn loading_rows() -> AnyElement {
    v_flex()
        .w_full()
        .gap(space::s2())
        .children((0..4usize).map(|ix| {
            skeleton(
                ("motion-skeleton", ix),
                ix,
                div()
                    .h(px(10.))
                    .w(px(SAMPLE - 36. * ix as f32))
                    .rounded_full()
                    .bg(color::hover()),
            )
        }))
        .into_any_element()
}

fn grid(cells: Vec<AnyElement>) -> Div {
    h_flex()
        .flex_wrap()
        .gap_x(space::s6())
        .gap_y(space::s1())
        .children(cells)
}

/// A glyph and its words, in one cell of the grid.
fn cell(glyph: AnyElement, words: AnyElement) -> AnyElement {
    h_flex()
        .w(px(208.))
        .h(px(32.))
        .gap(space::s3())
        .items_center()
        .text_size(text::sm())
        .child(glyph)
        .child(words)
        .into_any_element()
}
