//! The dock's look: each pane gets openAE's tab strip (`ui::tab`, never pill
//! tabs), dividers wear gpui-component's resize handle (themed from the
//! tokens), and a dragged tab shows where it will land with a token-colored
//! highlight. Buttons after the tabs open something new in that pane.
//! `DockArea` owns the layout, the drag geometry and the drops;
//! this only draws.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::ResizeHandleContext;
use gpui_kit::component::dock::{
    BasePanelView, DockAreaRenderer, DragPanel, DropIndicator, PanelId, TabGroupContext,
    TabGroupRenderer,
};
use gpui_kit::component::resizable::resize_handle_appearance;
use gpui_kit::component::{IconName, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Div, DragMoveEvent, ElementId, Entity, EntityId, MouseButton, Pixels,
    Point, ScrollHandle, SharedString, Stateful, StyleRefinement, Window, div, px,
};

use super::icon_button::icon_button;
use super::tabs::{TabEnd, tab, tab_strip};
use crate::ui::tokens::{color, radius, size, space};

/// A tab's label, leading icon and trailing mark, worked out from its
/// panel. The workspace supplies it, since only it knows what the panels are.
pub type TabFace =
    Rc<dyn Fn(&Arc<dyn BasePanelView>, &App) -> (SharedString, AnyElement, Option<AnyElement>)>;

/// What a tab's close button and middle-click ask for. Closing is the
/// workspace's to do: a tab may hold something unsaved.
pub type CloseTab = Rc<dyn Fn(PanelId, &mut Window, &mut App)>;

/// What a right-click on a tab asks for: its menu, at the pointer.
pub type TabMenu = Rc<dyn Fn(PanelId, Point<Pixels>, &mut Window, &mut App)>;

/// The buttons after a strip's tabs, which open something new in the pane
/// showing the given panel.
pub type NewTabButtons = Rc<dyn Fn(Option<PanelId>) -> Vec<AnyElement>>;

/// Renders a `DockArea` and every pane in it.
#[derive(Clone)]
pub struct OpenAeDockSkin {
    face: TabFace,
    close: CloseTab,
    menu: TabMenu,
    new_tab: NewTabButtons,
    /// Bumped as a menu opens, to drop the tooltip of the tab under it.
    menus: Rc<Cell<usize>>,
}

impl OpenAeDockSkin {
    pub fn new(
        face: impl Fn(&Arc<dyn BasePanelView>, &App) -> (SharedString, AnyElement, Option<AnyElement>)
        + 'static,
        close: impl Fn(PanelId, &mut Window, &mut App) + 'static,
        menu: impl Fn(PanelId, Point<Pixels>, &mut Window, &mut App) + 'static,
        new_tab: NewTabButtons,
    ) -> Rc<Self> {
        Rc::new(Self {
            face: Rc::new(face),
            close: Rc::new(close),
            menu: Rc::new(menu),
            new_tab,
            menus: Rc::default(),
        })
    }
}

impl DockAreaRenderer for OpenAeDockSkin {
    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        resize_handle_appearance()(handle, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(self.clone())
    }
}

/// A pane's strip state, kept across frames: where it is scrolled to, the
/// tab it last scrolled into view, and where a dragged tab would land.
struct PaneStrip {
    scroll: ScrollHandle,
    revealed: Option<EntityId>,
    /// The active drag session and the panel index it would insert before.
    drop_at: Option<(u64, usize)>,
}

fn pane_strip(window: &mut Window, node: u64, cx: &mut App) -> Entity<PaneStrip> {
    window.use_keyed_state(("pane-strip", node), cx, |_, _| PaneStrip {
        scroll: ScrollHandle::new(),
        revealed: None,
        drop_at: None,
    })
}

