//! openAE's button: the app-wide action button with four depths — Primary
//! (the live accent), Secondary (the raised surface), Ghost (no face until
//! it is pointed at) and Danger. Every color comes from the theme's tokens,
//! so buttons follow light, dark and custom themes. The depth is the
//! button's own: a solid face, a hairline inside stroke, soft dark shadows,
//! a tight inner highlight and a dark-mode rim. Hover and press transitions
//! animate; a disabled button fades and a loading one keeps its width.
//!
//! The builder mirrors the gpui-component button API so views can swap to
//! `ui::Button` without rewriting their call sites. Icon-only and menu-anchor
//! buttons still render through gpui-component underneath, since those are
//! utility controls rather than text buttons.

use std::rc::Rc;

use gpui_kit::base::motion as ui_motion;
use gpui_kit::component::button::{Button as LegacyButton, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Selectable as _, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, BoxShadow, ClickEvent, Context, ElementId, FontWeight, Hsla, IntoElement, KeyDownEvent,
    KeyUpEvent, MouseButton, RenderOnce, Rgba, Role, SharedString, StyleRefinement,
    TestSupportExt as _, Window, div, px,
};

use super::moves::retry_icon;
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::runtime::{self, Appearance, mix};
use crate::ui::tokens::{color, motion, radius, text};

const WHITE: Rgba = Rgba {
    r: 1.,
    g: 1.,
    b: 1.,
    a: 1.,
};
const BLACK: Rgba = Rgba {
    r: 0.,
    g: 0.,
    b: 0.,
    a: 1.,
};
const SHADOW_INK: Rgba = Rgba {
    r: 9. / 255.,
    g: 9. / 255.,
    b: 11. / 255.,
    a: 1.,
};

/// Half a logical pixel: paired with low-alpha strokes, the inside edge reads
/// as a hairline rather than an outline.
const STROKE_WIDTH: f32 = 0.5;
/// Tight and quiet: enough sheen to lift the top edge without eating the face.
const INNER_HIGHLIGHT_OPACITY: f32 = 0.06;
const INNER_HIGHLIGHT_BLUR: f32 = 4.;
/// How much of the drop shadow and rim disappears while the button is held.
const PRESSED_SINK: f32 = 0.6;

/// Which color a [`Button`] wears.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    /// The app's accent color with readable text on top: the primary action.
    Primary,
    /// The raised surface with a hairline: the everyday action.
    Secondary,
    /// No face at rest; one appears, lifted, under the pointer.
    Ghost,
    /// The theme's danger color, for destructive actions.
    Danger,
}

/// The height and spacing of a button.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ButtonSize {
    /// Tiny inline actions.
    ExtraSmall,
    /// Compact panel and form actions.
    Small,
    /// The standard action button.
    #[default]
    Regular,
    /// Dialog footer buttons: the standard height with wider sides.
    Dialog,
}

/// Runs when the button is clicked.
type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Fills the menu a dropdown button opens.
type BuildMenu = Box<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// Which size to ask a legacy utility button for.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum LegacySize {
    XSmall,
    Small,
    #[default]
    Medium,
}

/// A color and state recipe for one button kind.
struct Look {
    rest_fill: Rgba,
    hover_fill: Rgba,
    pressed_fill: Rgba,
    rest_text: Rgba,
    hover_text: Rgba,
    rest_border: Rgba,
    hover_border: Rgba,
    pressed_border: Rgba,
    /// How far the 1px outer edge darkens the fill. Zero leaves no rim.
    rim_darken: f32,
    /// Whether the button carries the white inset highlight.
    inner_highlight: bool,
    /// Scales the two dark drop shadows; 1 is the standard depth.
    shadow_scale: f32,
}

