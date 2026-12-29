//! The settings window: a small modal window centered over the workspace.
//! It wears the same backdrop as the main window, so the OS blurs the app
//! behind it and it reads as a frosted card floating over openAE. Categories
//! run down the left; the chosen one's page fills the right.
//!
//! Every page edits [`SettingsStore`] live; every change shows at once in
//! the workspace and is saved in the background. Only categories with real
//! settings are listed: General, Providers, Themes, Files, Source control,
//! Worktrees, GitHub, Terminal, Browser, Keybindings (read-only) and About.

pub use self::category::Category;
use crate::ui::Button;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::{Icon, IndexPath, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyWindowHandle, App, Bounds, Div, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, KeyDownEvent, Role, Stateful, Subscription, Window,
    WindowBounds, WindowControlArea, WindowKind, WindowOptions, div, ease_out_quint, point,
};

use crate::chat::store::HarnessKind;
use crate::github::account::{AccountChanged, GitHubAccount};
use crate::provider_store::ProviderStore;
use crate::provider_updates::ProviderUpdates;
use crate::settings_store::SettingsStore;
use crate::ui::tokens::radius;
use crate::ui::window_effects;
use crate::ui::{self, color, motion, size, space, text};

mod browser;
mod category;
mod controls;
mod default_chat;
mod files;
mod general;
mod github;
mod keybindings;
mod masked_email;
mod pages;
mod providers;
mod source_control;
mod terminal;
#[cfg(test)]
mod tests;
mod theme_editor;
mod themes;
mod updates;
mod worktrees;

/// A settings view to draw inside the workspace window, as a modal overlay.
pub fn embedded(
    settings: Entity<SettingsStore>,
    category: Category,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SettingsWindow> {
    let over = window.window_handle();
    let account = GitHubAccount::global(cx);
    let provider_store = ProviderStore::global(cx);
    let antigravity = settings.read(cx).settings().providers.get("antigravity");
    provider_store.update(cx, |store, cx| {
        store.set_options(
            crate::chat::store::HarnessKind::Antigravity,
            agent::HarnessOptions {
                disable_telemetry: antigravity.disable_telemetry,
                skip_permissions: antigravity.skip_permissions,
            },
        );
        store.refresh_antigravity_modes(cx);
    });
    cx.new(|cx| {
        let mut this = SettingsWindow::new(window, settings, account, provider_store, category, cx);
        this.embedded = true;
        this.over = Some(over);
        this
    })
}

/// Opens the settings window on `category` (e.g. Providers, from the usage
/// meter's empty state), centered over `parent`. Used by windows that cannot
/// host the overlay themselves (the Usage window).
pub fn open_at(parent: &Window, settings: Entity<SettingsStore>, category: Category, cx: &mut App) {
    // Bounds are read on the parent's display; off every display, the OS
    // picks a place instead.
    let display = parent.display(cx);
    let display_id = display.as_ref().map(|display| display.id());
    let over = parent.window_handle();
    let parent = parent.bounds();
    let mut extent = size::settings_window();
    // Never open larger than the display it lands on (small laptop screens).
    if let Some(display) = &display {
        let available = display.bounds().size;
        if extent.width > available.width - gpui_kit::px(32.) {
            extent.width = (available.width - gpui_kit::px(32.)).max(gpui_kit::px(720.));
        }
        if extent.height > available.height - gpui_kit::px(32.) {
            extent.height = (available.height - gpui_kit::px(32.)).max(gpui_kit::px(520.));
        }
    }
    let origin = parent.center() - point(extent.width / 2., extent.height / 2.);
    let options = crate::ui::window_identity::identify(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, extent))),
        window_min_size: Some(gpui_kit::size(gpui_kit::px(720.), gpui_kit::px(520.))),
        display_id,
        kind: WindowKind::Dialog,
        is_resizable: true,
        is_minimizable: false,
        window_background: crate::ui::theme::backdrop(),
        ..TitleBar::window_options()
    });
    let account = GitHubAccount::global(cx);
    let provider_store = ProviderStore::global(cx);
    let antigravity = settings.read(cx).settings().providers.get("antigravity");
    provider_store.update(cx, |store, cx| {
        store.set_options(
            crate::chat::store::HarnessKind::Antigravity,
            agent::HarnessOptions {
                disable_telemetry: antigravity.disable_telemetry,
                skip_permissions: antigravity.skip_permissions,
            },
        );
        store.refresh_antigravity_modes(cx);
    });
    gpui_kit::open_window(options, cx, move |window, cx| {
        // The OS open animation would show the window opaque until it ends;
        // the window fades its content in itself instead (see `render`). No
        // OS frame either: its shadow smudges the app on a light theme.
        crate::ui::window_effects::set_system_transitions(window, false);
        crate::ui::window_effects::keep_glass_active(window);
        crate::ui::window_effects::remove_frame_shadow(window);
        crate::ui::theme::shade_glass(window);
        window.set_window_title("Settings");
        cx.new(|cx| {
            let mut this =
                SettingsWindow::new(window, settings, account, provider_store, category, cx);
            this.over = Some(over);
            this
        })
    })
    .detach_and_log_err(cx);
}

