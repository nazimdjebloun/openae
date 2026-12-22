//! Shared input controls: segmented switchers, switches, steppers and color
//! swatches, all moving on interruptible springs. They take plain callbacks rather than a settings store, so every
//! view uses the same look and accessibility instead of rebuilding them.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Div, ElementId, FontWeight, IntoElement, Rgba, Role,
    SharedString, Stateful, StyleRefinement, Toggled, Window, canvas, div, px,
};

use crate::ui::InteractionExt as _;
use crate::ui::glyph::{self, drawing, snap};
use crate::ui::runtime::mix;
use crate::ui::tokens::{color, radius, size, space, text};

use super::counts::rolling;

/// Runs with the value the user picked.
type OnPick<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// One choice in a [`segmented_control`].
pub struct SegmentItem {
    id: ElementId,
    label: SharedString,
    trailing: Option<AnyElement>,
    compact: bool,
    tint: Option<Rgba>,
}

impl SegmentItem {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            trailing: None,
            compact: false,
            tint: None,
        }
    }

    /// The color of what it stands for, on its label once picked.
    pub fn tint(mut self, tint: Rgba) -> Self {
        self.tint = Some(tint);
        self
    }

    /// A small value after the label, such as a count.
    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    /// Slightly smaller text and tighter padding, for narrow filter rows.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

