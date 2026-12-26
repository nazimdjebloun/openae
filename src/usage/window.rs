//! The usage window: each provider's limits as a group of rows, with every
//! meter on the same column so the limits compare at a glance. A meter stays
//! in the accent color until its limit runs low.
//!
//! Readings come from the headless `agent-usage` crate on a background
//! thread. Only providers whose usage access is turned on in Settings >
//! Providers are ever read; turning a provider off drops its group and makes
//! any answer still in flight get ignored.

use std::time::{Duration, SystemTime};

use crate::ui::Button;
use agent_usage::{LimitWindow, Provider};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, AnyWindowHandle, App, Bounds, Context, Div, Entity,
    FocusHandle, Focusable, FontWeight, Global, HighlightStyle, KeyDownEvent, Pixels, Rgba, Role,
    StyledText, Subscription, Window, WindowBounds, WindowControlArea, WindowKind, WindowOptions,
    div, ease_out_quint, px, relative,
};

use crate::chat::ui::brand::Harness;
use crate::settings_store::SettingsStore;
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::tokens;
use crate::ui::{self, color, motion, radius, size, skeleton, space, text, tight};

/// How often the reset countdowns and the "Updated" note are redrawn.
const CLOCK_TICK: Duration = Duration::from_secs(30);
/// A limit this full is running low, and this full is nearly gone.
const LOW_PERCENT: f32 = 75.;
const CRITICAL_PERCENT: f32 = 90.;

/// The window already on screen, brought forward instead of opening another.
struct OpenUsageWindow(AnyWindowHandle);

impl Global for OpenUsageWindow {}

/// Opens the usage window, centered over `parent`, or brings the open one to
/// the front.
pub fn open(parent: &Window, settings: Entity<SettingsStore>, cx: &mut App) {
    if let Some(handle) = cx.try_global::<OpenUsageWindow>().map(|open| open.0)
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let display_id = parent.display(cx).map(|display| display.id());
    let parent_bounds = parent.bounds();
    let mut extent = size::usage_window();
    let prefs = &settings.read(cx).settings().providers;
    extent.height = opening_height(
        Provider::ALL
            .into_iter()
            .filter(|provider| prefs.usage_allowed(provider.id())),
    )
    .min(extent.height);
    let origin = parent_bounds.center() - gpui_kit::point(extent.width / 2., extent.height / 2.);
    let options = crate::ui::window_identity::identify(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, extent))),
        display_id,
        kind: WindowKind::Normal,
        is_resizable: true,
        is_minimizable: true,
        window_min_size: Some(tokens::usage::WINDOW_LEAST),
        window_background: crate::ui::theme::backdrop(),
        ..ui::window_buttons::in_header()
    });
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("Usage");
        crate::ui::theme::shade_glass(window);
        cx.set_global(OpenUsageWindow(window.window_handle()));
        cx.new(|cx| UsageWindow::new(window, settings, cx))
    })
    .detach_and_log_err(cx);
}

/// A height that fits `providers` without scrolling, so the window opens
/// snug around them.
fn opening_height(providers: impl Iterator<Item = Provider>) -> Pixels {
    let groups = providers.fold(px(0.), |height, provider| {
        height
            + tokens::usage::GROUP_GUESS
            + tokens::usage::ROW_GUESS * expected_rows(provider) as f32
    });
    (size::settings_header() + groups + space::s4()).max(tokens::usage::OPENING_LEAST)
}

/// What one provider's group shows.
#[derive(Clone)]
enum LoadState {
    /// Usage access is off (or the provider is disabled): nothing is fetched.
    Off,
    /// A read is out; `previous` keeps the last good windows visible while it
    /// runs, so a refresh doesn't blink the group back to placeholders.
    Loading { previous: Option<Vec<LimitWindow>> },
    /// The last read landed.
    Ready(Vec<LimitWindow>),
    /// The last read failed; the message is fit to show as-is. `previous`
    /// keeps the last good windows on screen above it.
    Failed {
        message: String,
        previous: Option<Vec<LimitWindow>>,
    },
}