/// Sent when the settings view closes, so the window hosting it as an
/// overlay can take it down and give focus back.
pub struct SettingsClosed;

impl EventEmitter<SettingsClosed> for SettingsWindow {}

pub struct SettingsWindow {
    /// Drawn inside the workspace window rather than in a window of its own.
    embedded: bool,
    focus: FocusHandle,
    category: Category,
    search: Entity<InputState>,
    /// The shared settings store every control edits.
    settings: Entity<SettingsStore>,
    /// The app-wide GitHub connection, including its keychain-backed token.
    account: Entity<GitHubAccount>,
    /// The app-wide provider accounts and live model catalogs.
    provider_store: Entity<ProviderStore>,
    /// The agents' versions, and newer ones.
    updates: Entity<ProviderUpdates>,
    /// Search fields for each provider's expandable model list, in
    /// `HarnessKind::ALL` order.
    provider_searches: Vec<Entity<InputState>>,
    /// Which provider cards have their model list expanded, in the same order.
    provider_models_open: [bool; HarnessKind::ALL.len()],
    /// Which provider cards show their raw catalog error, in the same order.
    provider_errors_open: [bool; HarnessKind::ALL.len()],
    /// Provider emails clicked open while emails are hidden, in the same
    /// order. Cleared when the privacy switch changes or General resets.
    revealed_emails: [bool; HarnessKind::ALL.len()],
    opacity: Entity<SliderState>,
    /// Bumped on every category or search change. It is part of the scroll
    /// area's element id, so a new id gets a fresh scroll handle at the top:
    /// the scroll bar is the wrapper's own keyed state, which can't otherwise
    /// be reached outside a frame.
    page_generation: usize,
    sidebar_width: Entity<SliderState>,
    ui_font: Entity<SelectState<Vec<&'static str>>>,
    code_font: Entity<SelectState<Vec<&'static str>>>,
    card_gap: Entity<SelectState<Vec<&'static str>>>,
    /// The default-model dropdown, and what it lists now.
    default_model: Entity<default_chat::DefaultModelPicker>,
    /// The shells on this machine, once they were looked for.
    shells: Vec<terminal::Shell>,
    /// The window these were opened over.
    over: Option<AnyWindowHandle>,
    /// All worktrees there are, once their page was opened.
    worktrees: Option<Entity<worktrees::WorktreesPage>>,
    /// Set once closing starts, so losing focus as it goes no longer dims
    /// the app window (see [`window_effects::mirror_activation_to_owner`]).
    closing: bool,
    _subscriptions: Vec<Subscription>,
}