/// Shows the insertion line at `drop_at`, or hides it with `None`, redrawing
/// only when it changed.
fn mark_drop(
    strip: &Entity<PaneStrip>,
    drop_at: Option<(u64, usize)>,
    window: &mut Window,
    cx: &mut App,
) {
    let moved = strip.update(cx, |strip, _| {
        let moved = strip.drop_at != drop_at;
        strip.drop_at = drop_at;
        moved
    });
    if moved {
        window.refresh();
    }
}

/// The index to hand `drop_panel` so the panel lands before `boundary` in the
/// group's panel list, accounting for the dragged panel leaving it.
fn insertion_index(group: &TabGroupContext, drag: &DragPanel, boundary: usize, cx: &App) -> usize {
    let panels = group.panels();
    let boundary = boundary.min(panels.len());
    if drag.source() == group.node()
        && let Some(source) = panels
            .iter()
            .position(|panel| panel.panel_id(cx) == drag.panel())
        && source < boundary
    {
        boundary - 1
    } else {
        boundary
    }
}

/// The vertical separator in the accent color, standing in the gap where the
/// dragged tab will land.
fn drop_line(first: bool) -> impl IntoElement {
    div()
        .absolute()
        .top(space::s1())
        .bottom(space::s1())
        .w(size::drop_edge())
        .rounded(radius::XS)
        .bg(color::accent())
        .map(|line| {
            if first {
                line.left(px(0.))
            } else {
                line.left(-size::drop_edge())
            }
        })
}

/// The slot to scroll to so the tab at `slot` lands clear of the strip's end
/// fades: its neighbour on the side it is cut off, when both fit. Nothing
/// fades past the first and last tabs.
fn clear_of_fades(scroll: &ScrollHandle, slot: usize, tabs: usize) -> usize {
    let view = scroll.bounds();
    let fits = |a: usize, b: usize| {
        let width = |ix| {
            scroll
                .bounds_for_item(ix)
                .map_or(size::tab_label_width(), |tab| tab.size.width)
        };
        width(a) + width(b) <= view.size.width
    };
    let offset = scroll.offset().x;
    let (cut_before, cut_after) = scroll.bounds_for_item(slot).map_or((false, false), |tab| {
        (
            tab.left() + offset < view.left(),
            tab.right() + offset > view.right(),
        )
    });
    if cut_after && slot + 1 < tabs && fits(slot, slot + 1) {
        slot + 1
    } else if cut_before && slot > 0 && fits(slot - 1, slot) {
        slot - 1
    } else {
        slot
    }
}

impl TabGroupRenderer for OpenAeDockSkin {
    fn frame(&self, group: &TabGroupContext, _: &mut Window, _: &mut App) -> Stateful<Div> {
        div().id(("pane", group.node().as_u64()))
    }