/// A row of mutually exclusive segments on one sunken track, over a pill
/// that slides to the one picked. `full_width` lets each segment take the
/// width its label needs first, then shares what is left; `on_select` gets
/// the picked index.
pub fn segmented_control(
    items: impl IntoIterator<Item = SegmentItem>,
    selected: usize,
    full_width: bool,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> SegmentedControl {
    SegmentedControl {
        items: items.into_iter().collect(),
        selected,
        full_width,
        on_select: Rc::new(on_select),
        style: StyleRefinement::default(),
    }
}

/// See [`segmented_control`].
#[derive(IntoElement)]
pub struct SegmentedControl {
    items: Vec<SegmentItem>,
    selected: usize,
    full_width: bool,
    on_select: OnPick<usize>,
    style: StyleRefinement,
}

impl Styled for SegmentedControl {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// Where each segment was laid out, from the track's left edge. The pill
/// needs it to travel between segments of different widths.
type Spots = Rc<RefCell<Vec<(f32, f32)>>>;

impl RenderOnce for SegmentedControl {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            items,
            selected,
            full_width,
            on_select,
            style,
        } = self;
        let key = items.first().map(|item| format!("{:?}", item.id));
        let key = format!("segments:{}", key.unwrap_or_default());
        let spots: Spots = window
            .use_keyed_state(SharedString::from(key.clone()), cx, |_, _| Spots::default())
            .read(cx)
            .clone();
        let count = items.len();
        let known = spots.borrow().clone();
        // One more than the segments: the last holds the track's edge.
        let placed = known.len() == count + 1 && selected < count;
        let mut track = h_flex()
            .relative()
            .p(size::segment_inset())
            .rounded(radius::MENU)
            .bg(color::sunken())
            .border_1()
            .border_color(color::border_subtle())
            .children(placed.then(|| {
                div()
                    .absolute()
                    .top(size::segment_inset())
                    .bottom(size::segment_inset())
                    .rounded(radius::MD)
                    .bg(color::selected())
                    .with_spring(
                        SharedString::from(format!("{key}-pill")),
                        snap(selected as f32).with_epsilon(0.002),
                        move |pill, at| {
                            // Between two segments the pill takes on part of
                            // each one's place and width.
                            let at = at.clamp(0., (count - 1) as f32);
                            let (near, far) = (at.floor() as usize, at.ceil() as usize);
                            let part = at.fract();
                            let blend = |a: f32, b: f32| a + (b - a) * part;
                            pill.left(px(blend(known[near].0, known[far].0)))
                                .w(px(blend(known[near].1, known[far].1)))
                        },
                    )
            }))
            .children(items.into_iter().enumerate().map(|(ix, item)| {
                let SegmentItem {
                    id,
                    label,
                    trailing,
                    compact,
                    tint,
                } = item;
                let on = ix == selected;
                let select = on_select.clone();
                h_flex()
                    .id(id)
                    .relative()
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(on)
                    .tab_index(if on { 0 } else { -1 })
                    .focus_visible(|segment| segment.border_1().border_color(color::accent()))
                    .when(full_width, |segment| segment.flex_auto().min_w_0())
                    .h(size::segment())
                    .px(if compact { space::s2() } else { space::s3() })
                    .gap(px(5.))
                    .items_center()
                    .justify_center()
                    .rounded(radius::MD)
                    .text_size(if compact { text::xs() } else { text::sm() })
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .text_color(if on {
                        tint.unwrap_or_else(color::text)
                    } else {
                        color::text_tertiary()
                    })
                    .when(!on, |segment| {
                        segment.hover(|segment| segment.text_color(color::text()))
                    })
                    // The pill has nowhere to be until the first layout.
                    .when(on && !placed, |segment| segment.bg(color::selected()))
                    .child(div().min_w_0().truncate().child(label))
                    .when_some(trailing, |segment, trailing| segment.child(trailing))
                    .on_click(move |_, window, cx| select(ix, window, cx))
                    .child(
                        canvas(
                            {
                                let spots = spots.clone();
                                move |bounds, window, _| {
                                    let mut spots = spots.borrow_mut();
                                    // Only the distances between segments
                                    // matter, so the first stands for the
                                    // track's edge.
                                    let left = f32::from(bounds.origin.x);
                                    let start = if ix == 0 { left } else { spots[count].0 };
                                    if ix == 0 {
                                        spots.resize(count + 1, (0., 0.));
                                        spots[count].0 = left;
                                    }
                                    let inset = f32::from(size::segment_inset());
                                    let spot = (left - start + inset, f32::from(bounds.size.width));
                                    if spots[ix] != spot {
                                        spots[ix] = spot;
                                        window.request_animation_frame();
                                    }
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
            }));
        track.style().refine(&style);
        track
    }
}

/// An on/off switch bound to `on`, whose knob stretches as it crosses; the
/// caller adds the click handler.
pub fn switch(id: impl Into<ElementId>, on: bool, label: impl Into<SharedString>) -> Stateful<Div> {
    let label: SharedString = label.into();
    let (track, accent) = (color::pressed(), color::accent());
    let (rest, over) = (color::text_secondary(), color::switch_knob_on());
    div()
        .id(id)
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .tab_index(0)
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(color::transparent())
        .focus_visible(|track| track.border_color(color::accent()))
        .cursor_pointer()
        .child(
            div()
                .w(size::switch_width())
                .h(size::switch_height())
                .with_spring("switch-knob", snap(glyph::on(on)), move |slot, v| {
                    slot.child(drawing(track, move |pen| {
                        // Two pixels to a unit: the track is 16 by 9.
                        let v = v.clamp(0., 1.);
                        pen.tint = mix(track, accent, v);
                        pen.line((4.5, 4.5), (11.5, 4.5), 9., 1.);
                        pen.tint = mix(rest, over, v);
                        // Never quite a point: a line without length draws
                        // nothing.
                        let reach = (3.2 * v * (1. - v)).max(0.05);
                        let at = 4.5 + 7. * v;
                        pen.line(
                            ((at - reach).max(4.45), 4.5),
                            ((at + reach).min(11.55), 4.5),
                            6.6,
                            1.,
                        );
                    }))
                }),
        )
}

/// A number between minus and plus buttons, stepping through `range`. It
/// rolls when it changes.
pub fn stepper(
    id: &'static str,
    value: u8,
    range: std::ops::RangeInclusive<u8>,
    suffix: &'static str,
    on_change: impl Fn(u8, &mut Window, &mut App) + 'static,
) -> Div {
    let bounds = (*range.start(), *range.end());
    let on_change: OnPick<u8> = Rc::new(on_change);
    let step = move |ix: usize, icon: Lucide, label: &'static str, delta: i8| {
        let on_change = on_change.clone();
        let next = value.saturating_add_signed(delta);
        let usable = bounds.0 <= next && next <= bounds.1;
        div()
            .id((id, ix))
            .role(Role::Button)
            .aria_label(label)
            .tab_index(if usable { 0 } else { -1 })
            .focus_visible(|button| button.bg(color::selected()))
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius::MD)
            .text_color(if usable {
                color::text_secondary()
            } else {
                color::text_disabled()
            })
            .when(usable, |button| {
                button
                    .cursor_pointer()
                    .hover(|button| button.bg(color::hover()).text_color(color::text()))
                    .active(|button| button.bg(color::pressed()))
                    .on_click(move |_, window, cx| on_change(next, window, cx))
            })
            .child(Icon::new(icon).size(px(12.)))
    };
    h_flex()
        .h(px(28.))
        .px(px(1.))
        .items_center()
        .rounded(radius::MENU)
        .border_1()
        .border_color(color::border())
        .child(step(0, Lucide::Minus, "Less", -1))
        .child(
            div()
                .w(size::stepper_value())
                .flex()
                .justify_center()
                .text_size(text::sm())
                .child(rolling(id, format!("{value}{suffix}"))),
        )
        .child(step(1, Lucide::Plus, "More", 1))
}

/// Round color swatches in one row, ringed around the chosen one.
pub fn swatches(
    colors: &[Rgba],
    selected: Option<usize>,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let on_select: OnPick<usize> = Rc::new(on_select);
    h_flex()
        .gap(space::s1())
        .children(colors.iter().enumerate().map(|(ix, swatch)| {
            let on = selected == Some(ix);
            let select = on_select.clone();
            div()
                .id(("accent", ix))
                .role(Role::Button)
                .aria_label(format!("Accent color {}", ix + 1))
                .aria_selected(on)
                .tab_index(0)
                .focus_visible(|swatch| swatch.border_2().border_color(color::accent()))
                .size(size::swatch_ring())
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(if on { *swatch } else { color::transparent() })
                .clickable_row()
                .on_click(move |_, window, cx| select(ix, window, cx))
                .child(div().size(size::swatch()).rounded_full().bg(*swatch))
        }))
}
