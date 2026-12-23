//! Creating, saving, renaming, duplicating and deleting named user themes.
//!
//! A theme starts as a snapshot: the built-in dark or light palette, a
//! preset, another of the user's themes, or the colors currently on screen.
//! The snapshot materializes every color role, so the saved theme is
//! complete and looks the same whatever the built-in palettes do later.

use std::rc::Rc;

use gpui_kit::component::input::InputState;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, FontWeight, Window, div};
use settings::{ColorRole, CustomThemeColors, Settings, ThemePref};

use super::presets::PRESETS;
use super::swatch_dot;
use crate::settings_store::SettingsStore;
use crate::ui::runtime::{
    Appearance, Palette, apply_custom_colors, format_hex, palette, palette_role_color,
    parse_hex_rgba,
};
use crate::ui::tokens;
use crate::ui::tokens::radius;
use crate::ui::{PromptField, confirm, text_prompt, tight};
use crate::ui::{color, space, text};

/// One thing a new theme can start from: a label, a subtitle, and the
/// materialized snapshot it starts as.
struct ThemeBase {
    label: String,
    subtitle: String,
    appearance: ThemePref,
    colors: CustomThemeColors,
}

impl ThemeBase {
    fn swatch(&self, hex: Option<&str>, fallback: gpui_kit::Rgba) -> gpui_kit::Rgba {
        hex.and_then(|hex| parse_hex_rgba(hex, 1.0))
            .unwrap_or(fallback)
    }
}

/// Every role of `palette`, as a complete set of hex overrides. The colors
/// without a role (code, git, the cursor) stay as `overrides` has them.
fn materialize(palette: &Palette, overrides: &CustomThemeColors) -> CustomThemeColors {
    let mut colors = overrides.clone();
    for role in ColorRole::ALL {
        // What the theme says itself stays as it says it.
        if colors.get(role).is_some() {
            continue;
        }
        let color = palette_role_color(palette, role);
        let alpha = !role.alpha_follows_settings() && color.a < 0.999;
        colors.set(role, Some(&format_hex(color, alpha)));
    }
    colors
}

/// A complete snapshot of `appearance` wearing `overrides`.
fn snapshot(
    appearance: Appearance,
    overrides: &CustomThemeColors,
    current: &Settings,
) -> ThemeBase {
    let mut palette = Palette::resolve(
        appearance,
        current.accent,
        current.opacity,
        current.backdrop,
    );
    apply_custom_colors(&mut palette, overrides);
    ThemeBase {
        label: String::new(),
        subtitle: String::new(),
        appearance: match appearance {
            Appearance::Dark => ThemePref::Dark,
            Appearance::Light => ThemePref::Light,
        },
        colors: materialize(&palette, overrides),
    }
}

/// The colors on screen right now, materialized: what "Save as theme"
/// stores.
fn current_snapshot(current: &Settings) -> ThemeBase {
    let live = palette();
    let mut base = snapshot(live.appearance, &current.custom_colors, current);
    // `snapshot` rebuilt the palette from the working colors, which is the
    // live palette already; keep its appearance.
    base.appearance = match live.appearance {
        Appearance::Dark => ThemePref::Dark,
        Appearance::Light => ThemePref::Light,
    };
    base
}

/// Everything a new theme can start from, in picker order: the built-in
/// palettes, the presets, then the user's own themes.
fn bases(current: &Settings) -> Vec<ThemeBase> {
    let mut bases = vec![
        ThemeBase {
            label: "Built-in Dark".into(),
            subtitle: "The default dark glass palette".into(),
            ..snapshot(Appearance::Dark, &CustomThemeColors::default(), current)
        },
        ThemeBase {
            label: "Built-in Light".into(),
            subtitle: "The light glass palette".into(),
            ..snapshot(Appearance::Light, &CustomThemeColors::default(), current)
        },
    ];
    for preset in PRESETS.iter().filter(|preset| preset.name != "Default") {
        let mut colors = CustomThemeColors::default();
        (preset.apply)(&mut colors);
        bases.push(ThemeBase {
            label: preset.name.into(),
            subtitle: preset.subtitle.into(),
            ..snapshot(Appearance::Dark, &colors, current)
        });
    }
    for theme in &current.themes {
        let appearance = if theme.appearance == ThemePref::Light {
            Appearance::Light
        } else {
            Appearance::Dark
        };
        bases.push(ThemeBase {
            label: theme.name.clone(),
            subtitle: "One of your themes".into(),
            ..snapshot(appearance, &theme.colors, current)
        });
    }
    bases
}

