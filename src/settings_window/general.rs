//! The General page: appearance, layout, editor and behaviour, and the
//! choices each offers.

use crate::ui::Button;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::{IndexPath, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Entity, Window, div};
use settings::{
    BackdropPref, ColorRole, Density, LineHeight, RailSide, Settings, SidebarGap, SidebarSide,
    TabClose, ThemePref,
};

use super::Category;
use super::SettingsWindow;
use super::controls::{Choices, Setting, group, position_of, row, stacked_row};
use crate::ui::InteractionExt as _;
use crate::ui::tokens::radius;
use crate::ui::{color, fonts, runtime, size, space, text};

/// Acrylic and Mica are what Windows has. Elsewhere Glass covers both a
/// compositor that blurs behind the window and, on Linux desktops without
/// one, a blurred copy of the wallpaper painted behind the cards.
const WINDOWS_BACKDROPS: Choices<BackdropPref> = &[
    ("Acrylic", BackdropPref::Acrylic),
    ("Mica", BackdropPref::Mica),
    ("Solid", BackdropPref::Solid),
];
const GLASS_BACKDROPS: Choices<BackdropPref> = &[
    ("Glass", BackdropPref::Acrylic),
    ("Solid", BackdropPref::Solid),
];

/// The material the Background material row shows as chosen: Mica is a
/// Windows material, so elsewhere it shows as Glass.
fn shown_backdrop(settings: &Settings) -> BackdropPref {
    match settings.backdrop {
        BackdropPref::Mica if cfg!(not(windows)) => BackdropPref::Acrylic,
        backdrop => backdrop,
    }
}

const SIDES: Choices<SidebarSide> = &[("Left", SidebarSide::Left), ("Right", SidebarSide::Right)];

const RAIL_SIDES: Choices<RailSide> = &[
    ("Left", RailSide::Left),
    ("Right", RailSide::Right),
    ("Match sidebar", RailSide::Match),
];

const DENSITIES: Choices<Density> = &[
    ("Compact", Density::Compact),
    ("Default", Density::Default),
    ("Roomy", Density::Roomy),
];

pub(super) const GAPS: Choices<SidebarGap> = &[
    ("None", SidebarGap::None),
    ("Small", SidebarGap::Small),
    ("Medium", SidebarGap::Medium),
    ("Large", SidebarGap::Large),
];

const TAB_CLOSE: Choices<TabClose> = &[
    ("On hover", TabClose::OnHover),
    ("Always", TabClose::Always),
];

const LINE_HEIGHTS: Choices<LineHeight> = &[
    ("Tight", LineHeight::Tight),
    ("Normal", LineHeight::Normal),
    ("Relaxed", LineHeight::Relaxed),
];

/// Identifies the General reset toast so it can be replaced or removed.
struct GeneralResetToast;

impl SettingsWindow {
    pub(super) fn general(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        vec![
            h_flex().w_full().justify_end().child(
                Button::new("reset-general")
                    .label("Reset all")
                    .ghost()
                    .small()
                    .tooltip("Reset every General setting to its defaults")
                    .on_click(cx.listener(|this, _, window, cx| this.reset_all(window, cx))),
            ),
            self.appearance_group(cx),
            self.usage_group(cx),
            self.privacy_group(cx),
            self.layout_group(cx),
            self.typography_group(cx),
            self.startup_group(cx),
            self.chats_group(cx),
        ]
    }

    fn appearance_group(&self, cx: &mut Context<Self>) -> Div {
        let current = self.current(cx);
        let defaults = Settings::default();
        let edited = current.edited_colors(runtime::mode());
        let theme = stacked_row(
            "Theme",
            "Dark, light, or match the system appearance.",
            h_flex()
                .w_full()
                .gap(space::s3())
                .children(Themes::ALL.map(|theme| self.theme_tile(theme, cx))),
            self.reset_button(
                "theme",
                current.theme != defaults.theme || current.active_theme.is_some(),
                |settings| {
                    settings.detach_theme();
                    settings.theme = Settings::default().theme;
                },
                cx,
            ),
        );
        let accent = row(
            "Accent color",
            "Selections, focus rings and the active rail mark.",
            self.with_reset(
                "accent",
                current.accent != defaults.accent || edited.accent.is_some(),
                self.swatches(cx),
                |settings| {
                    settings.accent = Settings::default().accent;
                    settings.edit_color(ColorRole::Accent, None, runtime::mode());
                },
                cx,
            ),
        );
        let colors = row(
            "Custom theme colors",
            "Fine-tune surfaces, text, borders and status colors.",
            self.with_reset(
                "custom-colors",
                !edited.is_empty(),
                self.customize_button(cx),
                |settings| settings.clear_custom_colors(runtime::mode()),
                cx,
            ),
        );
        let blur = crate::ui::window_effects::blur_available();
        let opacity = self.setting_row(
            &Setting {
                id: "opacity",
                title: "Window opacity",
                about: if cfg!(not(windows)) && !blur {
                    "How much of the wallpaper shows through the glass."
                } else {
                    "How much of the desktop shows through the glass."
                },
                get: |settings| settings.opacity,
                set: |settings, opacity| settings.opacity = opacity,
            },
            self.labeled_slider(&self.opacity, format!("{}%", current.opacity), cx),
            cx,
        );
        let choices = if cfg!(windows) {
            WINDOWS_BACKDROPS
        } else {
            GLASS_BACKDROPS
        };
        let about = if cfg!(windows) {
            "What the window is made of behind the cards."
        } else if blur {
            "Glass blurs what is behind the window. Solid keeps it opaque."
        } else {
            "Glass shows a blurred copy of your wallpaper behind the cards. \
             Solid keeps it opaque."
        };
        let backdrop = self.choice_row(
            Setting {
                id: "backdrop",
                title: "Background material",
                about,
                get: shown_backdrop,
                set: |settings, backdrop| settings.backdrop = backdrop,
            },
            choices,
            cx,
        );
        group("Appearance", vec![theme, accent, colors, opacity, backdrop])
    }

