//! The bar under a diff that steps through its changes, and the strip that
//! shows where in the file they are.

use std::rc::Rc;

use git::diff::{PatchLine, change_blocks};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::diff::{DiffLinePosition, DiffLineRange, DiffSide, DiffState};
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Entity, IntoElement, SharedString, Window, div, px,
};

use super::counts::rolling;
use super::icon_button::icon_button;
use crate::ui::glyph::{drawing, snap};
use crate::ui::tokens::{color, space, text};

/// The bar's height.
const STEPS_BAR: f32 = 36.;
/// The strip's width.
const MAP: f32 = 96.;

/// One run of changed lines in a diff.
#[derive(Debug, Clone)]
pub struct DiffChange {
    /// Where it starts and how long it is, as shares of the diff.
    at: f32,
    length: f32,
    added: usize,
    removed: usize,
    /// Its lines, to scroll to and pick in the diff.
    range: DiffLineRange,
}

impl DiffChange {
    /// The changes in `lines`, for the file the diff widget calls `path`.
    pub fn all(path: SharedString, lines: &[PatchLine]) -> Rc<[Self]> {
        let total = lines.len().max(1) as f32;
        change_blocks(lines)
            .into_iter()
            .filter_map(|block| {
                let run = &lines[block.clone()];
                let ends = |side: fn(&PatchLine) -> Option<usize>| {
                    let mut numbers = run.iter().filter_map(side);
                    let first = numbers.next()?;
                    Some((first, numbers.next_back().unwrap_or(first)))
                };
                let range = |side, (from, to)| DiffLineRange::new(path.clone(), side, from, to);
                let range = match (ends(|line| line.old), ends(|line| line.new)) {
                    (Some((from, _)), Some((_, to))) => {
                        range(DiffSide::Original, (from, to)).with_end_side(DiffSide::Modified)
                    }
                    (Some(removed), None) => range(DiffSide::Original, removed),
                    (None, Some(added)) => range(DiffSide::Modified, added),
                    (None, None) => return None,
                };
                Some(Self {
                    at: block.start as f32 / total,
                    length: run.len() as f32 / total,
                    added: run.iter().filter(|line| line.old.is_none()).count(),
                    removed: run.iter().filter(|line| line.new.is_none()).count(),
                    range,
                })
            })
            .collect()
    }

    /// Its first line, as the diff widget scrolls to it.
    pub fn start(&self) -> DiffLinePosition {
        DiffLinePosition::new(
            self.range.path().clone(),
            self.range.side(),
            self.range.start(),
        )
    }
}

type Actions = Box<dyn FnOnce(usize) -> Vec<AnyElement>>;

/// The bar itself: to the previous and next change, which one is on show,
/// and what can be done to it.
#[derive(IntoElement)]
pub struct DiffSteps {
    state: Entity<DiffState>,
    changes: Rc<[DiffChange]>,
    /// The change on show, which the caller keeps.
    at: Entity<usize>,
    tail: usize,
    map: bool,
    picks: bool,
    actions: Option<Actions>,
}

impl DiffSteps {
    pub fn new(state: &Entity<DiffState>, changes: &Rc<[DiffChange]>, at: &Entity<usize>) -> Self {
        Self {
            state: state.clone(),
            changes: changes.clone(),
            at: at.clone(),
            tail: 0,
            map: false,
            picks: true,
            actions: None,
        }
    }

    /// Names the unchanged lines left out after the last change.
    pub fn tail(mut self, tail: usize) -> Self {
        self.tail = tail;
        self
    }

    /// Shows the strip in the bar.
    pub fn with_map(mut self) -> Self {
        self.map = true;
        self
    }

    /// Only scrolls to a change, without picking its lines.
    pub fn without_picking(mut self) -> Self {
        self.picks = false;
        self
    }

    /// What can be done to the change on show, given its place.
    pub fn actions(mut self, actions: impl FnOnce(usize) -> Vec<AnyElement> + 'static) -> Self {
        self.actions = Some(Box::new(actions));
        self
    }
}