/// The "New theme" dialog's state: a name and the picked starting point.
struct NewThemeDialog {
    name: Entity<InputState>,
    bases: Rc<Vec<ThemeBase>>,
    selected: usize,
}

impl Render for NewThemeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<gpui_kit::AnyElement> = self
            .bases
            .iter()
            .enumerate()
            .map(|(ix, base)| {
                let selected = ix == self.selected;
                h_flex()
                    .id(("theme-base", ix))
                    .w_full()
                    .px(space::s3())
                    .py(space::s2())
                    .gap(space::s3())
                    .items_center()
                    .rounded(radius::MD)
                    .border_1()
                    .border_color(if selected {
                        color::accent()
                    } else {
                        color::border_subtle()
                    })
                    .bg(if selected {
                        color::selected()
                    } else {
                        color::group()
                    })
                    .cursor_pointer()
                    .hover(|row| row.border_color(color::border()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = ix;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .gap(tight::SM)
                            .flex_shrink_0()
                            .child(swatch_dot(
                                base.swatch(base.colors.window.as_deref(), color::window_opaque()),
                            ))
                            .child(swatch_dot(
                                base.swatch(base.colors.panel.as_deref(), color::panel()),
                            ))
                            .child(swatch_dot(
                                base.swatch(base.colors.overlay.as_deref(), color::overlay()),
                            ))
                            .child(swatch_dot(
                                base.swatch(base.colors.accent.as_deref(), color::accent()),
                            )),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(text::sm())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color::text())
                                    .child(base.label.clone()),
                            )
                            .child(
                                div()
                                    .text_size(text::xs())
                                    .text_color(color::text_tertiary())
                                    .child(base.subtitle.clone()),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        v_flex()
            .w_full()
            .gap(space::s3())
            .child(
                v_flex()
                    .gap(tight::MD)
                    .child(
                        div()
                            .text_size(text::xs())
                            .text_color(color::text_secondary())
                            .child("Theme name"),
                    )
                    .child(crate::ui::field(&self.name, cx)),
            )
            .child(
                div()
                    .id("theme-bases")
                    .h(tokens::settings::DIALOG_COLORS)
                    .overflow_y_scrollbar()
                    .child(v_flex().gap(space::s2()).px(tight::HAIR).children(rows)),
            )
            .child(
                div()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child("The new theme becomes active. Every color stays editable afterwards."),
            )
    }
}

/// Opens "New theme": name the theme, pick what it starts from, and it is
/// created, activated and saved to `settings.json` at once.
pub(super) fn open_new_theme(window: &mut Window, cx: &mut App, settings: Entity<SettingsStore>) {
    let current = settings.read(cx).settings().clone();
    let bases: Rc<Vec<ThemeBase>> = Rc::new(bases(&current));
    let suggested = suggested_name(&current);
    let name_input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("My theme")
            .default_value(suggested)
    });
    let settings_for_create = settings.clone();
    let bases_for_create = bases.clone();
    let name_for_create = name_input.clone();
    // Start from the built-in palette matching what is on screen, so the
    // row already checked reads as "continue from here".
    let selected = usize::from(palette().appearance == Appearance::Light);
    let picker = cx.new(move |_| NewThemeDialog {
        name: name_input,
        bases,
        selected,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let create_settings = settings_for_create.clone();
        let create_bases = bases_for_create.clone();
        let create_name = name_for_create.clone();
        let create_dialog = picker.clone();
        let footer = h_flex()
            .w_full()
            .items_center()
            .justify_end()
            .gap(space::s2())
            .child(crate::ui::dialog_secondary_button(
                "new-theme-cancel",
                "Cancel",
                |_, window, cx| window.close_dialog(cx),
            ))
            .child(crate::ui::dialog_primary_button(
                "new-theme-create",
                "Create theme",
                move |_, window, cx| {
                    let picked = create_dialog.read(cx).selected;
                    let Some(base) = create_bases.get(picked) else {
                        return;
                    };
                    let name = create_name.read(cx).value().to_string();
                    let (appearance, colors) = (base.appearance, base.colors.clone());
                    create_settings.update(cx, |store, cx| {
                        store.update_settings(cx, |settings| {
                            settings.create_theme(&name, appearance, colors);
                        });
                    });
                    window.close_dialog(cx);
                },
            ));
        crate::ui::styled_dialog(dialog, crate::ui::DIALOG_WIDTH).child(crate::ui::dialog_frame(
            "New theme".into(),
            Some("Name it, then pick what it starts from.".into()),
            picker.clone(),
            footer,
            |_, window, cx| window.close_dialog(cx),
        ))
    });
}