impl LoadState {
    /// The last good windows, whatever has happened since.
    fn windows(&self) -> Option<&Vec<LimitWindow>> {
        match self {
            Self::Off => None,
            Self::Ready(windows) => Some(windows),
            Self::Loading { previous } | Self::Failed { previous, .. } => previous.as_ref(),
        }
    }
}

struct ProviderStatus {
    provider: Provider,
    state: LoadState,
    /// Bumped for every read and when the provider is switched off, so a
    /// late answer from an older read can't overwrite current state.
    generation: u64,
    /// The task waiting on the running background read, dropped when a newer
    /// read starts or the provider is switched off.
    task: Option<gpui_kit::Task<()>>,
}

pub struct UsageWindow {
    focus: FocusHandle,
    settings: Entity<SettingsStore>,
    providers: Vec<ProviderStatus>,
    /// When a read last landed.
    updated_at: Option<SystemTime>,
    _clock: gpui_kit::Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl UsageWindow {
    fn new(window: &mut Window, settings: Entity<SettingsStore>, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let settings_changed =
            cx.observe_in(&settings, window, |this: &mut Self, _, window, cx| {
                let current = this.settings.read(cx).settings().clone();
                crate::ui::theme::apply_live(&current, window, cx);
                this.sync_providers(cx);
                cx.notify();
            });
        let appearance_changed = {
            let weak = cx.entity().downgrade();
            let settings = settings.clone();
            window.observe_window_appearance(move |window, cx| {
                weak.update(cx, |_, cx| {
                    let current = settings.read(cx).settings().clone();
                    crate::ui::theme::apply_live(&current, window, cx);
                    cx.notify();
                })
                .ok();
            })
        };
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CLOCK_TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            focus,
            settings,
            providers: Provider::ALL
                .iter()
                .map(|provider| ProviderStatus {
                    provider: *provider,
                    state: LoadState::Off,
                    generation: 0,
                    task: None,
                })
                .collect(),
            updated_at: None,
            _clock: clock,
            _subscriptions: vec![settings_changed, appearance_changed],
        };
        this.sync_providers(cx);
        this
    }

    fn close(&mut self, window: &mut Window) {
        window.remove_window();
    }

    /// Aligns the groups with the usage switches: a provider whose usage is
    /// off is cleared and never read; one that just became allowed is read
    /// right away.
    fn sync_providers(&mut self, cx: &mut Context<Self>) {
        let prefs = self.settings.read(cx).settings().providers.clone();
        for ix in 0..self.providers.len() {
            let allowed = prefs.usage_allowed(self.providers[ix].provider.id());
            let off = matches!(self.providers[ix].state, LoadState::Off);
            match (allowed, off) {
                (false, false) => {
                    let entry = &mut self.providers[ix];
                    entry.generation = entry.generation.wrapping_add(1);
                    entry.task = None;
                    entry.state = LoadState::Off;
                }
                (true, true) => self.start_fetch(ix, cx),
                _ => {}
            }
        }
    }

