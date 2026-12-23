//! The per-role color picker dialog: sliders, hex input and live apply.

use settings::ColorRole;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};

use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Entity, FontWeight, Rgba, Subscription, Window, div, relative};

use crate::settings_store::SettingsStore;
use crate::ui::runtime::{self, format_hex, parse_hex_rgba};
use crate::ui::tokens::radius;
use crate::ui::{self, color, size, space, text, tight};

use crate::ui::tokens;

const QUICK_SWATCHES: &[&str] = &[
    "#d4d4d8", "#f8fafc", "#4c8dff", "#38bdf8", "#818cf8", "#a78bfa", "#e879f9", "#fb7185",
    "#ff6b6b", "#f97316", "#f5b544", "#a3e635", "#4cc38a", "#2dd4bf", "#1e1e1e", "#000000",
];

/// Interactive color picker dialog built with openAE's normal `dialog_frame`.
struct ColorPickerDialog {
    role: ColorRole,
    settings: Entity<SettingsStore>,
    initial: Rgba,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    r_slider: Entity<SliderState>,
    g_slider: Entity<SliderState>,
    b_slider: Entity<SliderState>,
    a_slider: Entity<SliderState>,
    hex_input: Entity<InputState>,
    syncing: bool,
    _subscriptions: Vec<Subscription>,
}

impl ColorPickerDialog {
    fn new(
        role: ColorRole,
        initial: Rgba,
        settings: Entity<SettingsStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // An alpha that comes from the opacity setting is not the theme's:
        // picked here it would be stored, and the setting would stop reaching
        // the color. So it shows as full, which stores none.
        let colors = settings.read(cx).settings().colors(runtime::mode());
        let declared = colors.get(role);
        let initial = if role.alpha_follows_settings() && declared.is_none_or(|hex| hex.len() < 9) {
            Rgba { a: 1., ..initial }
        } else {
            initial
        };
        let r = (initial.r.clamp(0., 1.) * 255.).round();
        let g = (initial.g.clamp(0., 1.) * 255.).round();
        let b = (initial.b.clamp(0., 1.) * 255.).round();
        let a = (initial.a.clamp(0., 1.) * 100.).round();

        let make_slider = |max: f32, val: f32, cx: &mut Context<Self>| {
            cx.new(|_| {
                SliderState::new()
                    .min(0.)
                    .max(max)
                    .step(1.)
                    .default_value(val)
            })
        };
        let r_slider = make_slider(255., r, cx);
        let g_slider = make_slider(255., g, cx);
        let b_slider = make_slider(255., b, cx);
        let a_slider = make_slider(100., a, cx);
        let initial_hex = format_hex(initial, initial.a < 0.999);
        let hex_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("#rrggbb or #rrggbbaa")
                .default_value(initial_hex)
        });

        let sub_r = cx.subscribe_in(
            &r_slider,
            window,
            |this, _, event: &SliderEvent, window, cx| {
                let (SliderEvent::Change(val) | SliderEvent::Release(val)) = event;
                this.r = val.start();
                this.sync_hex_from_sliders(window, cx);
            },
        );
        let sub_g = cx.subscribe_in(
            &g_slider,
            window,
            |this, _, event: &SliderEvent, window, cx| {
                let (SliderEvent::Change(val) | SliderEvent::Release(val)) = event;
                this.g = val.start();
                this.sync_hex_from_sliders(window, cx);
            },
        );
        let sub_b = cx.subscribe_in(
            &b_slider,
            window,
            |this, _, event: &SliderEvent, window, cx| {
                let (SliderEvent::Change(val) | SliderEvent::Release(val)) = event;
                this.b = val.start();
                this.sync_hex_from_sliders(window, cx);
            },
        );
        let sub_a = cx.subscribe_in(
            &a_slider,
            window,
            |this, _, event: &SliderEvent, window, cx| {
                let (SliderEvent::Change(val) | SliderEvent::Release(val)) = event;
                this.a = val.start();
                this.sync_hex_from_sliders(window, cx);
            },
        );
        let sub_hex = cx.subscribe_in(
            &hex_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if this.syncing || !matches!(event, InputEvent::Change) {
                    return;
                }
                let text = this.hex_input.read(cx).value().to_string();
                if let Some(parsed) = parse_hex_rgba(&text, this.a / 100.) {
                    this.apply_rgba_to_sliders(parsed, window, cx);
                }
            },
        );

        Self {
            role,
            settings,
            initial,
            r,
            g,
            b,
            a,
            r_slider,
            g_slider,
            b_slider,
            a_slider,
            hex_input,
            syncing: false,
            _subscriptions: vec![sub_r, sub_g, sub_b, sub_a, sub_hex],
        }
    }

    fn current_rgba(&self) -> Rgba {
        Rgba {
            r: (self.r / 255.).clamp(0., 1.),
            g: (self.g / 255.).clamp(0., 1.),
            b: (self.b / 255.).clamp(0., 1.),
            a: (self.a / 100.).clamp(0., 1.),
        }
    }

    fn sync_hex_from_sliders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hex = format_hex(self.current_rgba(), self.a < 99.5);
        self.syncing = true;
        self.hex_input
            .update(cx, |input, cx| input.set_value(hex, window, cx));
        self.syncing = false;
        cx.notify();
    }

    fn apply_rgba_to_sliders(&mut self, rgba: Rgba, window: &mut Window, cx: &mut Context<Self>) {
        self.r = (rgba.r * 255.).round();
        self.g = (rgba.g * 255.).round();
        self.b = (rgba.b * 255.).round();
        self.a = (rgba.a * 100.).round();
        self.r_slider
            .update(cx, |s, cx| s.set_value(self.r, window, cx));
        self.g_slider
            .update(cx, |s, cx| s.set_value(self.g, window, cx));
        self.b_slider
            .update(cx, |s, cx| s.set_value(self.b, window, cx));
        self.a_slider
            .update(cx, |s, cx| s.set_value(self.a, window, cx));
        cx.notify();
    }

    fn apply_to_settings(&self, cx: &mut Context<Self>) {
        let hex = format_hex(self.current_rgba(), self.a < 99.5);
        let role = self.role;
        self.settings.update(cx, |store, cx| {
            // `edit_color` writes into the active user theme when there is
            // one, so the color is saved under that theme's name.
            store.update_settings(cx, |s| s.edit_color(role, Some(&hex), runtime::mode()));
        });
    }

    fn reset_role(&self, cx: &mut Context<Self>) {
        let role = self.role;
        self.settings.update(cx, |store, cx| {
            store.update_settings(cx, |s| s.edit_color(role, None, runtime::mode()));
        });
    }
}

