//! The Themes page, kept deliberately plain: a toolbar line (what's active,
//! plus New / Save as), the appearance picker, then three flat lists —
//! your saved themes, the presets, and every color role. One row each,
//! name and swatches on the left, the action on the right. There is no
//! live-preview card: picking anything repaints the app behind this
//! window at once, which is the preview.
//!
//! Editing a color writes into the active saved theme when there is one,
//! otherwise into the unsaved custom colors (see `settings::Settings`).

mod color_picker;
mod dialogs;
mod presets;

use gpui_kit::assets::IconName;
use settings::{ColorRole, ThemePref};

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, Rgba, TestSupportExt as _, Window, div, px};

use super::SettingsWindow;
use super::controls::{group, group_any, row};
use crate::ui::icon_button;

use crate::ui::InteractionExt as _;
use crate::ui::runtime::{format_hex, palette, palette_role_color, parse_hex_rgba};
use crate::ui::tokens::radius;
use crate::ui::{color, space, text};

use color_picker::open_color_picker;
use dialogs::{
    open_delete_theme, open_duplicate_theme, open_new_theme, open_rename_theme, open_save_as_theme,
};
use presets::PRESETS;

/// One small color dot, as used in a theme or preset row's swatch strip.
pub(super) fn swatch_dot(rgba: Rgba) -> Div {
    div()
        .size(px(14.))
        .rounded_full()
        .border_1()
        // A theme's surfaces are near its own background: only the outline
        // shows the dot is there.
        .border_color(color::text_tertiary())
        .bg(rgba)
}

/// The four dots that summarize a theme: window, panel, overlay, accent.
fn swatch_strip(colors: &[(Option<String>, Rgba)]) -> Div {
    h_flex()
        .gap(px(4.))
        .flex_shrink_0()
        .items_center()
        .children(colors.iter().map(|(hex, fallback)| {
            swatch_dot(
                hex.as_ref()
                    .and_then(|hex| parse_hex_rgba(hex, 1.0))
                    .unwrap_or(*fallback),
            )
        }))
}

/// A small action button on the Themes page: bordered, raised, and red
/// when `danger`.
fn theme_action_button(
    id: impl Into<gpui_kit::ElementId>,
    label: &str,
    danger: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(28.))
        .px(space::s3())
        .flex()
        .flex_shrink_0()
        .items_center()
        .rounded(radius::MD)
        .border_1()
        .border_color(color::border())
        .bg(color::raised())
        .text_size(text::xs())
        .font_weight(FontWeight::MEDIUM)
        .text_color(if danger {
            color::danger()
        } else {
            color::text()
        })
        .clickable_row()
        .child(label.to_owned())
        .on_click(on_click)
        .test_support()
}

fn appearance_label(theme: ThemePref) -> &'static str {
    match theme {
        ThemePref::Dark => "Dark",
        ThemePref::Light => "Light",
        ThemePref::System => "System",
    }
}

/// The appearance picker options, in [`appearance_label`] order.
const APPEARANCES: [&str; 3] = ["Dark", "Light", "System"];

fn appearance_ix(theme: ThemePref) -> usize {
    match theme {
        ThemePref::Dark => 0,
        ThemePref::Light => 1,
        ThemePref::System => 2,
    }
}

fn appearance_from_ix(ix: usize) -> ThemePref {
    match ix {
        1 => ThemePref::Light,
        2 => ThemePref::System,
        _ => ThemePref::Dark,
    }
}