    /// Re-reads every provider whose usage is allowed. Off providers are
    /// never fetched.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let prefs = self.settings.read(cx).settings().providers.clone();
        let allowed: Vec<bool> = self
            .providers
            .iter()
            .map(|entry| prefs.usage_allowed(entry.provider.id()))
            .collect();
        for (ix, allowed) in allowed.into_iter().enumerate() {
            if allowed {
                self.start_fetch(ix, cx);
            }
        }
    }

    fn start_fetch(&mut self, ix: usize, cx: &mut Context<Self>) {
        let provider = self.providers[ix].provider;
        let previous = self.providers[ix].state.windows().cloned();
        let entry = &mut self.providers[ix];
        entry.generation = entry.generation.wrapping_add(1);
        let generation = entry.generation;
        entry.state = LoadState::Loading { previous };
        cx.notify();
        let read =
            cx.background_spawn(
                async move { smol::unblock(move || agent_usage::read(provider)).await },
            );
        entry.task = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                let prefs = this.settings.read(cx).settings().providers.clone();
                let Some(entry) = this.providers.get_mut(ix) else {
                    return;
                };
                if entry.generation != generation || !prefs.usage_allowed(entry.provider.id()) {
                    return;
                }
                entry.task = None;
                entry.state = match result {
                    Ok(reading) if reading.windows.is_empty() => LoadState::Failed {
                        message: "No usage limits reported for this account.".into(),
                        previous: None,
                    },
                    Ok(reading) => {
                        this.updated_at = Some(SystemTime::now());
                        LoadState::Ready(reading.windows)
                    }
                    Err(error) => LoadState::Failed {
                        message: error.to_string(),
                        previous: entry.state.windows().cloned(),
                    },
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn open_providers(&self, window: &mut Window, cx: &mut Context<Self>) {
        crate::settings_window::open_at(
            window,
            self.settings.clone(),
            crate::settings_window::Category::Providers,
            cx,
        );
    }

    fn top_bar(&self, any_allowed: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        let refreshing = self
            .providers
            .iter()
            .any(|entry| matches!(entry.state, LoadState::Loading { .. }));
        let status = if refreshing {
            Some("Updating\u{2026}".to_owned())
        } else {
            self.updated_at.map(|at| {
                let seconds = at.elapsed().map_or(0, |elapsed| elapsed.as_secs() as i64);
                format!("Updated {}", crate::when::ago(seconds))
            })
        };
        h_flex()
            .h(size::settings_header())
            .flex_shrink_0()
            .pl(ui::window_buttons::header_start(window))
            .pr(space::s3())
            .gap(space::s1())
            .items_center()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .text_size(text::lg())
                    .font_weight(FontWeight::MEDIUM)
                    .child("Usage"),
            )
            .when(any_allowed, |bar| {
                bar.children(status.map(|status| {
                    div()
                        .pr(space::s1())
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(status)
                }))
                .child(if refreshing {
                    div()
                        .size(size::icon_button())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(glyph(
                            "usage-refreshing",
                            Glyph::Spin,
                            14.,
                            color::text_secondary(),
                        ))
                        .into_any_element()
                } else {
                    ui::icon_button("usage-refresh", Lucide::RefreshCw, "Refresh")
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                        .into_any_element()
                })
                .child(
                    ui::icon_button("usage-providers", Lucide::Settings2, "Choose providers")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_providers(window, cx);
                        })),
                )
            })
            .when(!ui::window_buttons::BY_SYSTEM, |bar| {
                bar.child(
                    ui::icon_button("usage-close", Lucide::Close, "Close (Esc)")
                        .on_click(cx.listener(|this, _, window, _| this.close(window))),
                )
            })
    }

    fn body(&self, invert: bool) -> AnyElement {
        div()
            .id("usage-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .w_full()
                    .px(space::s6())
                    .pb(space::s6())
                    .gap(space::s6())
                    .children(
                        self.providers
                            .iter()
                            .filter(|entry| !matches!(entry.state, LoadState::Off))
                            .map(|entry| provider_group(entry, invert)),
                    ),
            )
            .into_any_element()
    }

    fn empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .px(space::s8())
            // Lifted by the header's height, so it centers in the window.
            .pb(size::settings_header())
            .items_center()
            .justify_center()
            .child(h_flex().gap(space::s4()).items_center().children(
                Provider::ALL.map(|provider| provider_mark(provider, tokens::usage::EMPTY_LOGO)),
            ))
            .child(
                div()
                    .pt(space::s4())
                    .text_size(text::base())
                    .font_weight(FontWeight::MEDIUM)
                    .child("See how much you have left"),
            )
            .child(
                div()
                    .pt(space::s1())
                    .max_w(tokens::usage::EMPTY_WIDTH)
                    .text_center()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child("Choose which providers openAE may read usage limits from."),
            )
            .child(
                div().pt(space::s4()).child(
                    Button::new("usage-open-providers")
                        .label("Choose providers")
                        .primary()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_providers(window, cx);
                        })),
                ),
            )
            .into_any_element()
    }
}

