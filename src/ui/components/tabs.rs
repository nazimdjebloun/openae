//! Editor tabs and the strip that holds them, built from plain elements:
//! gpui-component's `TabBar` draws pill tabs fully round and fills the
//! selected one with the accent, and openAE wants small corners and a neutral
//! surface. The strip scrolls sideways with the wheel or a slim scrollbar
//! that shows while the pointer is over the strip; tabs that run past an end
//! fade out there.

use gpui_kit::component::scroll::{ScrollableMask, Scrollbar, ScrollbarMode};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Div, ElementId, FontWeight, Rgba, ScrollHandle,
    SharedString, Stateful, Window, canvas, div, linear_color_stop, linear_gradient, px,
};

use crate::ui::glyph::{on, snap};
use crate::ui::runtime::mix;
use crate::ui::tokens::{color, radius, size, space, text};

/// The one slot at a tab's end: a mark such as unsaved edits or a chat's
/// state, and the close button that takes its place under the pointer.
#[derive(Default)]
pub struct TabEnd {
    pub mark: Option<AnyElement>,
    pub close: Option<AnyElement>,
    /// Shows the close button without pointing at the tab, beside the mark.
    pub always: bool,
}

impl TabEnd {
    /// Both in one place, so reaching for the button never moves the label.
    /// `group` is the tab's hover group.
    fn slot(self, selected: bool, group: SharedString) -> Option<AnyElement> {
        let slot = || {
            div()
                .relative()
                .flex_shrink_0()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
        };
        match self {
            Self {
                mark: Some(mark),
                close: Some(close),
                always: true,
            } => Some(
                h_flex()
                    .flex_shrink_0()
                    .child(slot().child(mark))
                    .child(slot().child(close))
                    .into_any_element(),
            ),
            Self {
                mark: Some(mark),
                close: Some(close),
                ..
            } => Some(
                slot()
                    .child(
                        div()
                            .group_hover(group.clone(), |mark| mark.opacity(0.))
                            .child(mark),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(0.)
                            .group_hover(group, |close| close.opacity(1.))
                            .child(close),
                    )
                    .into_any_element(),
            ),
            Self {
                close: Some(close),
                always,
                ..
            } => Some(
                slot()
                    .when(!(always || selected), |slot| {
                        slot.opacity(0.)
                            .group_hover(group, |close| close.opacity(1.))
                    })
                    .child(close)
                    .into_any_element(),
            ),
            Self {
                mark: Some(mark), ..
            } => Some(slot().child(mark).into_any_element()),
            Self { .. } => None,
        }
    }
}

/// One tab: `prefix` (an icon), the label, then what sits at its `end`. Add
/// the click handler to the result.
pub fn tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    prefix: impl IntoElement,
    end: TabEnd,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let label: SharedString = label.into();
    let group: SharedString = format!("tab-group-{id:?}").into();
    let end = end.slot(selected, group.clone());
    // The slot at the end brings its own room, so the padding shrinks.
    let end_padding = if end.is_some() { px(5.) } else { px(10.) };
    h_flex()
        .id(id)
        .group(group)
        .relative()
        .role(gpui_kit::Role::Tab)
        .aria_label(label.clone())
        .aria_selected(selected)
        .tab_index(if selected { 0 } else { -1 })
        .flex_shrink_0()
        .min_w_0()
        .max_w(size::tab_label_width())
        .h(size::tab())
        .pl(px(10.))
        .pr(end_padding)
        .gap(px(6.))
        .items_center()
        .rounded(radius::MENU)
        .text_size(text::sm())
        .truncate()
        .cursor_pointer()
        .focus_visible(|tab| tab.border_1().border_color(color::accent()))
        .tooltip({
            let label = label.clone();
            move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
            }
        })
        .active(|tab| tab.bg(color::pressed()))
        .text_color(if selected {
            color::text()
        } else {
            color::text_secondary()
        })
        .when(selected, |tab| tab.font_weight(FontWeight::MEDIUM))
        .when(!selected, |tab| {
            tab.hover(|tab| tab.bg(color::hover()).text_color(color::text()))
        })
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(radius::MENU)
                .with_spring("tab-fill", snap(on(selected)), |fill, v| {
                    fill.bg(color::selected().opacity(v.clamp(0., 1.)))
                }),
        )
        .child(div().relative().flex_shrink_0().child(prefix))
        .child(div().relative().min_w_0().truncate().child(label))
        .children(end)
}

/// Whether there are tabs hidden before and after the visible part.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Overflow {
    before: bool,
    after: bool,
}