impl SettingsWindow {
    /// Builds the Themes settings page.
    pub(super) fn theme_editor(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let current = self.current(cx);
        let live_palette = palette();
        let override_count = current.custom_colors.count();
        let active_theme = current.active_user_theme().cloned();
        let query = self.search_query(cx);
        let matches = |haystacks: &[String]| -> bool {
            query.is_empty()
                || haystacks
                    .iter()
                    .any(|haystack| haystack.to_lowercase().contains(&query))
        };

        // One status line + the page's actions, instead of a card full of
        // buttons whose set changed with the state.
        let status_text = if let Some(theme) = &active_theme {
            format!(
                "\u{201c}{}\u{201d} is active \u{2014} color edits save into it.",
                theme.name
            )
        } else if override_count > 0 {
            format!(
                "{override_count} custom {} not saved as a theme yet.",
                if override_count == 1 {
                    "color"
                } else {
                    "colors"
                }
            )
        } else {
            format!(
                "Using the built-in {} palette.",
                appearance_label(current.theme).to_lowercase()
            )
        };
        let mut toolbar_actions = h_flex().gap(space::s2()).flex_shrink_0();
        if active_theme.is_none() && override_count > 0 {
            let settings = self.settings.clone();
            toolbar_actions = toolbar_actions.child(theme_action_button(
                "theme-save-as",
                "Save as theme\u{2026}",
                false,
                move |_, window, cx| open_save_as_theme(window, cx, settings.clone()),
            ));
        }
        if override_count > 0 {
            toolbar_actions = toolbar_actions.child(theme_action_button(
                "theme-reset-all",
                "Reset colors",
                false,
                cx.listener(|this, _, _, cx| {
                    this.settings.update(cx, |store, cx| {
                        store.update_settings(cx, |settings| {
                            settings.clear_custom_colors();
                        });
                    });
                    cx.notify();
                }),
            ));
        }
        let settings = self.settings.clone();
        toolbar_actions = toolbar_actions.child(theme_action_button(
            "theme-new",
            "New theme\u{2026}",
            false,
            move |_, window, cx| open_new_theme(window, cx, settings.clone()),
        ));
        let toolbar = h_flex()
            .w_full()
            .gap(space::s3())
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(text::sm())
                    .text_color(color::text_tertiary())
                    .child(status_text),
            )
            .child(toolbar_actions);

        let appearance = group(
            "Appearance",
            vec![row(
                "Theme",
                "Dark, light, or match your system. Picking a built-in palette leaves any saved theme untouched.",
                self.segmented(
                    "theme-appearance",
                    &APPEARANCES,
                    appearance_ix(current.theme),
                    |settings, ix| {
                        let picked = appearance_from_ix(ix);
                        // Re-picking the active theme's own appearance is a
                        // no-op, not a silent detach.
                        if settings.active_theme.is_none() || settings.theme != picked {
                            settings.detach_theme();
                            settings.theme = picked;
                        }
                    },
                    cx,
                ),
            )],
        );