impl Focusable for UsageWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for UsageWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.settings.read(cx).settings();
        let invert = current.invert_usage;
        let any_allowed = Provider::ALL
            .iter()
            .any(|provider| current.providers.usage_allowed(provider.id()));
        let top = self.top_bar(any_allowed, window, cx);
        let body = if any_allowed {
            self.body(invert)
        } else {
            self.empty_state(cx)
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Usage")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, _| {
                if event.keystroke.key == "escape" {
                    this.close(window);
                }
            }))
            .text_color(color::text())
            .text_size(text::base())
            // As a page of the settings window: the two read as one family.
            .bg(color::card())
            .child(top)
            .child(body)
            .with_animation(
                "usage-open",
                Animation::new(motion::window_open()).with_easing(ease_out_quint()),
                |root, delta| root.opacity(delta),
            )
    }
}

// Pieces --------------------------------------------------------------------

fn harness(provider: Provider) -> Harness {
    match provider {
        Provider::Claude => Harness::Claude,
        Provider::Codex => Harness::Codex,
        Provider::OpenCode => Harness::OpenCode,
    }
}

/// How many limits a provider usually reports, for the placeholders and the
/// window's opening height.
fn expected_rows(provider: Provider) -> usize {
    match provider {
        Provider::Codex => 2,
        Provider::Claude | Provider::OpenCode => 3,
    }
}

/// A provider's official mark in a fixed box, so the names beside the marks
/// line up whatever each mark's shape.
fn provider_mark(provider: Provider, extent: Pixels) -> Div {
    div()
        .size(extent)
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(harness(provider).logo(extent))
}

/// A provider's name over its limits, one row each.
fn provider_group(entry: &ProviderStatus, invert: bool) -> Div {
    let provider = entry.provider;
    let mut rows: Vec<AnyElement> = match (entry.state.windows(), &entry.state) {
        (Some(windows), _) => windows
            .iter()
            .enumerate()
            .map(|(ix, window)| limit_row(provider, ix, window, invert))
            .collect(),
        (None, LoadState::Loading { .. }) => (0..expected_rows(provider))
            .map(|_| skeleton_row())
            .collect(),
        (None, _) => Vec::new(),
    };
    if let LoadState::Failed { message, .. } = &entry.state {
        rows.push(failure_row(message));
    }
    v_flex()
        .w_full()
        .gap(space::s2())
        .child(
            h_flex()
                .px(space::s1())
                .gap(space::s2())
                .items_center()
                .child(provider_mark(provider, tokens::usage::LOGO))
                .child(
                    div()
                        .text_size(text::sm())
                        .font_weight(FontWeight::MEDIUM)
                        .child(provider.name()),
                ),
        )
        .child(
            v_flex()
                .w_full()
                .rounded(radius::LG)
                .bg(color::group())
                .border_1()
                .border_color(color::separator())
                .children(rows.into_iter().enumerate().map(|(ix, row)| {
                    div()
                        .when(ix > 0, |row| {
                            row.border_t_1().border_color(color::separator())
                        })
                        .child(row)
                })),
        )
}

/// The three columns every row shares: what the limit is, its meter, and its
/// value.
fn row_columns(label: Div, meter: Div, value: Div) -> Div {
    h_flex()
        .w_full()
        .px(space::s4())
        .py(space::s2())
        .gap(space::s4())
        .items_center()
        .child(label.w(tokens::usage::LABEL).flex_shrink_0())
        .child(meter.flex_1().min_w_0())
        .child(value.w(tokens::usage::VALUE).flex_shrink_0())
}