impl SettingsWindow {
    fn new(
        window: &mut Window,
        settings: Entity<SettingsStore>,
        account: Entity<GitHubAccount>,
        provider_store: Entity<ProviderStore>,
        category: Category,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let shells = cx
            .background_executor()
            .spawn(async { terminal::installed_shells() });
        // The Browser page shows how far a download is.
        let browser = crate::browser::engine::browser(cx);
        cx.observe(&browser, |_, _, cx| cx.notify()).detach();
        cx.spawn(async move |this, cx| {
            let shells = shells.await;
            this.update(cx, |this, cx| {
                this.shells = shells;
                cx.notify();
            })
            .ok();
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        let current = settings.read(cx).settings().clone();
        let opacity = cx.new(|_| {
            SliderState::new()
                .min(f32::from(*settings::OPACITY_RANGE.start()))
                .max(f32::from(*settings::OPACITY_RANGE.end()))
                .step(1.)
                .default_value(f32::from(current.opacity))
        });
        let settings_for_slider = settings.clone();
        let opacity_changed = cx.subscribe(&opacity, move |_, _, event: &SliderEvent, cx| {
            let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
            let value = value.start();
            settings_for_slider.update(cx, |store, cx| {
                store.update_settings(cx, |s| s.opacity = value.round() as u8);
            });
            cx.notify();
        });
        let sidebar_width = cx.new(|_| {
            SliderState::new()
                .min(f32::from(*settings::SIDEBAR_WIDTH_RANGE.start()))
                .max(f32::from(*settings::SIDEBAR_WIDTH_RANGE.end()))
                .step(1.)
                .default_value(f32::from(current.sidebar_width))
        });
        let settings_for_width = settings.clone();
        let sidebar_width_changed =
            cx.subscribe(&sidebar_width, move |_, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                let value = value.start();
                settings_for_width.update(cx, |store, cx| {
                    store.update_settings(cx, |s| s.sidebar_width = value.round() as u16);
                });
                cx.notify();
            });
        // Only families that can be drawn: the bundled Inter and the ones
        // installed on this machine.
        let ui_fonts = crate::ui::fonts::ui_choices(&current.ui_font);
        let code_fonts = crate::ui::fonts::code_choices(&current.code_font);
        let ui_ix = ui_fonts.iter().position(|font| *font == current.ui_font);
        let code_ix = code_fonts
            .iter()
            .position(|font| *font == current.code_font);
        let ui_font =
            cx.new(|cx| SelectState::new(ui_fonts, ui_ix.map(IndexPath::new), window, cx));
        let code_font =
            cx.new(|cx| SelectState::new(code_fonts, code_ix.map(IndexPath::new), window, cx));
        let ui_font_changed = {
            let settings = settings.clone();
            cx.subscribe(
                &ui_font,
                move |_, _, event: &SelectEvent<Vec<&'static str>>, cx| {
                    if let SelectEvent::Confirm(Some(font)) = event {
                        let font = font.to_string();
                        settings.update(cx, |store, cx| {
                            store.update_settings(cx, |s| s.ui_font = font);
                        });
                    }
                },
            )
        };
        let code_font_changed = {
            let settings = settings.clone();
            cx.subscribe(
                &code_font,
                move |_, _, event: &SelectEvent<Vec<&'static str>>, cx| {
                    if let SelectEvent::Confirm(Some(font)) = event {
                        let font = font.to_string();
                        settings.update(cx, |store, cx| {
                            store.update_settings(cx, |s| s.code_font = font);
                        });
                    }
                },
            )
        };
        let card_gap_choices: Vec<_> = general::GAPS.iter().map(|(name, _)| *name).collect();
        let card_gap_ix = controls::position_of(general::GAPS, &current.card_gap);
        let card_gap = cx.new(|cx| {
            SelectState::new(
                card_gap_choices,
                Some(IndexPath::new(card_gap_ix)),
                window,
                cx,
            )
        });
        let card_gap_changed = {
            let settings = settings.clone();
            cx.subscribe(
                &card_gap,
                move |_, _, event: &SelectEvent<Vec<&'static str>>, cx| {
                    if let SelectEvent::Confirm(Some(label)) = event {
                        let Some((_, gap)) = general::GAPS.iter().find(|(name, _)| name == label)
                        else {
                            return;
                        };
                        settings.update(cx, |store, cx| {
                            store.update_settings(cx, |s| s.card_gap = *gap);
                        });
                    }
                },
            )
        };
        let default_model = cx.new(|cx| {
            default_chat::DefaultModelPicker::new(
                settings.clone(),
                provider_store.clone(),
                window,
                cx,
            )
        });
        // This window's own backdrop too: opened on Solid it would stay
        // opaque under Acrylic or Mica.
        let settings_changed = cx.observe_in(&settings, window, |_, settings, window, cx| {
            let current = settings.read(cx).settings().clone();
            crate::ui::theme::apply_live(&current, window, cx);
            cx.notify();
        });
        let account_changed = cx.subscribe(&account, |_, _, _: &AccountChanged, cx| cx.notify());
        let provider_searches: Vec<_> = HarnessKind::ALL
            .iter()
            .map(|kind| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(format!("Search {} models", kind.label()))
                })
            })
            .collect();
        let provider_searches_changed: Vec<_> = provider_searches
            .iter()
            .map(|search| {
                cx.subscribe(search, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
            })
            .collect();
        let updates = ProviderUpdates::shared(&settings, cx);
        updates.update(cx, |updates, cx| updates.reread(cx));
        let updates_changed = cx.observe(&updates, |_, _, cx| cx.notify());
        let provider_store_changed = cx.observe(&provider_store, |_, _, cx| cx.notify());
        // "Search settings" filters the nav and the pages' rows. When the
        // current page has nothing that matches, move to the first that does.
        let search_changed = cx.subscribe_in(
            &search,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let query = this.search_query(cx);
                this.restart_page_scroll();
                if !query.is_empty()
                    && this.category != Category::Keybindings
                    && !this.category.matches(&query)
                    && let Some(first) = Category::ALL
                        .into_iter()
                        .find(|category| category.matches(&query))
                {
                    this.choose_category(first, window, cx);
                } else {
                    cx.notify();
                }
            },
        );
        // The app window stays on glass while this window has focus.
        let activation = cx.observe_window_activation(window, |this, window, _| {
            if !this.closing {
                window_effects::mirror_activation_to_owner(window, window.is_window_active());
            }
        });
        let appearance_changed = {
            let weak = cx.entity().downgrade();
            window.observe_window_appearance(move |window, cx| {
                weak.update(cx, |this, cx| {
                    let settings = this.settings.read(cx).settings().clone();
                    crate::ui::theme::apply_live(&settings, window, cx);
                    cx.notify();
                })
                .ok();
            })
        };
        let mut this = Self {
            embedded: false,
            focus,
            category,
            search,
            settings,
            account,
            provider_store,
            updates,
            provider_searches,
            provider_models_open: [false; HarnessKind::ALL.len()],
            provider_errors_open: [false; HarnessKind::ALL.len()],
            revealed_emails: [false; HarnessKind::ALL.len()],
            opacity,
            page_generation: 0,
            sidebar_width,
            ui_font,
            code_font,
            card_gap,
            default_model,
            shells: Vec::new(),
            over: None,
            worktrees: None,
            closing: false,
            _subscriptions: {
                let mut subscriptions = vec![
                    opacity_changed,
                    sidebar_width_changed,
                    ui_font_changed,
                    code_font_changed,
                    card_gap_changed,
                    settings_changed,
                    account_changed,
                    provider_store_changed,
                    updates_changed,
                    appearance_changed,
                    activation,
                    search_changed,
                ];
                subscriptions.extend(provider_searches_changed);
                subscriptions
            },
        };
        if category == Category::General {
            this.load_models(cx);
        }
        this
    }

    /// Gives the settings page a new scroll area, which starts at its top.
    fn restart_page_scroll(&mut self) {
        self.page_generation = self.page_generation.wrapping_add(1);
    }

    /// Closes the window, with the OS fade-out back on so it doesn't just
    /// vanish. An embedded settings view tells its host instead.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closing = true;
        if self.embedded {
            cx.emit(SettingsClosed);
            cx.notify();
            return;
        }
        window_effects::set_system_transitions(window, true);
        window.remove_window();
    }

    /// The "Search settings" query, lower-cased.
    fn search_query(&self, cx: &App) -> String {
        self.search.read(cx).value().to_lowercase()
    }

    /// The settings as they are now.
    fn current(&self, cx: &App) -> settings::Settings {
        self.settings.read(cx).settings().clone()
    }

    // The window's two columns ------------------------------------------------

    fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search_query(cx);
        v_flex()
            .w(size::settings_nav())
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(color::separator())
            .child(
                h_flex()
                    .h(size::settings_header())
                    .flex_shrink_0()
                    .px(space::s4())
                    .items_center()
                    .when(!self.embedded, |header| {
                        header.window_control_area(WindowControlArea::Drag)
                    })
                    .text_size(text::lg())
                    .font_weight(FontWeight::MEDIUM)
                    .child("Settings"),
            )
            .child(div().px(space::s3()).pb(space::s3()).child(ui::field_with(
                &self.search,
                cx,
                |input| {
                    input.prefix(
                        Icon::new(IconName::Search)
                            .size(size::icon_sm())
                            .text_color(color::text_tertiary()),
                    )
                },
            )))
            .child(
                v_flex().px(space::s2()).gap(size::row_gap()).children(
                    Category::ALL
                        .into_iter()
                        .filter(|category| {
                            query.is_empty()
                                || (*category == Category::Keybindings
                                    && *category == self.category)
                                || category.matches(&query)
                        })
                        .map(|category| self.nav_item(category, cx)),
                ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .px(space::s4())
                    .pb(space::s4())
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(concat!("openAE ", env!("CARGO_PKG_VERSION"))),
            )
    }

    fn nav_item(&self, category: Category, cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = self.category == category;
        h_flex()
            .id(category.element_id())
            .role(Role::Tab)
            .aria_label(category.label())
            .aria_selected(selected)
            .tab_index(if selected { 0 } else { -1 })
            .h(size::settings_nav_item())
            .px(space::s2())
            .gap(space::s2())
            .items_center()
            .rounded(radius::MD)
            .text_size(text::base())
            .cursor_pointer()
            .active(|item| item.bg(color::pressed()))
            .map(|item| {
                if selected {
                    item.bg(color::selected()).text_color(color::text())
                } else {
                    item.text_color(color::text_secondary())
                        .hover(|item| item.bg(color::hover()).text_color(color::text()))
                }
            })
            .on_click(
                cx.listener(move |this, _, window, cx| this.choose_category(category, window, cx)),
            )
            .child(
                Icon::new(category.icon())
                    .size(size::icon())
                    .text_color(if selected {
                        color::text()
                    } else {
                        color::text_tertiary()
                    }),
            )
            .child(category.label())
    }

    /// Shows `category`: starts its page at the top and does what the page
    /// needs before it can draw.
    fn choose_category(&mut self, category: Category, window: &mut Window, cx: &mut Context<Self>) {
        if self.category != category {
            self.category = category;
            self.restart_page_scroll();
            match category {
                Category::General => self.load_models(cx),
                Category::Providers => self
                    .provider_store
                    .update(cx, |store, cx| store.ensure_loaded(cx)),
                Category::Worktrees => self.load_worktrees(window, cx),
                _ => {}
            }
        }
        cx.notify();
    }

    fn page(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let category = self.category;
        let query = self.search_query(cx);
        controls::set_search_query(&query);
        // What is read lies on the card's color, as in the app; the list of
        // pages beside it on the window's.
        v_flex()
            .bg(color::card())
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .h(size::settings_header())
                    .flex_shrink_0()
                    .pl(space::s8())
                    .pr(space::s3())
                    .items_center()
                    .child(
                        h_flex()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .when(!self.embedded, |header| {
                                header.window_control_area(WindowControlArea::Drag)
                            })
                            .text_size(text::lg())
                            .font_weight(FontWeight::MEDIUM)
                            .child(category.label()),
                    )
                    .child(
                        Button::new("settings-close")
                            .icon(IconName::Close)
                            .ghost()
                            .small()
                            .tooltip("Close (Esc)")
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("settings-page")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .id(("settings-page-scroll", self.page_generation))
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(size::settings_page())
                            .px(space::s8())
                            .pb(space::s8())
                            .gap(space::s6())
                            .child(
                                div()
                                    .text_size(text::sm())
                                    .text_color(color::text_tertiary())
                                    .child(category.summary()),
                            )
                            .map(|column| match category {
                                Category::General => column.children(self.general(window, cx)),
                                Category::Providers => column.children(self.providers_page(cx)),
                                Category::Themes => column.children(self.theme_editor(window, cx)),
                                Category::Files => column.children(self.files_page(window, cx)),
                                Category::SourceControl => {
                                    column.children(self.source_control_page(window, cx))
                                }
                                Category::Worktrees => {
                                    column.children(self.worktrees_page(window, cx))
                                }
                                Category::GitHub => column.child(self.github(cx)),
                                Category::Terminal => {
                                    column.children(self.terminal_page(window, cx))
                                }
                                Category::Browser => column.children(self.browser_page(window, cx)),
                                Category::Keybindings => {
                                    column.children(self.keybindings_page(&query))
                                }
                                Category::About => column.child(self.about_page(cx)),
                            })
                            .when(
                                !query.is_empty()
                                    && category == Category::General
                                    && !controls::any_row_visible(),
                                |column| {
                                    column.child(
                                        div()
                                            .text_size(text::sm())
                                            .text_color(color::text_tertiary())
                                            .child(format!(
                                                "No General settings match \u{201c}{query}\u{201d}."
                                            )),
                                    )
                                },
                            ),
                    ),
            )
    }

    // The General page ----------------------------------------------------------

    // Controls ----------------------------------------------------------------
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                }
            }))
            .text_color(color::text())
            .text_size(text::base())
            .bg(if self.embedded {
                color::window_opaque()
            } else {
                color::settings_veil()
            })
            .child(self.nav(cx))
            .child(self.page(window, cx))
            // Runs once, as the window opens over its frosted backdrop.
            .with_animation(
                "settings-open",
                Animation::new(motion::window_open()).with_easing(ease_out_quint()),
                |root, delta| root.opacity(delta),
            )
    }
}