impl RenderOnce for DiffSteps {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let count = self.changes.len();
        let current = (*self.at.read(cx)).min(count.saturating_sub(1));
        let step = |id: &'static str, icon: Lucide, label: &'static str, to: usize| {
            let (state, at, changes) = (self.state.clone(), self.at.clone(), self.changes.clone());
            let picks = self.picks;
            icon_button(id, icon, label).on_click(move |_, _, cx| {
                cx.stop_propagation();
                let Some(change) = changes.get(to) else {
                    return;
                };
                at.update(cx, |at, cx| {
                    *at = to;
                    cx.notify();
                });
                state.update(cx, |state, cx| {
                    state.scroll_to_line(change.start(), cx);
                    if picks {
                        state.set_selected_lines(Some(change.range.clone()), cx);
                    }
                });
            })
        };
        let place = if count > 1 {
            h_flex()
                .px(space::s1())
                .gap(px(4.))
                .child("Change")
                .child(
                    div()
                        .text_color(color::text_secondary())
                        .child(rolling("diff-step-at", current + 1)),
                )
                .child(format!("of {count}"))
        } else {
            h_flex().px(space::s1()).child("1 change")
        };
        let tail = match self.tail {
            0 => None,
            1 => Some("1 unchanged line below".to_owned()),
            n => Some(format!("{n} unchanged lines below")),
        };
        h_flex()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .h(px(STEPS_BAR))
            .px(space::s2())
            .gap(px(2.))
            .items_center()
            .border_t_1()
            .border_color(color::border_subtle())
            .bg(color::panel())
            .text_size(text::xs())
            .text_color(color::text_tertiary())
            .whitespace_nowrap()
            .when(count > 1, |bar| {
                bar.child(step(
                    "diff-step-previous",
                    Lucide::ChevronUp,
                    "Previous change",
                    (current + count - 1) % count,
                ))
                .child(step(
                    "diff-step-next",
                    Lucide::ChevronDown,
                    "Next change",
                    (current + 1) % count,
                ))
            })
            .child(place)
            .when(self.map && count > 1, |bar| {
                bar.child(div().pl(space::s2()).child(change_map(
                    &self.changes,
                    current,
                    count > 1,
                )))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .px(space::s2())
                    .text_right()
                    .children(tail),
            )
            .children(self.actions.map(|actions| {
                h_flex()
                    .flex_shrink_0()
                    .gap(space::s1())
                    .children(actions(current))
            }))
    }
}

/// Where the changes are along the file, with a dot that slides under the
/// one on show when `marked`.
pub fn change_map(changes: &Rc<[DiffChange]>, current: usize, marked: bool) -> AnyElement {
    /// A drawing's unit, and the middle of the strip's 16 pixels in it.
    const UNIT: f32 = MAP / 16.;
    const MIDDLE: f32 = 8. / UNIT;
    let dot = changes
        .get(current)
        .map_or(0., |change| (change.at + change.length / 2.) * 16.);
    let changes = changes.clone();
    div()
        .flex_shrink_0()
        .w(px(MAP))
        .h(px(16.))
        .with_spring("diff-change-map", snap(dot), move |slot, dot| {
            slot.child(drawing(color::text(), move |pen| {
                pen.line((0.1, MIDDLE), (15.9, MIDDLE), 1. / UNIT, 0.25);
                let bar = 5. / UNIT;
                // No tick is too thin to see.
                let tick = 5. / UNIT;
                for change in changes.iter() {
                    let from = (change.at * 16.).min(16. - tick);
                    let long = (change.length * 16.).max(tick).min(16. - from);
                    let lines = (change.added + change.removed).max(1) as f32;
                    let red = long * change.removed as f32 / lines;
                    for (start, span, tint) in [
                        (from, red, color::git_deleted()),
                        (from + red, long - red, color::git_added()),
                    ] {
                        if span > 0.01 {
                            pen.tint = tint;
                            pen.bar(start, MIDDLE - bar, span, bar * 2., 0.95);
                        }
                    }
                }
                if marked {
                    pen.tint = color::text();
                    pen.dot(dot, 14.5 / UNIT, 1.5 / UNIT, 1.);
                }
            }))
        })
        .into_any_element()
}
