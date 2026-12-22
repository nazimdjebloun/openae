//! A card's action that stays in view: it sits in the card's top corner,
//! follows the top of the view while the card is scrolled past it, and
//! leaves with the card's bottom edge.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Position, Style, Window, fill, point, px, relative,
};

use crate::ui::tokens::{color, radius};

/// The room between the action and the card's edges, and the view's.
const INSET: Pixels = px(8.);

/// See the module's docs.
pub(super) struct Pinned {
    action: AnyElement,
    place: Place,
}

/// Where the element itself is laid out, which decides how it finds its card.
#[derive(Clone, Copy)]
enum Place {
    /// Over the whole card.
    Over,
    /// In the card's top corner, [`INSET`] from its edges. The card is this
    /// tall.
    Corner(Pixels),
    /// Under the card, as wide as it is. The card is this tall.
    Under(Pixels),
}

impl Pinned {
    /// For a child of the card, which has to be `relative`.
    pub(super) fn over_card(action: impl IntoElement) -> Self {
        Self {
            action: action.into_any_element(),
            place: Place::Over,
        }
    }

    /// For a slot in the corner of a card `height` tall, already
    /// [`INSET`] from its edges.
    pub(super) fn in_corner(action: impl IntoElement, height: Pixels) -> Self {
        Self {
            action: action.into_any_element(),
            place: Place::Corner(height),
        }
    }

    /// For the slot under a table `height` tall. A table's header has words
    /// to its very edge, so at rest the action sits astride the table's top
    /// line rather than on them.
    pub(super) fn over_table(action: impl IntoElement, height: Pixels) -> Self {
        Self {
            action: action.into_any_element(),
            place: Place::Under(height),
        }
    }
}

/// How far down the card the action goes, with `hidden` of the card above
/// the view.
fn offset(card: Pixels, action: Pixels, hidden: Pixels) -> Pixels {
    let lowest = (card - action - INSET).max(INSET);
    (hidden + INSET).clamp(INSET, lowest)
}

impl Element for Pinned {
    type RequestLayoutState = ();
    /// Where the action is, and whether it left its corner.
    type PrepaintState = (Bounds<Pixels>, bool);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        match self.place {
            Place::Over => {
                style.position = Position::Absolute;
                style.inset.top = px(0.).into();
                style.inset.left = px(0.).into();
                style.size.width = relative(1.).into();
                style.size.height = relative(1.).into();
            }
            Place::Corner(_) => {}
            Place::Under(_) => style.size.width = relative(1.).into(),
        }
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let size = self
            .action
            .layout_as_root(AvailableSpace::min_size(), window, cx);
        let view = window.content_mask().bounds.top();
        let (top, right, height) = match self.place {
            Place::Over => (bounds.top(), bounds.right() - INSET, bounds.size.height),
            Place::Corner(height) => (bounds.top() - INSET, bounds.right(), height),
            Place::Under(height) => {
                // The renderer leaves a quarter of a rem over the slot.
                let bottom = bounds.top() - window.rem_size() * 0.25;
                (bottom - height, bounds.right() - INSET, height)
            }
        };
        let hidden = view - top;
        let (down, floating) = match self.place {
            Place::Under(_) => {
                let lowest = height - size.height - INSET;
                let pinned = hidden + hidden.clamp(px(0.), INSET);
                ((-size.height / 2.).max(pinned).min(lowest), true)
            }
            _ => {
                let down = offset(height, size.height, hidden);
                (down, down > INSET)
            }
        };
        let origin = point(right - size.width, top + down);
        self.action.prepaint_at(origin, window, cx);
        (Bounds::new(origin, size), floating)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (bounds, floating): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Over what scrolls under it, the action needs a surface of its own.
        let surface = if *floating {
            color::overlay()
        } else {
            color::block_surface()
        };
        window.paint_quad(fill(*bounds, surface).corner_radii(radius::MD));
        self.action.paint(window, cx);
    }
}
