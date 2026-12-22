//! The General page: appearance, layout, editor and behaviour, and the
//! choices each offers.

use crate::ui::Button;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::slider::Slider;
use gpui_kit::component::{IndexPath, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Div, Entity, Window, div};
use settings::{
    BackdropPref, ColorRole, DEFAULT_CODE_FONT, DEFAULT_UI_FONT, Density, LineHeight, Settings,
    SidebarGap, SidebarSide, TabClose, ThemePref,
};

use super::Category;
use super::SettingsWindow;
use super::controls::{group, row, stacked_row};
use crate::ui::InteractionExt as _;
use crate::ui::tokens::radius;
use crate::ui::{color, size, space, text};

const BACKDROPS: &[&str] = &["Acrylic", "Mica", "Solid"];

const SIDES: &[&str] = &["Left", "Right"];

const DENSITIES: &[&str] = &["Compact", "Default", "Roomy"];

pub(super) const GAPS: &[&str] = &["None", "Small", "Medium", "Large"];

/// Identifies the General reset toast so it can be replaced or removed.
struct GeneralResetToast;

const TAB_CLOSE: &[&str] = &["On hover", "Always"];

const LINE_HEIGHTS: &[&str] = &["Tight", "Normal", "Relaxed"];

/// Font sizes the steppers allow, in points.
pub(super) const FONT_SIZES: std::ops::RangeInclusive<u8> =
    *settings::FONT_SIZE_RANGE.start()..=*settings::FONT_SIZE_RANGE.end();

fn backdrop_from_ix(ix: usize) -> BackdropPref {
    match ix {
        0 => BackdropPref::Acrylic,
        1 => BackdropPref::Mica,
        _ => BackdropPref::Solid,
    }
}

fn side_from_ix(ix: usize) -> SidebarSide {
    match ix {
        0 => SidebarSide::Left,
        _ => SidebarSide::Right,
    }
}

fn density_from_ix(ix: usize) -> Density {
    match ix {
        0 => Density::Compact,
        1 => Density::Default,
        _ => Density::Roomy,
    }
}

fn tab_close_from_ix(ix: usize) -> TabClose {
    match ix {
        0 => TabClose::OnHover,
        _ => TabClose::Always,
    }
}

pub(super) fn gap_from_ix(ix: usize) -> SidebarGap {
    match ix {
        0 => SidebarGap::None,
        1 => SidebarGap::Small,
        2 => SidebarGap::Medium,
        _ => SidebarGap::Large,
    }
}

fn line_height_from_ix(ix: usize) -> LineHeight {
    match ix {
        0 => LineHeight::Tight,
        1 => LineHeight::Normal,
        _ => LineHeight::Relaxed,
    }
}

fn backdrop_ix(backdrop: BackdropPref) -> usize {
    match backdrop {
        BackdropPref::Acrylic => 0,
        BackdropPref::Mica => 1,
        BackdropPref::Solid => 2,
    }
}

fn side_ix(side: SidebarSide) -> usize {
    match side {
        SidebarSide::Left => 0,
        SidebarSide::Right => 1,
    }
}

fn density_ix(density: Density) -> usize {
    match density {
        Density::Compact => 0,
        Density::Default => 1,
        Density::Roomy => 2,
    }
}

fn tab_close_ix(tab_close: TabClose) -> usize {
    match tab_close {
        TabClose::OnHover => 0,
        TabClose::Always => 1,
    }
}

pub(super) fn gap_ix(gap: SidebarGap) -> usize {
    match gap {
        SidebarGap::None => 0,
        SidebarGap::Small => 1,
        SidebarGap::Medium => 2,
        SidebarGap::Large => 3,
    }
}

fn line_height_ix(line_height: LineHeight) -> usize {
    match line_height {
        LineHeight::Tight => 0,
        LineHeight::Normal => 1,
        LineHeight::Relaxed => 2,
    }
}