fn limit_row(provider: Provider, ix: usize, window: &LimitWindow, invert: bool) -> AnyElement {
    let used = window.used_percent.clamp(0., 100.);
    let shown = if invert { 100. - used } else { used };
    let percent = shown.round() as i32;
    // The other side of the same limit, taken from the rounded number so
    // that the two always add up to 100.
    let (suffix, other) = if invert {
        ("left", "used")
    } else {
        ("used", "left")
    };
    let rest = 100 - percent;
    let tint = level_tint(used);
    let reset = window.resets_at.map(reset_text);
    let caption = if used >= 100. {
        Some(reset.map_or_else(
            || "Limit reached".to_owned(),
            |reset| reset.replacen("Resets", "Full, resets", 1),
        ))
    } else {
        reset
    };
    let label = v_flex()
        .min_w_0()
        .child(
            div()
                .text_size(text::base())
                .truncate()
                .child(window.label.clone()),
        )
        .children(caption.map(|caption| {
            div()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .truncate()
                .child(caption)
        }));
    let meter = track().child(
        div()
            .h_full()
            // A sliver of use still shows as a dot rather than nothing.
            .when(shown > 0., |fill| fill.min_w(METER_HEIGHT))
            .w(relative(shown / 100.))
            .rounded_full()
            .bg(tint.unwrap_or_else(color::accent)),
    );
    let value = v_flex()
        .items_end()
        .child(
            h_flex()
                .items_baseline()
                .gap(space::s1())
                .child(
                    div()
                        .text_size(text::base())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tint.unwrap_or_else(color::text))
                        .child(format!("{percent}%")),
                )
                .child(
                    div()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child(suffix),
                ),
        )
        .child(
            div()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(format!("{rest}% {other}")),
        );
    row_columns(label, meter, value)
        .id((provider.id(), ix))
        .role(Role::ProgressIndicator)
        .aria_label(format!("{} {}", provider.name(), window.label))
        .aria_value(format!("{percent}% {suffix}, {rest}% {other}"))
        .into_any_element()
}

const METER_HEIGHT: Pixels = px(6.);

/// A meter's empty track.
fn track() -> Div {
    div()
        .h(METER_HEIGHT)
        .rounded_full()
        .bg(color::pressed())
        .overflow_hidden()
}

/// The warning color for a limit that is running low; `None` while there is
/// plenty left.
fn level_tint(used: f32) -> Option<Rgba> {
    if used >= CRITICAL_PERCENT {
        Some(color::danger())
    } else if used >= LOW_PERCENT {
        Some(color::warning())
    } else {
        None
    }
}

/// When a limit resets, as a countdown.
fn reset_text(at: SystemTime) -> String {
    let Ok(remaining) = at.duration_since(SystemTime::now()) else {
        return "Resets soon".to_owned();
    };
    let secs = remaining.as_secs();
    if secs < 60 {
        "Resets in under a minute".to_owned()
    } else if secs < 3600 {
        format!("Resets in {}m", secs / 60)
    } else if secs < 86_400 {
        let hours = secs / 3600;
        let minutes = (secs % 3600) / 60;
        if minutes > 0 {
            format!("Resets in {hours}h {minutes}m")
        } else {
            format!("Resets in {hours}h")
        }
    } else {
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3600;
        if hours > 0 {
            format!("Resets in {days}d {hours}h")
        } else {
            format!("Resets in {days}d")
        }
    }
}

/// A row the shape of a limit, while the first read is out.
fn skeleton_row() -> AnyElement {
    let bar = |width: Pixels, height: Pixels| {
        div()
            .w(width)
            .h(height)
            .rounded(radius::SM)
            .bg(color::pressed())
    };
    row_columns(
        v_flex()
            .py(space::s1())
            .gap(space::s2())
            .child(bar(tokens::usage::BAR_LABEL, skeleton::LABEL))
            .child(bar(tokens::usage::BAR_RESET, skeleton::LINE)),
        track(),
        h_flex()
            .justify_end()
            .child(bar(tokens::usage::BAR_VALUE, skeleton::LABEL)),
    )
    .into_any_element()
}

/// Why a provider couldn't be read. Commands the message names between
/// backticks are lit instead of showing the backticks.
fn failure_row(message: &str) -> AnyElement {
    let mut plain = String::with_capacity(message.len());
    let mut commands = Vec::new();
    for (ix, part) in message.split('`').enumerate() {
        let start = plain.len();
        plain.push_str(part);
        if ix % 2 == 1 {
            commands.push((
                start..plain.len(),
                HighlightStyle {
                    color: Some(color::text().into()),
                    font_weight: Some(FontWeight::MEDIUM),
                    ..HighlightStyle::default()
                },
            ));
        }
    }
    h_flex()
        .w_full()
        .px(space::s4())
        .py(space::s3())
        .gap(space::s2())
        .items_start()
        .child(
            Icon::new(Lucide::CircleAlert)
                .size(size::icon_md())
                .mt(tight::XS)
                .flex_shrink_0()
                .text_color(color::warning()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .child(StyledText::new(plain).with_highlights(commands)),
        )
        .into_any_element()
}