    fn content_frame(&self, group: &TabGroupContext, _: &mut Window, _: &mut App) -> Stateful<Div> {
        let node = group.node().as_u64();
        // Moving off the strip into the content leaves no tab insertion line.
        div()
            .id("pane-content")
            .relative()
            .on_drag_move::<DragPanel>(move |event, window, cx| {
                if event.bounds.contains(&event.event.position) {
                    let strip = pane_strip(window, node, cx);
                    mark_drop(&strip, None, window, cx);
                }
            })
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let node = group.node().as_u64();
        let strip = pane_strip(window, node, cx);

        // Bring the displayed tab into view when it changes.
        let displayed = group.active_panel().map(|panel| panel.view().entity_id());
        let visible: Vec<usize> = group
            .panels()
            .iter()
            .enumerate()
            .filter(|(_, panel)| panel.visible(cx))
            .map(|(ix, _)| ix)
            .collect();
        let has_drag = cx.has_active_drag();
        let (scroll, drop_at) = strip.update(cx, |strip, _| {
            if strip.revealed != displayed {
                strip.revealed = displayed;
                if let Some(slot) = visible.iter().position(|ix| *ix == group.active_ix()) {
                    strip
                        .scroll
                        .scroll_to_item(clear_of_fades(&strip.scroll, slot, visible.len()));
                }
            }
            (
                strip.scroll.clone(),
                has_drag.then_some(strip.drop_at).flatten(),
            )
        });
        let line_at =
            drop_at.and_then(|(_, boundary)| visible.iter().copied().find(|ix| *ix >= boundary));

        let group = Rc::new(group.clone());
        let tabs: Vec<AnyElement> = visible
            .iter()
            .enumerate()
            .map(|(slot, ix)| {
                self.render_tab(
                    &group,
                    *ix,
                    displayed,
                    line_at == Some(*ix),
                    slot == 0,
                    &strip,
                    cx,
                )
            })
            .collect();
        let shown = group.active_panel().map(|panel| panel.panel_id(cx));
        let new = (self.new_tab)(shown);
        let line_at_end = drop_at.is_some() && line_at.is_none();
        let after = vec![
            drop_space(&group, line_at_end, &strip)
                .children(new)
                .into_any_element(),
        ];
        tab_strip(("pane-tabs", node), &scroll, tabs, after, window, cx).into_any_element()
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        _: &TabGroupContext,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        div()
            .flex_1()
            .child(panel.cached(StyleRefinement::default().absolute().size_full()))
            .into_any_element()
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        _: &mut Window,
        _: &mut App,
    ) -> Option<AnyElement> {
        let to = indicator.to();
        Some(
            div()
                .absolute()
                .left(to.origin().x)
                .top(to.origin().y)
                .w(px(2.))
                .h(to.size().height)
                .bg(color::drop())
                .into_any_element(),
        )
    }
}

impl OpenAeDockSkin {
    /// The tab for the panel at `ix`: click to show it, middle-click or its
    /// close button to close it, right-click for its menu, drag it to move it, or drop another tab on
    /// it to put that one in front.
    #[allow(clippy::too_many_arguments)]
    fn render_tab(
        &self,
        group: &Rc<TabGroupContext>,
        ix: usize,
        displayed: Option<EntityId>,
        line: bool,
        first: bool,
        strip: &Entity<PaneStrip>,
        cx: &App,
    ) -> AnyElement {
        let panel = group.panels()[ix].clone();
        let panel_id = panel.panel_id(cx);
        let (label, icon, trailing) = (self.face)(&panel, cx);
        let selected = displayed == Some(panel.view().entity_id());
        let close_always =
            crate::ui::runtime::with(|runtime| runtime.tab_close == settings::TabClose::Always);
        let close = group.is_panel_closable(panel_id, cx).then(|| {
            // A plain close button: no danger tint on hover.
            icon_button(("tab-close", ix), IconName::Close, "Close")
                .compact()
                .no_occlude()
                .on_click({
                    let close = self.close.clone();
                    move |_, window, cx| {
                        cx.stop_propagation();
                        close(panel_id, window, cx);
                    }
                })
                .into_any_element()
        });
        let drag = group
            .is_draggable()
            .then(|| group.drag_panel(ix, cx))
            .flatten();
        // The trailing mark (e.g. a chat's status) sits at the end of the
        // tab; the close button takes its place under the pointer.
        let end = TabEnd {
            mark: trailing,
            close,
            always: close_always,
        };

        let id = (ElementId::from(("tab", ix)), self.menus.get().to_string());
        tab(id, label, selected, icon, end)
            .on_click({
                let group = group.clone();
                move |_, window, cx| group.select_tab(ix, window, cx)
            })
            .on_mouse_down(MouseButton::Middle, {
                let close = self.close.clone();
                move |_, window, cx| {
                    cx.stop_propagation();
                    close(panel_id, window, cx);
                }
            })
            .on_mouse_down(MouseButton::Right, {
                let (menu, menus) = (self.menu.clone(), self.menus.clone());
                move |event, window, cx| {
                    cx.stop_propagation();
                    menus.set(menus.get() + 1);
                    menu(panel_id, event.position, window, cx);
                }
            })
            .when_some(drag, |tab, drag| {
                let face = self.face.clone();
                tab.on_drag(drag, move |drag, offset, _, cx| {
                    cx.stop_propagation();
                    drag.set_drag_offset(offset);
                    drag.set_preview_size(gpui_kit::size(size::drag_preview(), size::tab()));
                    let (panel, face) = (panel.clone(), face.clone());
                    cx.new(|_| DragPreview { panel, face })
                })
            })
            .when(group.is_droppable(), |tab| {
                let group = group.clone();
                let drag_strip = strip.clone();
                let strip = strip.clone();
                tab.on_drag_move::<DragPanel>(
                    move |event: &DragMoveEvent<DragPanel>, window, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        // Dropping on the left half puts the tab before this
                        // one; the right half goes after it.
                        let boundary = if event.event.position.x < event.bounds.center().x {
                            ix
                        } else {
                            ix + 1
                        };
                        let session = event.drag(cx).drag_session_id();
                        mark_drop(&drag_strip, Some((session, boundary)), window, cx);
                    },
                )
                .on_drop(move |drag: &DragPanel, window, cx| {
                    let boundary = strip.update(cx, |strip, _| {
                        strip
                            .drop_at
                            .and_then(|(session, boundary)| {
                                (session == drag.drag_session_id()).then_some(boundary)
                            })
                            .unwrap_or(ix)
                    });
                    mark_drop(&strip, None, window, cx);
                    let target = insertion_index(&group, drag, boundary, cx);
                    group.drop_panel(drag.clone(), Some(target), true, window, cx);
                })
            })
            .when(line, |tab| tab.child(drop_line(first)))
            .into_any_element()
    }
}