fn look(kind: ButtonKind, light: bool) -> Look {
    let clear = color::transparent();
    // The shadows are painted under the whole face, so a see-through surface
    // is flattened first or it would show them.
    let solid = |fill: Rgba| over(fill, color::overlay());
    match kind {
        ButtonKind::Primary => {
            let ink = color::on_accent();
            Look {
                rest_fill: color::accent(),
                hover_fill: color::accent_hover(),
                pressed_fill: color::accent_pressed(),
                rest_text: ink,
                hover_text: ink,
                rest_border: WHITE.opacity(0.18),
                hover_border: WHITE.opacity(0.22),
                pressed_border: WHITE.opacity(0.16),
                rim_darken: 0.24,
                inner_highlight: true,
                shadow_scale: 1.,
            }
        }
        ButtonKind::Secondary => {
            let face = solid(color::raised());
            Look {
                rest_fill: face,
                hover_fill: solid(color::control_hover()),
                pressed_fill: over(color::pressed(), face),
                rest_text: color::text(),
                hover_text: color::text(),
                // A light face has no rim to end it, so its hairline is a
                // little stronger.
                rest_border: color::text().opacity(if light { 0.16 } else { 0.10 }),
                hover_border: color::text().opacity(if light { 0.22 } else { 0.16 }),
                pressed_border: color::text().opacity(if light { 0.16 } else { 0.08 }),
                rim_darken: 0.3,
                inner_highlight: !light,
                shadow_scale: 1.,
            }
        }
        ButtonKind::Ghost => Look {
            rest_fill: clear,
            hover_fill: solid(color::hover()),
            pressed_fill: solid(color::pressed()),
            rest_text: color::text_secondary(),
            hover_text: color::text(),
            rest_border: clear,
            hover_border: clear,
            pressed_border: clear,
            rim_darken: 0.,
            inner_highlight: false,
            shadow_scale: 0.4,
        },
        ButtonKind::Danger => {
            let danger = color::danger();
            let ink = color::on_fill(danger);
            Look {
                rest_fill: danger,
                hover_fill: mix(danger, WHITE, 0.12),
                pressed_fill: mix(danger, BLACK, 0.18),
                rest_text: ink,
                hover_text: ink,
                rest_border: WHITE.opacity(0.16),
                hover_border: WHITE.opacity(0.20),
                pressed_border: WHITE.opacity(0.14),
                rim_darken: 0.28,
                inner_highlight: true,
                shadow_scale: 1.,
            }
        }
    }
}

/// `top` painted over the solid `base`, as one solid color.
fn over(top: Rgba, base: Rgba) -> Rgba {
    let part = |top_part: f32, base_part: f32| top_part * top.a + base_part * (1. - top.a);
    Rgba {
        r: part(top.r, base.r),
        g: part(top.g, base.g),
        b: part(top.b, base.b),
        a: 1.,
    }
}

/// The reference button's depth recipe: a darker 1px outer edge (when
/// `rim_darken` is non-zero), two soft dark shadows and optionally a tight
/// white inner highlight. `sink` runs from 0 at rest to 1 while held,
/// flattening the rim and drop shadows so a click reads as pressing down.
fn depth_shadows(
    fill: Rgba,
    rim_darken: f32,
    inner_highlight: bool,
    shadow_scale: f32,
    sink: f32,
) -> Vec<BoxShadow> {
    let lift = (1. - PRESSED_SINK * sink).max(0.);
    let mut shadows = Vec::with_capacity(4);
    if rim_darken > 0. {
        let rim = Rgba {
            a: 1.,
            ..mix(fill, BLACK, rim_darken)
        };
        shadows.push(BoxShadow::new(px(0.), px(0.), Hsla::from(rim)).spread_radius(px(1. * lift)));
    }
    shadows.push(
        BoxShadow::new(
            px(0.),
            px(1. * lift),
            Hsla::from(SHADOW_INK).opacity(0.08 * shadow_scale),
        )
        .blur_radius(px(2. * lift)),
    );
    shadows.push(
        BoxShadow::new(
            px(0.),
            px(2. * lift),
            Hsla::from(SHADOW_INK).opacity(0.16 * shadow_scale),
        )
        .blur_radius(px(4. * lift)),
    );
    if inner_highlight {
        shadows.push(
            BoxShadow::new(
                px(0.),
                px(1.),
                Hsla::from(WHITE).opacity(INNER_HIGHLIGHT_OPACITY),
            )
            .blur_radius(px(INNER_HIGHLIGHT_BLUR))
            .inset(),
        );
    }
    shadows
}

/// openAE's shared action button. Start with [`Button::new`], add a label, pick
/// a variant (`primary`, `secondary`, `ghost` or `danger`) and attach an
/// `.on_click(...)` handler. The builder methods mirror the gpui-component
/// button, so swapping imports is enough for most call sites.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: Option<SharedString>,
    icon: Option<Icon>,
    /// Leads with the turning retry arrow instead of an icon.
    retry: bool,
    kind: ButtonKind,
    explicit_kind: bool,
    outline: bool,
    size: ButtonSize,
    legacy_size: LegacySize,
    disabled: bool,
    loading: bool,
    tooltip: Option<SharedString>,
    on_click: Option<OnClick>,
    dropdown_menu: Option<BuildMenu>,
    dropdown_caret: bool,
    selected: Option<bool>,
    style: StyleRefinement,
}