impl Overflow {
    fn of(scroll: &ScrollHandle) -> Self {
        // `offset.x` runs from 0 (start) down to `-max` (end). Allow half a
        // pixel of rounding at either end.
        let max = scroll.max_offset().x;
        let offset = scroll.offset().x;
        Self {
            before: offset < px(-0.5),
            after: offset > -max + px(0.5),
        }
    }
}

/// The strip of open tabs. `id` tells strips apart. `scroll` keeps its
/// position across renders; call `scroll_to_item` on it to reveal a tab.
/// `after` follows the last tab, and stays in view when the tabs scroll.
pub fn tab_strip(
    id: impl Into<ElementId>,
    scroll: &ScrollHandle,
    tabs: impl IntoIterator<Item = impl IntoElement>,
    after: Vec<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = id.into();
    let pointed = window.with_id(id.clone(), |window| {
        window.use_keyed_state("tab-strip-pointed", cx, |_, _| false)
    });
    let shown_bar = *pointed.read(cx);
    // Sizes come from the last layout, so they lag a frame behind a tab being
    // opened or closed. The canvas below checks them again after layout and
    // asks for another frame if an end should start or stop fading.
    let shown = Overflow::of(scroll);
    let watched = scroll.clone();

    // The tabs' row, inset evenly from the card's top and sides so the first
    // tab's corner follows the card's, then a band of its own for the
    // scrollbar, so the scrollbar never overlaps a tab.
    v_flex()
        .id(id)
        .h(size::tab_strip())
        .flex_shrink_0()
        .pt(size::tab_inset())
        .px(size::tab_inset())
        .on_hover(move |over: &bool, _, cx| {
            pointed.update(cx, |pointed, cx| {
                *pointed = *over;
                cx.notify();
            });
        })
        .child(
            h_flex()
                .w_full()
                .h(size::tab())
                .gap(px(2.))
                .child(
                    // As wide as its tabs, until they no longer fit.
                    h_flex()
                        .relative()
                        .min_w_0()
                        .h(size::tab())
                        .child(
                            h_flex()
                                .id("tab-scroll")
                                .min_w_0()
                                .h_full()
                                .items_center()
                                .gap(px(2.))
                                .overflow_x_scroll()
                                .track_scroll(scroll)
                                .children(tabs),
                        )
                        // A mouse wheel scrolls the strip sideways.
                        .child(ScrollableMask::vertical_wheel(scroll))
                        .child(end_fade("tabs-fade-before", shown.before, false))
                        .child(end_fade("tabs-fade-after", shown.after, true))
                        .child(
                            canvas(
                                move |_, window, _| {
                                    if Overflow::of(&watched) != shown {
                                        window.request_animation_frame();
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_0(),
                        ),
                )
                .children(after),
        )
        .child(
            div()
                .relative()
                .w_full()
                .flex_1()
                .child(slim_scrollbar(scroll))
                .with_spring("tab-scrollbar", snap(on(shown_bar)), |band, v| {
                    band.opacity(v.clamp(0., 1.))
                }),
        )
}

/// A thin horizontal scrollbar in the band below the tabs. The band is its
/// own, so it only has to come and go with the pointer.
fn slim_scrollbar(scroll: &ScrollHandle) -> Scrollbar {
    Scrollbar::horizontal(scroll)
        .viewport_from_layout()
        .mode(ScrollbarMode::Always)
        .styles(|styles| {
            styles
                .track(|track| track.width(size::scrollbar_slim_lane()))
                .thumb(|thumb| {
                    thumb
                        .width(size::scrollbar_slim())
                        .inset(size::scrollbar_slim_inset())
                })
                .thumb_hover(|thumb| {
                    thumb
                        .width(size::scrollbar_slim_hover())
                        .inset(size::scrollbar_slim_inset())
                })
        })
}

/// The surface behind the strip fading in over the tabs cut off at one end.
fn end_fade(id: &'static str, shown: bool, after: bool) -> impl IntoElement {
    // The strip sits on the card's glass; this is that glass over the
    // window's own tint, solid.
    let glass = color::sunken();
    let behind: Rgba = Rgba {
        a: 1.,
        ..mix(color::window_opaque(), Rgba { a: 1., ..glass }, glass.a)
    };
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(space::s8())
        .map(|fade| if after { fade.right_0() } else { fade.left_0() })
        .with_spring(id, snap(on(shown)), move |fade, v| {
            let edge = behind.opacity(0.92 * v.clamp(0., 1.));
            fade.bg(linear_gradient(
                if after { 90. } else { 270. },
                linear_color_stop(behind.opacity(0.), 0.),
                linear_color_stop(edge, 1.),
            ))
        })
}
