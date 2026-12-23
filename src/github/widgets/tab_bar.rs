//! Tabs inside a panel: words over a line that slides to the one picked.
//! For moving between views of one thing; a filter is a segmented control.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, FontWeight, IntoElement, Rgba, Role, SharedString,
    TestSupportExt as _, Window, canvas, div, px,
};

use crate::ui::glyph::snap;
use crate::ui::runtime::{self, mix};
use crate::ui::tokens;
use crate::ui::{color, radius, size, space, text, tight};

/// How large a tab's icon is.
pub(crate) const ICON: f32 = 13.;

/// One tab of a [`tab_bar`].
pub(crate) struct TabItem {
    id: &'static str,
    label: &'static str,
    leading: AnyElement,
    tint: Rgba,
    trailing: Option<AnyElement>,
}

impl TabItem {
    /// A tab wearing its own color: on its icon always, on its label and the
    /// line under it once picked.
    pub(crate) fn new(id: &'static str, label: &'static str, icon: Lucide, tint: Rgba) -> Self {
        Self {
            id,
            label,
            leading: Icon::new(icon)
                .size(px(ICON))
                .flex_shrink_0()
                .text_color(tint)
                .into_any_element(),
            tint,
            trailing: None,
        }
    }

    /// A mark in the icon's place, for a tab that says how things stand.
    pub(crate) fn mark(mut self, mark: AnyElement) -> Self {
        self.leading = mark;
        self
    }

    /// A count or a mark after the label.
    pub(crate) fn trailing(mut self, trailing: Option<AnyElement>) -> Self {
        self.trailing = trailing;
        self
    }
}

type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// See the module's docs.
#[derive(IntoElement)]
pub(crate) struct TabBar {
    items: Vec<TabItem>,
    selected: usize,
    /// The tabs share the whole width.
    fill: bool,
    /// Under this width, only the picked tab keeps its label.
    compact_below: Option<f32>,
    on_pick: OnPick,
}

impl TabBar {
    /// Where the bar is narrower than `width` at 100 % text size, the tabs
    /// not picked show their icon and count alone, named in a tooltip.
    pub(crate) fn compact_below(mut self, width: f32) -> Self {
        self.compact_below = Some(width);
        self
    }
}

pub(crate) fn tab_bar(
    items: Vec<TabItem>,
    selected: usize,
    fill: bool,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> TabBar {
    TabBar {
        items,
        selected,
        fill,
        compact_below: None,
        on_pick: Rc::new(on_pick),
    }
}

/// Where each label was laid out, from the bar's left edge, and that edge.
#[derive(Default)]
struct Spots {
    edge: f32,
    width: f32,
    labels: Vec<(f32, f32)>,
}

impl RenderOnce for TabBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            items,
            selected,
            fill,
            compact_below,
            on_pick,
        } = self;
        let key = items.first().map_or("tabs", |item| item.id);
        let spots: Rc<RefCell<Spots>> = window
            .use_keyed_state(SharedString::from(format!("tabs:{key}")), cx, |_, _| {
                Rc::<RefCell<Spots>>::default()
            })
            .read(cx)
            .clone();
        // Tabs that share a sidebar's width have none to spare.
        let inset = if fill { space::s1() } else { space::s2() };
        let count = items.len();
        let known = spots.borrow().labels.clone();
        let placed = known.len() == count && selected < count && known[selected].1 > 0.;
        // Last frame's width: a change asks for another frame below.
        let compact = compact_below.is_some_and(|below| {
            let width = spots.borrow().width;
            width > 0. && width < below * runtime::with(|r| r.ui_scale)
        });
        let edge = {
            let spots = spots.clone();
            canvas(
                move |bounds, window, _| {
                    let mut spots = spots.borrow_mut();
                    spots.edge = f32::from(bounds.origin.x);
                    spots.labels.resize(count, (0., 0.));
                    let width = f32::from(bounds.size.width);
                    if spots.width != width {
                        spots.width = width;
                        window.request_animation_frame();
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0()
        };
        let tints: Vec<Rgba> = items.iter().map(|item| item.tint).collect();
        let tabs = items.into_iter().enumerate().map(|(ix, item)| {
            let on = ix == selected;
            let pick = on_pick.clone();
            let spots = spots.clone();
            let measure = canvas(
                move |bounds, window, _| {
                    let mut spots = spots.borrow_mut();
                    let spot = (
                        f32::from(bounds.origin.x) - spots.edge,
                        f32::from(bounds.size.width),
                    );
                    if spots.labels[ix] != spot {
                        spots.labels[ix] = spot;
                        window.request_animation_frame();
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0();
            h_flex()
                .id(item.id)
                .role(Role::Tab)
                .aria_label(item.label)
                .aria_selected(on)
                .test_support()
                .h_full()
                .min_w_0()
                .when(fill, |tab| tab.flex_auto())
                .justify_center()
                .items_center()
                .cursor_pointer()
                .text_size(if fill { text::xs() } else { text::sm() })
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on {
                    item.tint
                } else {
                    color::text_secondary()
                })
                .when(!on, |tab| tab.hover(|tab| tab.text_color(color::text())))
                .on_click(move |_, window, cx| pick(ix, window, cx))
                .when(compact && !on, |tab| {
                    tab.tooltip(move |window, cx| Tooltip::new(item.label).build(window, cx))
                })
                .child(
                    h_flex()
                        .relative()
                        .h(size::control_sm())
                        .min_w_0()
                        .px(inset)
                        .gap(tight::MD)
                        .items_center()
                        .rounded(radius::MD)
                        .whitespace_nowrap()
                        .child(item.leading)
                        .when(on || !compact, |label| {
                            label.child(div().min_w_0().truncate().child(item.label))
                        })
                        .children(item.trailing)
                        .child(measure),
                )
        });
        let row = h_flex()
            .relative()
            .w_full()
            .h(size::toolbar() + tight::SM)
            .px(space::s2())
            // Measured before the labels, which count from it.
            .child(edge)
            .children(tabs)
            .children(placed.then(|| {
                div()
                    .absolute()
                    .bottom(-size::hairline())
                    .h(tokens::github::TAB_MARK)
                    .rounded_full()
                    .with_spring(
                        SharedString::from(format!("{key}-line")),
                        snap(selected as f32).with_epsilon(0.002),
                        move |line, at| {
                            // Between two tabs the line takes on part of
                            // each one's place and width.
                            let at = at.clamp(0., (count - 1) as f32);
                            let (near, far) = (at.floor() as usize, at.ceil() as usize);
                            let part = at.fract();
                            let blend = |a: f32, b: f32| a + (b - a) * part;
                            let inset = f32::from(inset);
                            let left = blend(known[near].0, known[far].0) + inset;
                            let width = blend(known[near].1, known[far].1) - 2. * inset;
                            line.left(px(left)).w(px(width.max(0.))).bg(mix(
                                tints[near],
                                tints[far],
                                part,
                            ))
                        },
                    )
            }));
        div()
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(color::border_subtle())
            .child(row)
    }
}