impl Button {
    /// Creates a button. The default variant is [`ButtonKind::Secondary`].
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            label: None,
            icon: None,
            retry: false,
            kind: ButtonKind::Secondary,
            explicit_kind: false,
            outline: false,
            size: ButtonSize::Regular,
            legacy_size: LegacySize::Medium,
            disabled: false,
            loading: false,
            tooltip: None,
            on_click: None,
            dropdown_menu: None,
            dropdown_caret: false,
            selected: None,
            style: StyleRefinement::default(),
        }
    }

    /// Sets the visible label.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Sets the leading icon.
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Leads with the retry arrow, which turns once as the mouse comes over
    /// the button and again with each press. A press alone would rarely be
    /// seen: what it retries usually takes the button away.
    pub fn retry(mut self) -> Self {
        self.retry = true;
        self
    }

    /// Uses the app accent color.
    pub fn primary(mut self) -> Self {
        self.kind = ButtonKind::Primary;
        self.explicit_kind = true;
        self
    }

    /// Uses the raised secondary surface.
    pub fn secondary(mut self) -> Self {
        self.kind = ButtonKind::Secondary;
        self.explicit_kind = true;
        self
    }

    /// Uses the danger color.
    pub fn danger(mut self) -> Self {
        self.kind = ButtonKind::Danger;
        self.explicit_kind = true;
        self
    }

    /// Uses the natural-surface ghost style.
    pub fn ghost(mut self) -> Self {
        self.kind = ButtonKind::Ghost;
        self.explicit_kind = true;
        self
    }

    /// Marks a button as an outline button. In the new style this maps to the
    /// Secondary surface; legacy utility buttons keep their gpui outline.
    pub fn outline(mut self) -> Self {
        self.outline = true;
        if !self.explicit_kind {
            self.kind = ButtonKind::Secondary;
        }
        self
    }

    /// Compact panel-sized button.
    pub fn small(mut self) -> Self {
        self.size = ButtonSize::Small;
        self.legacy_size = LegacySize::Small;
        self
    }

    /// Tiny inline-sized button.
    pub fn xsmall(mut self) -> Self {
        self.size = ButtonSize::ExtraSmall;
        self.legacy_size = LegacySize::XSmall;
        self
    }

    /// Dialog footer footprint: the standard height with wider sides.
    pub fn dialog(mut self) -> Self {
        self.size = ButtonSize::Dialog;
        self
    }

    /// Prevents activation and mutes the button's variant colors.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Shows a spinner and blocks activation. It takes the icon's place, or
    /// the label's when there is no icon, so the button keeps its width.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    /// Shows a tooltip on hover.
    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Runs `handler` when the button is clicked by pointer or keyboard.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Attaches a dropdown menu. Menu-anchor buttons keep using the legacy
    /// gpui button so popup anchoring behaves exactly as before.
    pub fn dropdown_menu(
        mut self,
        menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        self.dropdown_menu = Some(Box::new(menu));
        self
    }

    /// Shows the legacy dropdown caret.
    pub fn dropdown_caret(mut self, dropdown_caret: bool) -> Self {
        self.dropdown_caret = dropdown_caret;
        self
    }

    /// Marks a fallback utility button as selected.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// Utility controls with icon-only content, menus, selection state or a
    /// caller-owned focus handle keep the gpui-component implementation.
    fn uses_legacy(&self) -> bool {
        self.label.is_none()
            || self.dropdown_menu.is_some()
            || self.dropdown_caret
            || self.selected.is_some()
    }

    fn render_legacy(self, _window: &mut Window, _cx: &mut App) -> gpui_kit::AnyElement {
        let Self {
            id,
            label,
            icon,
            kind,
            explicit_kind,
            outline,
            legacy_size,
            disabled,
            loading,
            tooltip,
            on_click,
            dropdown_menu,
            dropdown_caret,
            selected,
            style,
            ..
        } = self;

        let mut button = LegacyButton::new(id);
        if explicit_kind {
            button = match kind {
                ButtonKind::Primary => button.primary(),
                ButtonKind::Secondary => button.secondary(),
                ButtonKind::Ghost => button.ghost(),
                ButtonKind::Danger => button.danger(),
            };
        }
        if outline {
            button = button.outline();
        }
        match legacy_size {
            LegacySize::XSmall => button = button.xsmall(),
            LegacySize::Small => button = button.small(),
            LegacySize::Medium => {}
        }
        if let Some(label) = label {
            button = button.label(label);
        }
        if let Some(icon) = icon {
            button = button.icon(icon);
        }
        if disabled {
            button = button.disabled(true);
        }
        if loading {
            button = button.loading(true);
        }
        if let Some(tooltip) = tooltip {
            button = button.tooltip(tooltip);
        }
        if let Some(selected) = selected {
            button = button.selected(selected);
        }
        if dropdown_caret {
            button = button.dropdown_caret(true);
        }
        if let Some(on_click) = on_click {
            button = button.on_click(move |event, window, cx| on_click(event, window, cx));
        }
        button.style().refine(&style);
        match dropdown_menu {
            Some(menu) => button
                .dropdown_menu(move |popup, window, cx| menu(popup, window, cx))
                .into_any_element(),
            None => button.into_any_element(),
        }
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.uses_legacy() {
            return self.render_legacy(window, cx);
        }

        let Self {
            id,
            label,
            icon,
            retry,
            kind,
            size,
            disabled,
            loading,
            tooltip,
            on_click,
            style,
            ..
        } = self;

        let label = label.unwrap_or_default();
        let interactive = !disabled && !loading;
        let (height, pad_x, radius_px, font_size, icon_size, gap) = match size {
            ButtonSize::ExtraSmall => (px(24.), px(8.), radius::MD, text::xs(), 12., px(4.)),
            ButtonSize::Small => (px(26.), px(10.), radius::MD, text::xs(), 13., px(5.)),
            ButtonSize::Regular => (px(30.), px(12.), radius::MENU, text::sm(), 14., px(6.)),
            ButtonSize::Dialog => (px(30.), px(14.), radius::MENU, text::sm(), 14., px(6.)),
        };

        let hover_state = window.use_keyed_state(
            SharedString::from(format!("button-hover:{id:?}")),
            cx,
            |_, _| false,
        );
        let hovered = *hover_state.read(cx);
        let turns = retry.then(|| {
            window.use_keyed_state(
                SharedString::from(format!("button-turns:{id:?}")),
                cx,
                |_, _| 0usize,
            )
        });
        let press_state = window.use_keyed_state(
            SharedString::from(format!("button-press:{id:?}")),
            cx,
            |_, _| false,
        );
        let pressed = *press_state.read(cx);
        let focus_state = window.use_keyed_state(
            SharedString::from(format!("button-focus:{id:?}")),
            cx,
            |_, cx| cx.focus_handle(),
        );
        let focus = focus_state.read(cx).clone();

        let light = runtime::palette().appearance == Appearance::Light;
        let look = look(kind, light);
        let rest_or_pressed = if pressed && interactive {
            (look.pressed_fill, look.hover_text, look.pressed_border)
        } else if hovered && interactive {
            (look.hover_fill, look.hover_text, look.hover_border)
        } else {
            (look.rest_fill, look.rest_text, look.rest_border)
        };
        let (target_fill, target_text, target_border) = if disabled && kind == ButtonKind::Primary {
            // The accent faded under faded ink leaves neither readable.
            (
                color::selected(),
                color::text_secondary(),
                color::transparent(),
            )
        } else if disabled && kind == ButtonKind::Danger {
            // White ink faded onto faded red disappears: the red moves to the
            // words, over a tint of itself.
            (
                color::danger().opacity(0.14),
                color::danger(),
                color::transparent(),
            )
        } else if disabled {
            // The same colors, faded, so a disabled button stays legible
            // without changing its color family.
            (
                look.rest_fill.opacity(0.6),
                look.rest_text.opacity(0.75),
                color::transparent(),
            )
        } else {
            rest_or_pressed
        };

        let policy = ui_motion::Transition::new(motion::fast());
        let fill = ui_motion::transition(
            SharedString::from(format!("button-fill:{id:?}")),
            Hsla::from(target_fill),
            policy.clone(),
            window,
            cx,
        );
        let ink = ui_motion::transition(
            SharedString::from(format!("button-ink:{id:?}")),
            Hsla::from(target_text),
            policy.clone(),
            window,
            cx,
        );
        let border = ui_motion::transition(
            SharedString::from(format!("button-border:{id:?}")),
            Hsla::from(target_border),
            policy.clone(),
            window,
            cx,
        );
        let sink = ui_motion::transition(
            SharedString::from(format!("button-sink:{id:?}")),
            if pressed && interactive { 1.0 } else { 0.0 },
            policy.clone(),
            window,
            cx,
        );
        // A button with no face at rest has no depth there either.
        let lifted = kind != ButtonKind::Ghost || (interactive && (hovered || pressed));
        let depth = ui_motion::transition(
            SharedString::from(format!("button-depth:{id:?}")),
            if lifted { look.shadow_scale } else { 0. },
            policy,
            window,
            cx,
        );

        let rim_darken = if light { 0. } else { look.rim_darken };
        let shadows = if disabled || depth <= 0. {
            Vec::new()
        } else {
            depth_shadows(
                Rgba::from(fill),
                rim_darken,
                look.inner_highlight,
                depth,
                sink,
            )
        };

        let hover_for_hover = hover_state.clone();
        let press_for_hover = press_state.clone();
        let press_for_down = press_state.clone();
        let press_for_up = press_state.clone();
        let press_for_out = press_state.clone();
        let press_for_key_down = press_state.clone();
        let press_for_key_up = press_state;

        // On its own fill the ring takes the ink's color, elsewhere the accent.
        let focus_ring = Hsla::from(match kind {
            ButtonKind::Primary | ButtonKind::Danger => look.rest_text,
            ButtonKind::Secondary | ButtonKind::Ghost => color::accent(),
        });
        let spinner = loading.then(|| {
            glyph(
                SharedString::from(format!("button-spin:{id:?}")),
                Glyph::Spin,
                icon_size,
                Rgba::from(ink),
            )
        });

        let arrow = turns.as_ref().filter(|_| !loading).map(|turns| {
            retry_icon(
                SharedString::from(format!("button-arrow:{id:?}")),
                *turns.read(cx),
                icon_size,
                Rgba::from(ink),
            )
        });
        let turns_for_hover = turns.clone();

        let mut button = div()
            .id(id)
            .relative()
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .tab_index(if interactive { 0 } else { -1 })
            .track_focus(&focus)
            .focus_visible(move |focused| focused.border_2().border_color(focus_ring))
            .flex_shrink_0()
            .h(height)
            .px(pad_x)
            .flex()
            .items_center()
            .justify_center()
            .gap(gap)
            .rounded(radius_px)
            .bg(fill)
            .shadow(shadows)
            .text_size(font_size)
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .whitespace_nowrap()
            .border(px(STROKE_WIDTH))
            .border_color(border)
            .when(interactive, |button| button.cursor_pointer());
        button.style().refine(&style);

        if interactive {
            button = button
                .on_hover(move |is_hovered: &bool, _, cx| {
                    hover_for_hover.update(cx, |state, cx| {
                        if *state != *is_hovered {
                            *state = *is_hovered;
                            cx.notify();
                            if *is_hovered && let Some(turns) = &turns_for_hover {
                                turns.update(cx, |turns, _| *turns += 1);
                            }
                        }
                    });
                    if !*is_hovered {
                        press_for_hover.update(cx, |state, cx| {
                            if *state {
                                *state = false;
                                cx.notify();
                            }
                        });
                    }
                })
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    if let Some(turns) = &turns {
                        turns.update(cx, |turns, _| *turns += 1);
                    }
                    press_for_down.update(cx, |state, cx| {
                        if !*state {
                            *state = true;
                            cx.notify();
                        }
                    });
                })
                .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                    press_for_up.update(cx, |state, cx| {
                        if *state {
                            *state = false;
                            cx.notify();
                        }
                    });
                })
                .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                    press_for_out.update(cx, |state, cx| {
                        if *state {
                            *state = false;
                            cx.notify();
                        }
                    });
                })
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    let key = event.keystroke.key.as_str();
                    if (key == "enter" || key == "space") && !event.is_held {
                        press_for_key_down.update(cx, |state, cx| {
                            if !*state {
                                *state = true;
                                cx.notify();
                            }
                        });
                    }
                })
                .on_key_up(move |event: &KeyUpEvent, _, cx| {
                    let key = event.keystroke.key.as_str();
                    if key == "enter" || key == "space" {
                        press_for_key_up.update(cx, |state, cx| {
                            if *state {
                                *state = false;
                                cx.notify();
                            }
                        });
                    }
                });
            if let Some(handler) = on_click {
                button = button.on_click(move |event, window, cx| handler(event, window, cx));
            }
        }

        let words = |label: SharedString| div().min_w_0().truncate().child(label);
        match (spinner, icon) {
            (Some(spinner), icon) if icon.is_some() || retry => {
                button = button.child(spinner).child(words(label))
            }
            (Some(spinner), _) => {
                button = button.child(words(label).opacity(0.)).child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(spinner),
                );
            }
            (None, icon) => {
                button = button
                    .children(arrow)
                    .children(icon.map(|icon| icon.size(px(icon_size)).text_color(ink)))
                    .child(words(label));
            }
        }
        if let Some(tooltip) = tooltip {
            button =
                button.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx));
        }

        button.into_any_element()
    }
}