/// Room after the last tab, so a tab can be dropped at the end of the strip.
/// The buttons for new tabs are at its far end, and as good a place to drop
/// one. It never gets narrower than they are: the tabs scroll instead.
fn drop_space(group: &Rc<TabGroupContext>, line: bool, strip: &Entity<PaneStrip>) -> Stateful<Div> {
    let node = group.node();
    let last = group.panels().len().saturating_sub(1);
    let boundary = group.panels().len();
    h_flex()
        .id("tab-drop-space")
        .relative()
        .gap(px(2.))
        .items_center()
        .justify_end()
        .pl(space::s2())
        .flex_grow(1.)
        .flex_shrink_0()
        .min_w(size::tab_drop_space())
        .h(size::tab())
        .rounded(radius::MENU)
        .when(group.is_droppable(), |space| {
            let group = group.clone();
            let drag_strip = strip.clone();
            let strip = strip.clone();
            space
                .on_drag_move::<DragPanel>(move |event: &DragMoveEvent<DragPanel>, window, cx| {
                    if event.bounds.contains(&event.event.position) {
                        let session = event.drag(cx).drag_session_id();
                        mark_drop(&drag_strip, Some((session, boundary)), window, cx);
                    }
                })
                .on_drop(move |drag: &DragPanel, window, cx| {
                    mark_drop(&strip, None, window, cx);
                    // A tab from this pane goes last; one from elsewhere is
                    // appended.
                    let ix = (drag.source() == node).then_some(last);
                    group.drop_panel(drag.clone(), ix, true, window, cx);
                })
        })
        .when(line, |space| space.child(drop_line(false)))
}

/// What follows the pointer while a tab is dragged: a copy of the tab.
struct DragPreview {
    panel: Arc<dyn BasePanelView>,
    face: TabFace,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (label, icon, trailing) = (self.face)(&self.panel, cx);
        h_flex()
            .max_w(size::drag_preview())
            .overflow_hidden()
            .rounded(radius::MENU)
            .border_1()
            .border_color(color::border())
            .bg(color::overlay())
            .shadow_md()
            .opacity(0.9)
            .child(tab(
                "drag-preview",
                label,
                true,
                icon,
                TabEnd {
                    mark: trailing,
                    ..Default::default()
                },
            ))
    }
}