    /// Goes to the page the colors are edited on.
    fn customize_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("open-theme-editor")
            .h(size::control())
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
            }))
    }

    fn usage_group(&self, cx: &mut Context<Self>) -> Div {
        let invert = self.switch_row(
            Setting {
                id: "invert-usage",
                title: "Invert usage values",
                about: "Show what's left of each limit instead of what has been used.",
                get: |settings| settings.invert_usage,
                set: |settings, on| settings.invert_usage = on,
            },
            cx,
        );
        group("Usage", vec![invert])
    }

    fn privacy_group(&self, cx: &mut Context<Self>) -> Div {
        let setting = Setting {
            id: "hide-emails",
            title: "Hide email addresses",
            about: "Blur account emails in Settings until you click one to show it.",
            get: |settings| settings.hide_emails,
            set: |settings, on| settings.hide_emails = on,
        };
        let on = (setting.get)(self.settings.read(cx).settings());
        let settings = self.settings.clone();
        let control = crate::ui::switch(setting.id, on, "Hide email addresses").on_click(
            cx.listener(move |this, _, _, cx| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| settings.hide_emails = !on);
                });
                this.revealed_emails = [false; crate::chat::store::HarnessKind::ALL.len()];
                cx.notify();
            }),
        );
        let toggle = self.setting_row(&setting, control, cx);
        group("Privacy", vec![toggle])
    }

    fn layout_group(&self, cx: &mut Context<Self>) -> Div {
        let side = self.choice_row(
            Setting {
                id: "sidebar-side",
                title: "Sidebar position",
                about: "Which side of the window the sidebar panel sits on.",
                get: |settings| settings.sidebar_side,
                set: |settings, side| settings.sidebar_side = side,
            },
            SIDES,
            cx,
        );
        let rail = self.choice_row(
            Setting {
                id: "rail-side",
                title: "Icon rail position",
                about: "Which side of the window the strip of panel and app buttons sits on.",
                get: |settings| settings.rail_side,
                set: |settings, side| settings.rail_side = side,
            },
            RAIL_SIDES,
            cx,
        );
        let density = self.choice_row(
            Setting {
                id: "density",
                title: "Density",
                about: "Row heights and spacing across lists and tabs.",
                get: |settings| settings.density,
                set: |settings, density| settings.density = density,
            },
            DENSITIES,
            cx,
        );
        let gap = self.setting_row(
            &Setting {
                id: "card-gap",
                title: "Sidebar gap",
                about: "The space between the sidebar and the content.",
                get: |settings| settings.card_gap,
                set: |settings, gap| settings.card_gap = gap,
            },
            dropdown(&self.card_gap),
            cx,
        );
        let tab_close = self.choice_row(
            Setting {
                id: "tab-close",
                title: "Tab close button",
                about: "When a tab shows its close button.",
                get: |settings| settings.tab_close,
                set: |settings, when| settings.tab_close = when,
            },
            TAB_CLOSE,
            cx,
        );
        let status_bar = self.switch_row(
            Setting {
                id: "status-bar",
                title: "Status bar",
                about: "The strip along the bottom of the content.",
                get: |settings| settings.status_bar,
                set: |settings, on| settings.status_bar = on,
            },
            cx,
        );
        let motion = self.switch_row(
            Setting {
                id: "reduce-motion",
                title: "Reduce motion",
                about: "Animations become instant; loading pulses and spinners hold still.",
                get: |settings| settings.reduce_motion,
                set: |settings, on| settings.reduce_motion = on,
            },
            cx,
        );
        group(
            "Layout",
            vec![side, rail, density, gap, tab_close, status_bar, motion],
        )
    }

    fn typography_group(&self, cx: &mut Context<Self>) -> Div {
        let ui_font = self.setting_row(
            &Setting {
                id: "ui-font",
                title: "Interface font",
                about: "Menus, lists, tabs and labels.",
                get: |settings| settings.ui_font.clone(),
                set: |settings, font| settings.ui_font = font,
            },
            dropdown(&self.ui_font),
            cx,
        );
        let ui_font_size = self.font_size_row(
            Setting {
                id: "ui-font-size",
                title: "Interface font size",
                about: "In points.",
                get: |settings| settings.ui_font_size,
                set: |settings, size| settings.ui_font_size = size,
            },
            cx,
        );
        let code_font = self.setting_row(
            &Setting {
                id: "code-font",
                title: "Code font",
                about: "File tabs, diffs and blame.",
                get: |settings| settings.code_font.clone(),
                set: |settings, font| settings.code_font = font,
            },
            dropdown(&self.code_font),
            cx,
        );
        let code_font_size = self.font_size_row(
            Setting {
                id: "code-font-size",
                title: "Code font size",
                about: "In points.",
                get: |settings| settings.code_font_size,
                set: |settings, size| settings.code_font_size = size,
            },
            cx,
        );
        let line_height = self.choice_row(
            Setting {
                id: "line-height",
                title: "Line height",
                about: "Space between lines of code.",
                get: |settings| settings.line_height,
                set: |settings, height| settings.line_height = height,
            },
            LINE_HEIGHTS,
            cx,
        );
        let ligatures = self.switch_row(
            Setting {
                id: "ligatures",
                title: "Font ligatures",
                about: "Join character pairs such as => and != into one glyph.",
                get: |settings| settings.ligatures,
                set: |settings, on| settings.ligatures = on,
            },
            cx,
        );
        group(
            "Typography",
            vec![
                ui_font,
                ui_font_size,
                code_font,
                code_font_size,
                line_height,
                ligatures,
            ],
        )
    }

    fn startup_group(&self, cx: &mut Context<Self>) -> Div {
        let reopen = self.switch_row(
            Setting {
                id: "reopen-last",
                title: "Reopen the last project",
                about: "Start where you left off instead of asking for a project.",
                get: |settings| settings.reopen_last,
                set: |settings, on| settings.reopen_last = on,
            },
            cx,
        );
        let restore = self.switch_row(
            Setting {
                id: "restore-tabs",
                title: "Restore tabs and layout",
                about: "Bring back open tabs, splits and expanded folders.",
                get: |settings| settings.restore_tabs,
                set: |settings, on| settings.restore_tabs = on,
            },
            cx,
        );
        group("Startup", vec![reopen, restore])
    }

    /// A slider with its value written beside it.
    pub(super) fn labeled_slider(
        &self,
        slider: &Entity<SliderState>,
        value: String,
        cx: &App,
    ) -> Div {
        h_flex()
            .gap(space::s3())
            .items_center()
            .child(
                div()
                    .w(size::settings_slider())
                    .child(Slider::new(slider).bg(self.accent_color(cx))),
            )
            .child(
                div()
                    .w(size::stepper_value())
                    .flex_shrink_0()
                    .text_right()
                    .whitespace_nowrap()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(value),
            )
    }

    /// Brings the sliders and dropdowns that hold a value of their own back in
    /// step with the store, after a reset or an undo changed it.
    pub(super) fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current(cx);
        for (slider, value) in [
            (&self.opacity, f32::from(current.opacity)),
            (&self.sidebar_width, f32::from(current.sidebar_width)),
        ] {
            slider.update(cx, |slider, cx| slider.set_value(value, window, cx));
        }
        for (dropdown, choices, font) in [
            (
                &self.ui_font,
                fonts::ui_choices(&current.ui_font),
                &current.ui_font,
            ),
            (
                &self.code_font,
                fonts::code_choices(&current.code_font),
                &current.code_font,
            ),
        ] {
            let chosen = choices
                .iter()
                .position(|choice| choice.eq_ignore_ascii_case(font));
            dropdown.update(cx, |dropdown, cx| {
                dropdown.set_items(choices, window, cx);
                dropdown.set_selected_index(chosen.map(IndexPath::new), window, cx);
            });
        }
        let gap = position_of(GAPS, &current.card_gap);
        self.card_gap.update(cx, |dropdown, cx| {
            dropdown.set_selected_index(Some(IndexPath::new(gap)), window, cx);
        });
        cx.notify();
    }

    /// Writes `settings` over the current ones.
    fn apply_general_state(
        &mut self,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.update(cx, |store, cx| {
            store.update_settings(cx, |current| *current = settings);
        });
        self.revealed_emails = [false; crate::chat::store::HarnessKind::ALL.len()];
        self.sync_controls(window, cx);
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

/// A setting's dropdown.
fn dropdown(state: &Entity<SelectState<Vec<&'static str>>>) -> Div {
    div()
        .w(size::settings_field())
        .child(Select::new(state).small())
}

// The theme tiles read their choices from the same preference type the store
// keeps.
pub(super) struct Themes;

impl Themes {
    pub(super) const ALL: [ThemePref; 3] = [ThemePref::Dark, ThemePref::Light, ThemePref::System];
}