/// The name the dialog suggests: "My theme", numbered past the taken ones
/// by [`Settings::create_theme`] when needed.
fn suggested_name(_current: &Settings) -> String {
    settings::DEFAULT_THEME_NAME.to_owned()
}

/// Saves the colors currently on screen as a new named theme.
pub(super) fn open_save_as_theme(
    window: &mut Window,
    cx: &mut App,
    settings: Entity<SettingsStore>,
) {
    text_prompt(
        window,
        cx,
        "Save as theme",
        "Save theme",
        vec![
            PromptField::new("Theme name")
                .placeholder("My theme")
                .optional(),
        ],
        move |values, _, cx| {
            let name = values.into_iter().next().unwrap_or_default();
            let current = settings.read(cx).settings().clone();
            let base = current_snapshot(&current);
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| {
                    settings.create_theme(&name, base.appearance, base.colors);
                });
            });
        },
    );
}

/// Renames the theme `id`, prompting with its current name filled in.
pub(super) fn open_rename_theme(
    window: &mut Window,
    cx: &mut App,
    settings: Entity<SettingsStore>,
    id: String,
    name: String,
) {
    text_prompt(
        window,
        cx,
        "Rename theme",
        "Rename",
        vec![PromptField::new("Theme name").value(name).optional()],
        move |values, _, cx| {
            let name = values.into_iter().next().unwrap_or_default();
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| {
                    settings.rename_theme(&id, &name);
                });
            });
        },
    );
}

/// Duplicates the theme `id` under a suggested copy name and activates it.
pub(super) fn open_duplicate_theme(
    window: &mut Window,
    cx: &mut App,
    settings: Entity<SettingsStore>,
    id: String,
    name: String,
) {
    text_prompt(
        window,
        cx,
        format!("Duplicate “{name}”"),
        "Duplicate",
        vec![
            PromptField::new("Theme name")
                .value(format!("{name} copy"))
                .optional(),
        ],
        move |values, _, cx| {
            let name = values.into_iter().next().unwrap_or_default();
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| {
                    settings.duplicate_theme(&id, &name);
                });
            });
        },
    );
}

/// Deletes the theme `id` after a danger confirmation.
pub(super) fn open_delete_theme(
    window: &mut Window,
    cx: &mut App,
    settings: Entity<SettingsStore>,
    id: String,
    name: String,
) {
    confirm(
        window,
        cx,
        format!("Delete theme “{name}”?"),
        "The saved theme is removed. If it is active, its colors stay on \
         show as unsaved custom colors.",
        "Delete theme",
        true,
        move |_, cx| {
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| {
                    settings.delete_theme(&id);
                });
            });
        },
    );
}