impl SettingsWindow {
    pub(super) fn general(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let current = self.current(cx);
        let defaults = Settings::default();
        let accent = self.accent_color(cx);
        let opacity_value = if (self.opacity_value - f32::from(current.opacity)).abs() < 0.5 {
            self.opacity_value
        } else {
            f32::from(current.opacity)
        };
        let opacity = h_flex()
            .gap(space::s3())
            .items_center()
            .child(
                div()
                    .w(size::settings_slider())
                    .child(Slider::new(&self.opacity).bg(accent)),
            )
            .child(
                div()
                    .w(size::stepper_value())
                    .flex_shrink_0()
                    .text_right()
                    .whitespace_nowrap()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(format!("{:.0}%", f32::from(current.opacity))),
            );
        let backdrop = current.backdrop;
        let sidebar_side = current.sidebar_side;
        let density = current.density;
        let tab_close = current.tab_close;
        let line_height = current.line_height;
        let status_bar = current.status_bar;
        let reduce_motion = current.reduce_motion;
        let ligatures = current.ligatures;
        let reopen_last = current.reopen_last;
        let restore_tabs = current.restore_tabs;
        let invert_usage = current.invert_usage;
        let ui_font_size = current.ui_font_size;
        let code_font_size = current.code_font_size;
        let card_gap = current.card_gap;
        let _ = opacity_value;
        vec![
            h_flex().w_full().justify_end().child(
                Button::new("reset-general")
                    .label("Reset all")
                    .ghost()
                    .small()
                    .tooltip("Reset every General setting to its defaults")
                    .on_click(cx.listener(|this, _, window, cx| this.reset_all(window, cx))),
            ),
            group(
                "Appearance",
                vec![
                    stacked_row(
                        "Theme",
                        "Dark, light, or match the system appearance.",
                        h_flex()
                            .w_full()
                            .gap(space::s3())
                            .children(Themes::ALL.map(|theme| self.theme_tile(theme, cx))),
                        self.store_reset(
                            "reset-theme",
                            current.theme != defaults.theme || current.active_theme.is_some(),
                            |settings: &mut Settings| {
                                settings.detach_theme();
                                settings.theme = Settings::default().theme;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Accent color",
                        "Selections, focus rings and the active rail mark.",
                        self.with_reset(
                            "reset-accent",
                            current.accent != defaults.accent
                                || current.custom_colors.accent.is_some(),
                            self.swatches(cx),
                            |settings: &mut Settings| {
                                settings.accent = Settings::default().accent;
                                settings.edit_color(ColorRole::Accent, None);
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Custom theme colors",
                        "Fine-tune surfaces, text, borders and status colors.",
                        self.with_reset(
                            "reset-custom-colors",
                            !current.custom_colors.is_empty(),
                            div()
                                .id("open-theme-editor")
                                .h(gpui_kit::px(28.))
                                .px(space::s3())
                                .flex()
                                .items_center()
                                .rounded(radius::MD)
                                .border_1()
                                .border_color(color::border())
                                .bg(color::raised())
                                .text_size(text::xs())
                                .text_color(color::text())
                                .clickable_row()
                                .child("Customize colors…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.category = Category::Themes;
                                    cx.notify();
                                })),
                            |settings: &mut Settings| {
                                settings.clear_custom_colors();
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Window opacity",
                        "How much of the desktop shows through the glass.",
                        self.with_reset_listener(
                            "reset-opacity",
                            current.opacity != defaults.opacity,
                            opacity,
                            cx.listener(|this, _, window, cx| {
                                this.settings.update(cx, |store, cx| {
                                    store.update_settings(cx, |settings| {
                                        settings.opacity = Settings::default().opacity;
                                    });
                                });
                                let opacity = f32::from(Settings::default().opacity);
                                this.opacity_value = opacity;
                                this.opacity.update(cx, |slider, cx| {
                                    slider.set_value(opacity, window, cx);
                                });
                                cx.notify();
                            }),
                        ),
                    ),
                    row(
                        "Background material",
                        "What the window is made of behind the cards.",
                        self.with_reset(
                            "reset-backdrop",
                            backdrop != defaults.backdrop,
                            self.segmented(
                                "backdrop",
                                BACKDROPS,
                                backdrop_ix(backdrop),
                                |settings: &mut Settings, ix| {
                                    settings.backdrop = backdrop_from_ix(ix);
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.backdrop = Settings::default().backdrop;
                            },
                            cx,
                        ),
                    ),
                ],
            ),
            group(
                "Usage",
                vec![row(
                    "Invert usage values",
                    "Show what's left of each limit instead of what has been used.",
                    self.with_reset(
                        "reset-invert-usage",
                        invert_usage != defaults.invert_usage,
                        self.switch(
                            "invert-usage",
                            invert_usage,
                            |settings: &mut Settings, on| settings.invert_usage = on,
                            cx,
                        ),
                        |settings: &mut Settings| {
                            settings.invert_usage = Settings::default().invert_usage;
                        },
                        cx,
                    ),
                )],
            ),
            group(
                "Layout",
                vec![
                    row(
                        "Sidebar position",
                        "Which side of the window the icon rail and its panels sit on.",
                        self.with_reset(
                            "reset-sidebar-side",
                            sidebar_side != defaults.sidebar_side,
                            self.segmented(
                                "sidebar-side",
                                SIDES,
                                side_ix(sidebar_side),
                                |settings: &mut Settings, ix| {
                                    settings.sidebar_side = side_from_ix(ix);
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.sidebar_side = Settings::default().sidebar_side;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Density",
                        "Row heights and spacing across lists and tabs.",
                        self.with_reset(
                            "reset-density",
                            density != defaults.density,
                            self.segmented(
                                "density",
                                DENSITIES,
                                density_ix(density),
                                |settings: &mut Settings, ix| {
                                    settings.density = density_from_ix(ix);
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.density = Settings::default().density;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Sidebar gap",
                        "The space between the sidebar and the content.",
                        self.with_reset_listener(
                            "reset-card-gap",
                            card_gap != defaults.card_gap,
                            div()
                                .w(size::settings_field())
                                .child(Select::new(&self.card_gap).small()),
                            cx.listener(|this, _, window, cx| {
                                this.settings.update(cx, |store, cx| {
                                    store.update_settings(cx, |settings| {
                                        settings.card_gap = Settings::default().card_gap;
                                    });
                                });
                                Self::sync_select_index(
                                    &this.card_gap,
                                    gap_ix(Settings::default().card_gap),
                                    window,
                                    cx,
                                );
                                cx.notify();
                            }),
                        ),
                    ),
                    row(
                        "Tab close button",
                        "When a tab shows its close button.",
                        self.with_reset(
                            "reset-tab-close",
                            tab_close != defaults.tab_close,
                            self.segmented(
                                "tab-close",
                                TAB_CLOSE,
                                tab_close_ix(tab_close),
                                |settings: &mut Settings, ix| {
                                    settings.tab_close = tab_close_from_ix(ix);
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.tab_close = Settings::default().tab_close;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Status bar",
                        "The strip along the bottom of the content.",
                        self.with_reset(
                            "reset-status-bar",
                            status_bar != defaults.status_bar,
                            self.switch(
                                "status-bar",
                                status_bar,
                                |settings: &mut Settings, on| settings.status_bar = on,
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.status_bar = Settings::default().status_bar;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Reduce motion",
                        "Animations become instant; loading pulses and spinners hold still.",
                        self.with_reset(
                            "reset-reduce-motion",
                            reduce_motion != defaults.reduce_motion,
                            self.switch(
                                "reduce-motion",
                                reduce_motion,
                                |settings: &mut Settings, on| settings.reduce_motion = on,
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.reduce_motion = Settings::default().reduce_motion;
                            },
                            cx,
                        ),
                    ),
                ],
            ),
            group(
                "Typography",
                vec![
                    row(
                        "Interface font",
                        "Menus, lists, tabs and labels.",
                        self.with_reset_listener(
                            "reset-ui-font",
                            current.ui_font != defaults.ui_font,
                            div()
                                .w(size::settings_field())
                                .child(Select::new(&self.ui_font).small()),
                            cx.listener(|this, _, window, cx| {
                                let before = this.current(cx).ui_font;
                                this.settings.update(cx, |store, cx| {
                                    store.update_settings(cx, |settings| {
                                        settings.ui_font = Settings::default().ui_font.clone();
                                    });
                                });
                                Self::sync_font_select(
                                    &this.ui_font,
                                    crate::ui::fonts::ui_choices(&before),
                                    DEFAULT_UI_FONT,
                                    window,
                                    cx,
                                );
                                cx.notify();
                            }),
                        ),
                    ),
                    row(
                        "Interface font size",
                        "In points.",
                        self.with_reset(
                            "reset-ui-font-size",
                            ui_font_size != defaults.ui_font_size,
                            self.stepper(
                                "ui-font-size",
                                ui_font_size,
                                FONT_SIZES,
                                " pt",
                                |settings: &mut Settings, value| settings.ui_font_size = value,
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.ui_font_size = Settings::default().ui_font_size;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Code font",
                        "File tabs, diffs and blame.",
                        self.with_reset_listener(
                            "reset-code-font",
                            current.code_font != defaults.code_font,
                            div()
                                .w(size::settings_field())
                                .child(Select::new(&self.code_font).small()),
                            cx.listener(|this, _, window, cx| {
                                let before = this.current(cx).code_font;
                                this.settings.update(cx, |store, cx| {
                                    store.update_settings(cx, |settings| {
                                        settings.code_font = Settings::default().code_font.clone();
                                    });
                                });
                                Self::sync_font_select(
                                    &this.code_font,
                                    crate::ui::fonts::code_choices(&before),
                                    DEFAULT_CODE_FONT,
                                    window,
                                    cx,
                                );
                                cx.notify();
                            }),
                        ),
                    ),
                    row(
                        "Code font size",
                        "In points.",
                        self.with_reset(
                            "reset-code-font-size",
                            code_font_size != defaults.code_font_size,
                            self.stepper(
                                "code-font-size",
                                code_font_size,
                                FONT_SIZES,
                                " pt",
                                |settings: &mut Settings, value| settings.code_font_size = value,
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.code_font_size = Settings::default().code_font_size;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Line height",
                        "Space between lines of code.",
                        self.with_reset(
                            "reset-line-height",
                            line_height != defaults.line_height,
                            self.segmented(
                                "line-height",
                                LINE_HEIGHTS,
                                line_height_ix(line_height),
                                |settings: &mut Settings, ix| {
                                    settings.line_height = line_height_from_ix(ix);
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.line_height = Settings::default().line_height;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Font ligatures",
                        "Join character pairs such as => and != into one glyph.",
                        self.with_reset(
                            "reset-ligatures",
                            ligatures != defaults.ligatures,
                            self.switch(
                                "ligatures",
                                ligatures,
                                |settings: &mut Settings, on| settings.ligatures = on,
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.ligatures = Settings::default().ligatures;
                            },
                            cx,
                        ),
                    ),
                ],
            ),
            group(
                "Startup",
                vec![
                    row(
                        "Reopen the last project",
                        "Start where you left off instead of asking for a project.",
                        self.with_reset(
                            "reset-reopen-last",
                            reopen_last != defaults.reopen_last,
                            self.switch(
                                "reopen-last",
                                reopen_last,
                                |settings: &mut Settings, on| settings.reopen_last = on,
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.reopen_last = Settings::default().reopen_last;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Restore tabs and layout",
                        "Bring back open tabs, splits and expanded folders.",
                        self.with_reset(
                            "reset-restore-tabs",
                            restore_tabs != defaults.restore_tabs,
                            self.switch(
                                "restore-tabs",
                                restore_tabs,
                                |settings: &mut Settings, on| settings.restore_tabs = on,
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.restore_tabs = Settings::default().restore_tabs;
                            },
                            cx,
                        ),
                    ),
                ],
            ),
            self.chats_group(cx),
        ]
    }

    /// Points a dropdown at the choice matching `font`, after a reset or undo
    /// changed the store outside the dropdown.
    fn sync_font_select(
        select: &Entity<SelectState<Vec<&'static str>>>,
        choices: Vec<&'static str>,
        font: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ix = choices
            .iter()
            .position(|choice| choice.eq_ignore_ascii_case(font));
        select.update(cx, |select, cx| {
            select.set_selected_index(ix.map(IndexPath::new), window, cx);
        });
    }

    /// Points a dropdown at the choice at `ix`.
    pub(super) fn sync_select_index(
        select: &Entity<SelectState<Vec<&'static str>>>,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        select.update(cx, |select, cx| {
            select.set_selected_index(Some(IndexPath::new(ix)), window, cx);
        });
    }

    /// Writes `settings`, then brings the slider and dropdowns that mirror
    /// the store back in step.
    fn apply_general_state(
        &mut self,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.update(cx, |store, cx| {
            store.update_settings(cx, |current| *current = settings);
        });
        let current = self.current(cx);
        let opacity = f32::from(current.opacity);
        self.opacity_value = opacity;
        self.opacity.update(cx, |slider, cx| {
            slider.set_value(opacity, window, cx);
        });
        Self::sync_font_select(
            &self.ui_font,
            crate::ui::fonts::ui_choices(&current.ui_font),
            &current.ui_font,
            window,
            cx,
        );
        Self::sync_font_select(
            &self.code_font,
            crate::ui::fonts::code_choices(&current.code_font),
            &current.code_font,
            window,
            cx,
        );
        Self::sync_select_index(&self.card_gap, gap_ix(current.card_gap), window, cx);
        let width = f32::from(current.sidebar_width);
        self.sidebar_width_value = width;
        self.sidebar_width_slider
            .update(cx, |slider, cx| slider.set_value(width, window, cx));
        cx.notify();
    }

    /// Resets every General-page option to its defaults and offers an Undo
    /// toast that restores what was there before. Settings off this page are
    /// left alone.
    pub(super) fn reset_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.current(cx);
        // Resetting General must not delete the user's saved themes (or
        // detach them silently — they stay saved either way); only the
        // working appearance returns to the defaults.
        let defaults = Settings {
            themes: before.themes.clone(),
            // Set on the About page.
            show_design_system: before.show_design_system,
            // Set on the Terminal page.
            terminal_shell: before.terminal_shell.clone(),
            terminal_icon_font: before.terminal_icon_font.clone(),
            terminal_scrollback: before.terminal_scrollback,
            agents_use_terminals: before.agents_use_terminals,
            // Set on the Browser page.
            agents_use_browser: before.agents_use_browser,
            ..Settings::default()
        };
        self.apply_general_state(defaults, window, cx);

        let weak = cx.entity().downgrade();
        let note = Notification::success("General settings reset to defaults.")
            .id::<GeneralResetToast>()
            .placement(gpui_kit::Anchor::BottomCenter)
            .action(move |_, _window, _cx| {
                let weak = weak.clone();
                let before = before.clone();
                gpui_kit::component::button::Button::new("reset-general-undo")
                    .label("Undo")
                    .ghost()
                    .small()
                    .on_click(move |_, window, cx| {
                        weak.update(cx, |this, cx| {
                            this.apply_general_state(before.clone(), window, cx);
                        })
                        .ok();
                        window.remove_notification::<GeneralResetToast>(cx);
                    })
            })
            .autohide(true);
        window.push_notification(note, cx);
    }
}

// The theme tiles read their choices from the same preference type the store
// keeps.
pub(super) struct Themes;

impl Themes {
    pub(super) const ALL: [ThemePref; 3] = [ThemePref::Dark, ThemePref::Light, ThemePref::System];
}