fn slider_row(label: &'static str, slider: &Entity<SliderState>, value: String, tint: Rgba) -> Div {
    h_flex()
        .w_full()
        .gap(space::s3())
        .items_center()
        .child(
            div()
                .w(tokens::settings::CHANNEL)
                .text_size(text::xs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text_secondary())
                .child(label),
        )
        .child(div().flex_1().child(Slider::new(slider).bg(tint)))
        .child(
            div()
                .w(tokens::settings::CHANNEL_VALUE)
                .text_right()
                .text_size(text::xs())
                .text_color(color::text())
                .child(value),
        )
}

impl Render for ColorPickerDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current_rgba();
        let red = Rgba {
            r: 0.94,
            g: 0.35,
            b: 0.35,
            a: 1.0,
        };
        let green = Rgba {
            r: 0.30,
            g: 0.78,
            b: 0.54,
            a: 1.0,
        };
        let blue = Rgba {
            r: 0.30,
            g: 0.55,
            b: 1.0,
            a: 1.0,
        };

        v_flex()
            .w_full()
            .gap(space::s3())
            .child(
                // Before / After preview bar
                h_flex()
                    .w_full()
                    .h(tokens::settings::PICKED_COLOR)
                    .rounded(radius::MD)
                    .overflow_hidden()
                    .border_1()
                    .border_color(color::text_tertiary())
                    .child(div().w(relative(0.35)).h_full().bg(self.initial))
                    .child(div().flex_1().h_full().bg(current)),
            )
            .child(
                v_flex()
                    .gap(space::s2())
                    .child(slider_row(
                        "Red",
                        &self.r_slider,
                        format!("{:.0}", self.r),
                        red,
                    ))
                    .child(slider_row(
                        "Green",
                        &self.g_slider,
                        format!("{:.0}", self.g),
                        green,
                    ))
                    .child(slider_row(
                        "Blue",
                        &self.b_slider,
                        format!("{:.0}", self.b),
                        blue,
                    ))
                    .child(slider_row(
                        "Alpha",
                        &self.a_slider,
                        format!("{:.0}%", self.a),
                        color::accent(),
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(space::s2())
                    .items_center()
                    .child(
                        div()
                            .text_size(text::xs())
                            .text_color(color::text_secondary())
                            .child("Hex"),
                    )
                    .child(div().flex_1().child(crate::ui::field(&self.hex_input, cx))),
            )
            .child(h_flex().w_full().flex_wrap().gap(tight::LG).children(
                QUICK_SWATCHES.iter().enumerate().map(|(ix, hex)| {
                    let rgba = parse_hex_rgba(hex, 1.0).unwrap_or(current);
                    div()
                        .id(("picker-swatch", ix))
                        .role(gpui_kit::Role::Button)
                        .aria_label(*hex)
                        .aria_selected(false)
                        .tab_index(0)
                        .size(size::control_xs())
                        .rounded(radius::SM)
                        .border_1()
                        .border_color(color::text_tertiary())
                        .bg(rgba)
                        .cursor_pointer()
                        .hover(|this| this.border_color(color::text()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_rgba_to_sliders(rgba, window, cx);
                            this.sync_hex_from_sliders(window, cx);
                        }))
                }),
            ))
    }
}

pub(super) fn open_color_picker(
    window: &mut Window,
    cx: &mut App,
    role: ColorRole,
    initial: Rgba,
    settings: Entity<SettingsStore>,
) {
    let picker = cx.new(|cx| ColorPickerDialog::new(role, initial, settings, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        let apply_picker = picker.clone();
        let reset_picker = picker.clone();
        let footer = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(space::s2())
            .child(ui::dialog_secondary_button(
                "color-picker-reset",
                "Reset",
                move |_, window, cx| {
                    reset_picker.update(cx, |p, cx| p.reset_role(cx));
                    window.close_dialog(cx);
                },
            ))
            .child(
                h_flex()
                    .gap(space::s2())
                    .child(ui::dialog_secondary_button(
                        "color-picker-cancel",
                        "Cancel",
                        |_, window, cx| window.close_dialog(cx),
                    ))
                    .child(ui::dialog_primary_button(
                        "color-picker-apply",
                        "Apply",
                        move |_, window, cx| {
                            apply_picker.update(cx, |p, cx| p.apply_to_settings(cx));
                            window.close_dialog(cx);
                        },
                    )),
            );
        ui::styled_dialog(dialog, ui::DIALOG_WIDTH).child(ui::dialog_frame(
            format!("Pick {} color", role.label()).into(),
            Some(role.description().into()),
            picker.clone(),
            footer,
            |_, window, cx| window.close_dialog(cx),
        ))
    });
}