        // Your themes: one row per theme.
        let mut theme_rows: Vec<Div> = Vec::new();
        for (ix, theme) in current.themes.iter().enumerate() {
            if !matches(std::slice::from_ref(&theme.name)) {
                continue;
            }
            let active = active_theme.as_ref().is_some_and(|t| t.id == theme.id);
            let caption = if theme.appearance == ThemePref::Light {
                "Light theme".to_owned()
            } else {
                "Dark theme".to_owned()
            };
            let mut actions = h_flex().gap(space::s1()).flex_shrink_0().items_center();
            if active {
                actions = actions.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::s1())
                        .pr(space::s2())
                        .text_size(text::xs())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::accent())
                        .child(gpui_kit::component::Icon::new(IconName::Check).size(px(14.)))
                        .child("Active"),
                );
            } else {
                let activate_settings = self.settings.clone();
                let activate_id = theme.id.clone();
                actions = actions.child(theme_action_button(
                    ("theme-activate", ix),
                    "Use",
                    false,
                    move |_, _, cx| {
                        activate_settings.update(cx, |store, cx| {
                            store.update_settings(cx, |settings| {
                                settings.activate_theme(&activate_id);
                            });
                        });
                    },
                ));
            }
            let dup_settings = self.settings.clone();
            let (dup_id, dup_name) = (theme.id.clone(), theme.name.clone());
            actions = actions.child(
                icon_button(("theme-duplicate", ix), IconName::Copy, "Duplicate\u{2026}").on_click(
                    move |_, window, cx| {
                        open_duplicate_theme(
                            window,
                            cx,
                            dup_settings.clone(),
                            dup_id.clone(),
                            dup_name.clone(),
                        )
                    },
                ),
            );
            let rename_settings = self.settings.clone();
            let (rename_id, rename_name) = (theme.id.clone(), theme.name.clone());
            actions = actions.child(
                icon_button(("theme-rename", ix), IconName::Pencil, "Rename\u{2026}").on_click(
                    move |_, window, cx| {
                        open_rename_theme(
                            window,
                            cx,
                            rename_settings.clone(),
                            rename_id.clone(),
                            rename_name.clone(),
                        )
                    },
                ),
            );
            let del_settings = self.settings.clone();
            let (del_id, del_name) = (theme.id.clone(), theme.name.clone());
            actions = actions.child(
                icon_button(("theme-delete", ix), IconName::Trash, "Delete theme").on_click(
                    move |_, window, cx| {
                        open_delete_theme(
                            window,
                            cx,
                            del_settings.clone(),
                            del_id.clone(),
                            del_name.clone(),
                        )
                    },
                ),
            );
            theme_rows.push(
                h_flex()
                    .px(space::s4())
                    .py(space::s2())
                    .gap(space::s3())
                    .items_center()
                    .child(swatch_strip(&[
                        (theme.colors.window.clone(), color::window_opaque()),
                        (theme.colors.panel.clone(), color::panel()),
                        (theme.colors.overlay.clone(), color::overlay()),
                        (theme.colors.accent.clone(), color::accent()),
                    ]))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(text::base())
                                    .font_weight(if active {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(color::text())
                                    .truncate()
                                    .child(theme.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(text::xs())
                                    .text_color(color::text_tertiary())
                                    .child(caption),
                            ),
                    )
                    .child(actions),
            );
        }
        if theme_rows.is_empty() && query.is_empty() {
            theme_rows.push(
                h_flex()
                    .px(space::s4())
                    .py(space::s3())
                    .gap(space::s3())
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(text::sm())
                            .text_color(color::text_tertiary())
                            .child("No saved themes yet. Creating one from a preset keeps these colors as your own copy."),
                    ),
            );
        }
        let your_themes = group("My themes", theme_rows);

        // Presets: one clickable row per preset; applying detaches any
        // active saved theme without deleting it.
        let preset_rows: Vec<_> = PRESETS
            .iter()
            .enumerate()
            .filter(|(_, preset)| matches(&[preset.name.to_owned(), preset.subtitle.to_owned()]))
            .map(|(ix, preset)| {
                let is_default = preset.name == "Default";
                let active = current.active_theme.is_none()
                    && (is_default && override_count == 0
                        || (!is_default
                            && current.custom_colors.accent.as_deref() == Some(preset.accent)
                            && current.custom_colors.window.as_deref() == Some(preset.window)));
                let apply_fn = preset.apply;
                let dot = |hex: &str, fallback: Rgba| parse_hex_rgba(hex, 1.0).unwrap_or(fallback);
                h_flex()
                    .id(format!("theme-preset-{ix}"))
                    .role(gpui_kit::Role::Button)
                    .aria_label(preset.name)
                    .aria_selected(active)
                    .tab_index(0)
                    .px(space::s4())
                    .py(space::s2())
                    .gap(space::s3())
                    .items_center()
                    .cursor_pointer()
                    .hover(|row| row.bg(color::hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.update(cx, |store, cx| {
                            store.update_settings(cx, |settings| {
                                settings.detach_theme();
                                if !is_default {
                                    settings.theme = ThemePref::Dark;
                                }
                                apply_fn(&mut settings.custom_colors);
                            });
                        });
                        cx.notify();
                    }))
                    .child(swatch_strip(&[
                        (
                            Some(preset.window.to_owned()),
                            dot(preset.window, color::window_opaque()),
                        ),
                        (
                            Some(preset.panel.to_owned()),
                            dot(preset.panel, color::panel()),
                        ),
                        (
                            Some(preset.overlay.to_owned()),
                            dot(preset.overlay, color::overlay()),
                        ),
                        (
                            Some(preset.accent.to_owned()),
                            dot(preset.accent, color::accent()),
                        ),
                    ]))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(text::base())
                                    .text_color(color::text())
                                    .child(preset.name),
                            )
                            .child(
                                div()
                                    .text_size(text::xs())
                                    .text_color(color::text_tertiary())
                                    .child(preset.subtitle),
                            ),
                    )
                    .child(if active {
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(space::s1())
                            .text_size(text::xs())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::accent())
                            .child(gpui_kit::component::Icon::new(IconName::Check).size(px(14.)))
                            .child("Active")
                            .into_any_element()
                    } else {
                        div()
                            .flex_shrink_0()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child("Apply")
                            .into_any_element()
                    })
                    .test_support()
                    .into_any_element()
            })
            .collect();
        let presets = group_any("Presets", preset_rows);

        // Every color role in one flat list: name, swatch and hex. The
        // per-role description is dropped (it is still searchable) so a
        // role is one short row, not a two-line block.
        let color_rows: Vec<Div> = ColorRole::ALL
            .iter()
            .copied()
            .filter(|role| {
                let hex = current
                    .custom_colors
                    .get(*role)
                    .map(str::to_owned)
                    .unwrap_or_default();
                matches(&[role.label().to_owned(), role.description().to_owned(), hex])
            })
            .map(|role| {
                self.color_role_row(
                    role,
                    &live_palette,
                    &current.custom_colors,
                    current.active_theme.is_some(),
                    cx,
                )
            })
            .collect();
        let colors = group("Colors", color_rows);

        vec![toolbar, appearance, your_themes, presets, colors]
    }

    fn color_role_row(
        &self,
        role: ColorRole,
        live_palette: &crate::ui::runtime::Palette,
        custom: &settings::CustomThemeColors,
        themed: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let current_rgba = palette_role_color(live_palette, role);
        let override_hex = custom.get(role).map(str::to_owned);
        let is_custom = override_hex.is_some();
        // In a saved theme every role is set by definition; the "Custom"
        // badge only marks unsaved overrides over a built-in palette.
        let show_badge = is_custom && !themed;
        let display_hex =
            override_hex.unwrap_or_else(|| format_hex(current_rgba, current_rgba.a < 0.999));
        let settings = self.settings.clone();
        let role_id = role as usize;

        h_flex()
            .px(space::s4())
            .py(space::s2())
            .gap(space::s3())
            .items_center()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space::s2())
                    .items_center()
                    .child(
                        div()
                            .text_size(text::base())
                            .text_color(color::text())
                            .child(role.label()),
                    )
                    .when(show_badge, |this| {
                        this.child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(radius::SM)
                                .bg(color::selected())
                                .text_size(px(10.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color::accent())
                                .child("Custom"),
                        )
                    }),
            )
            .when(is_custom, |this| {
                this.child(
                    icon_button(("role-reset", role_id), IconName::RotateCcw, "Reset color")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.update(cx, |store, cx| {
                                store.update_settings(cx, |s| {
                                    s.edit_color(role, None);
                                });
                            });
                            cx.notify();
                        })),
                )
            })
            .child(
                div()
                    .id(("role-pick", role_id))
                    .h(px(28.))
                    .pl(px(6.))
                    .pr(space::s2())
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(space::s2())
                    .rounded(radius::MD)
                    .border_1()
                    .border_color(color::border())
                    .bg(color::raised())
                    .clickable_row()
                    .on_click(move |_, window, cx| {
                        open_color_picker(window, cx, role, current_rgba, settings.clone());
                    })
                    .child(
                        div()
                            .size(px(16.))
                            .flex_shrink_0()
                            .rounded(radius::SM)
                            .border_1()
                            .border_color(color::text_tertiary())
                            .bg(current_rgba),
                    )
                    .child(
                        div()
                            .text_size(text::sm())
                            .text_color(color::text_secondary())
                            .child(display_hex),
                    ),
            )
    }
}
