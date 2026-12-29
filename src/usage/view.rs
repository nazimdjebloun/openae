//! The usage overlay: each provider's limits as a group of rows, with every
//! meter on the same column so the limits compare at a glance. Providers have
//! no card of their own: a separator alone divides them, and each meter wears
//! its provider's color until a limit runs low.
//!
//! Readings come from the headless `agent-usage` crate on a background
//! thread. Only providers whose usage access is turned on in Settings >
//! Providers are ever read; turning a provider off drops its group and makes
//! any answer still in flight get ignored.

use std::time::{Duration, SystemTime};

use agent_usage::{LimitWindow, Provider};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    HighlightStyle, KeyDownEvent, Pixels, Rgba, Role, SharedString, StyledText, Subscription,
    Window, div, linear_color_stop, linear_gradient, px, relative,
};

use crate::chat::ui::brand::Harness;
use crate::settings_store::SettingsStore;
use crate::ui::Button;
use crate::ui::glyph::{Board, Glyph, board, glyph, ongoing};
use crate::ui::tokens;
use crate::ui::{self, color, size, space, text, tight};

/// How often the reset countdowns and the "Updated" note are redrawn.
const CLOCK_TICK: Duration = Duration::from_secs(30);
/// A limit this full is running low, and this full is nearly gone.
const LOW_PERCENT: f32 = 75.;
const CRITICAL_PERCENT: f32 = 90.;

/// What the usage overlay asks its host workspace to do.
pub enum UsageEvent {
    /// Close the overlay.
    Closed,
    /// Show the Providers settings page.
    OpenProviders,
}

/// Opens the usage view inside the workspace window, as an overlay like
/// Settings.
pub fn embedded(
    settings: Entity<SettingsStore>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<UsageView> {
    cx.new(|cx| UsageView::new(window, settings, cx))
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

pub struct UsageView {
    focus: FocusHandle,
    settings: Entity<SettingsStore>,
    providers: Vec<ProviderStatus>,
    /// When a read last landed.
    updated_at: Option<SystemTime>,
    /// A manual refresh is in flight: keep promising the old values quietly
    /// instead of showing the first-load animation.
    refreshing: bool,
    _clock: gpui_kit::Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<UsageEvent> for UsageView {}

impl Focusable for UsageView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl UsageView {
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
            refreshing: false,
            _clock: clock,
            _subscriptions: vec![settings_changed, appearance_changed],
        };
        this.sync_providers(cx);
        this
    }

    fn close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(UsageEvent::Closed);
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
        if !self
            .providers
            .iter()
            .any(|entry| matches!(entry.state, LoadState::Loading { .. }))
        {
            self.refreshing = false;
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
        if !allowed.iter().any(|allowed| *allowed) {
            return;
        }
        self.refreshing = true;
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
                if !this
                    .providers
                    .iter()
                    .any(|entry| matches!(entry.state, LoadState::Loading { .. }))
                {
                    this.refreshing = false;
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn open_providers(&self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(UsageEvent::OpenProviders);
    }

    fn top_bar(&self, any_allowed: bool, initial_loading: bool, cx: &mut Context<Self>) -> Div {
        let refreshing = !initial_loading
            && self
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
            .pl(space::s6())
            .pr(space::s3())
            .gap(space::s1())
            .items_center()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .text_size(text::lg())
                    .font_weight(FontWeight::MEDIUM)
                    .child("Usage"),
            )
            .when(any_allowed, |bar| {
                bar.when(!initial_loading, |bar| {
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
                })
                .child(
                    ui::icon_button("usage-providers", Lucide::Settings2, "Choose providers")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_providers(window, cx);
                        })),
                )
            })
            .child(
                Button::new("usage-close")
                    .icon(Lucide::Close)
                    .ghost()
                    .small()
                    .tooltip("Close (Esc)")
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
    }

    fn body(&self, invert: bool) -> AnyElement {
        let groups: Vec<&ProviderStatus> = self
            .providers
            .iter()
            .filter(|entry| shows_group(entry))
            .collect();
        let mut children: Vec<AnyElement> = Vec::new();
        for (ix, entry) in groups.into_iter().enumerate() {
            if ix > 0 {
                children.push(
                    div()
                        .h(px(1.))
                        .w_full()
                        .flex_shrink_0()
                        .bg(color::border())
                        .into_any_element(),
                );
            }
            children.push(provider_group(entry, invert).into_any_element());
        }
        div()
            .id("usage-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .w_full()
                    .max_w(size::settings_page())
                    .mx_auto()
                    .px(space::s6())
                    .pt(space::s2())
                    .pb(space::s6())
                    .gap(space::s4())
                    .children(children),
            )
            .into_any_element()
    }

    fn loading_state(&self) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap(space::s3())
            .child(
                board(SharedString::from("usage-loading"), Board::Working, 28.).tint(color::text()),
            )
            .child(ongoing("Loading usage…", color::text_secondary()))
            .into_any_element()
    }

    fn no_plans_state(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .px(space::s8())
            .pb(size::settings_header())
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_size(text::base())
                    .font_weight(FontWeight::MEDIUM)
                    .child("No active usage plans"),
            )
            .child(
                div()
                    .pt(space::s1())
                    .max_w(tokens::usage::EMPTY_WIDTH)
                    .text_center()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child("Only providers with an active usage plan are shown."),
            )
            .child(
                div().pt(space::s4()).child(
                    Button::new("usage-open-providers")
                        .label("Choose providers")
                        .secondary()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_providers(window, cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .px(space::s8())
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

impl Render for UsageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.settings.read(cx).settings();
        let invert = current.invert_usage;
        let any_allowed = Provider::ALL
            .iter()
            .any(|provider| current.providers.usage_allowed(provider.id()));
        let initial_loading = any_allowed
            && !self.refreshing
            && self
                .providers
                .iter()
                .any(|entry| matches!(entry.state, LoadState::Loading { previous: None }));
        let top = self.top_bar(any_allowed, initial_loading, cx);
        let body = if !any_allowed {
            self.empty_state(cx)
        } else if initial_loading {
            self.loading_state()
        } else if self.providers.iter().any(shows_group) {
            self.body(invert)
        } else {
            self.no_plans_state(cx)
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Usage")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .text_color(color::text())
            .text_size(text::base())
            .bg(color::card())
            .child(top)
            .child(body)
    }
}

// Pieces --------------------------------------------------------------------

fn harness(provider: Provider) -> Harness {
    match provider {
        Provider::Claude => Harness::Claude,
        Provider::Codex => Harness::Codex,
        Provider::OpenCode => Harness::OpenCode,
        Provider::Grok => Harness::Grok,
        Provider::Antigravity => Harness::Antigravity,
    }
}

/// The color of a provider's meter when the limit is not running low.
fn provider_tint(provider: Provider) -> Rgba {
    match provider {
        Provider::Claude => tokens::usage::CLAUDE_BAR,
        Provider::Codex => tokens::usage::CODEX_BAR,
        Provider::OpenCode => tokens::usage::OPENCODE_BAR,
        Provider::Grok => tokens::usage::GROK_BAR,
        Provider::Antigravity => tokens::usage::ANTIGRAVITY_BAR,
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

/// Whether a provider has a group to show: hidden when usage is off, or when
/// its read failed before it ever reported limits (no plan, signed out, or
/// unreachable), so only providers with usage to show are listed.
fn shows_group(entry: &ProviderStatus) -> bool {
    entry.state.windows().is_some()
}

/// A provider's name over its limits, one row each. The rows sit directly on
/// the page; a separator between groups is all that divides providers.
fn provider_group(entry: &ProviderStatus, invert: bool) -> Div {
    let provider = entry.provider;
    let header = || {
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
            )
    };
    let mut rows: Vec<AnyElement> = entry
        .state
        .windows()
        .map(|windows| {
            windows
                .iter()
                .enumerate()
                .map(|(ix, window)| limit_row(provider, ix, window, invert))
                .collect()
        })
        .unwrap_or_default();
    if let LoadState::Failed { message, .. } = &entry.state {
        rows.push(failure_row(message));
    }
    v_flex()
        .w_full()
        .gap(space::s2())
        .child(header())
        .child(
            v_flex()
                .w_full()
                .children(rows.into_iter().enumerate().map(|(ix, row)| {
                    div()
                        .relative()
                        .w_full()
                        .when(ix > 0, |shell| {
                            shell.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left(space::s4())
                                    .right(space::s4())
                                    .h(px(1.))
                                    .bg(color::separator()),
                            )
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
        .py(space::s3())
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
    let expected = window_seconds(provider, &window.label)
        .and_then(|seconds| expected_percent(window, seconds, SystemTime::now()));
    let pace = expected.map(|expected| pace(used, expected));
    let marker = expected.map(|expected| {
        let at = if invert { 100. - expected } else { expected };
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative((at / 100.).clamp(0., 1.)))
            .ml(px(-1.))
            .w(px(2.))
            .bg(color::text())
            .rounded_full()
    });
    // The other side of the same limit, taken from the rounded number so
    // that the two always add up to 100.
    let (suffix, other) = if invert {
        ("left", "used")
    } else {
        ("used", "left")
    };
    let rest = 100 - percent;
    let fill = provider_tint(provider);
    let value_tint = level_tint(used).unwrap_or(fill);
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
    let bar = div()
        .h_full()
        // A sliver of use still shows as a dot rather than nothing.
        .when(shown > 0., |bar| bar.min_w(METER_HEIGHT))
        .w(relative(shown / 100.))
        .rounded_full();
    let bar = if provider == Provider::Codex {
        bar.bg(linear_gradient(
            90.,
            linear_color_stop(tokens::usage::CODEX_BAR_FROM, 0.),
            linear_color_stop(tokens::usage::CODEX_BAR_TO, 1.),
        ))
    } else {
        bar.bg(fill)
    };
    let meter = track().child(bar).children(marker);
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
                        .text_color(value_tint)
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
        )
        .children(pace.map(|(words, over)| {
            div()
                .whitespace_nowrap()
                .text_size(text::xs())
                .text_color(if over {
                    color::warning()
                } else {
                    color::text_tertiary()
                })
                .child(words)
        }));
    let expected_note = expected.map(|expected| {
        format!(
            ", {}% by now ({}% {})",
            expected.round() as i32,
            (used - expected).abs().round() as i32,
            if used > expected {
                "over pace"
            } else {
                "under pace"
            }
        )
    });
    row_columns(label, meter, value)
        .id((provider.id(), ix))
        .role(Role::ProgressIndicator)
        .aria_label(format!("{} {}", provider.name(), window.label))
        .aria_value(format!(
            "{percent}% {suffix}, {rest}% {other}{}",
            expected_note.unwrap_or_default()
        ))
        .into_any_element()
}

const METER_HEIGHT: Pixels = tokens::usage::BAR_HEIGHT;

/// A meter's empty track.
fn track() -> Div {
    div()
        .relative()
        .h(METER_HEIGHT)
        .rounded_full()
        .bg(color::pressed())
        .overflow_hidden()
}

/// The full length of a limit window, from its provider and label.
fn window_seconds(provider: Provider, label: &str) -> Option<f64> {
    const HOUR: f64 = 3600.;
    const DAY: f64 = 86_400.;
    match provider {
        Provider::Claude => match label {
            "Session" => Some(5. * HOUR),
            "Weekly" => Some(7. * DAY),
            _ if label.starts_with("Weekly") => Some(7. * DAY),
            _ => None,
        },
        Provider::OpenCode => match label {
            "5-hour" => Some(5. * HOUR),
            "Weekly" => Some(7. * DAY),
            "Monthly" => Some(30. * DAY),
            _ => None,
        },
        Provider::Grok => match label {
            "Daily" => Some(DAY),
            "Weekly" => Some(7. * DAY),
            "Monthly" => Some(30. * DAY),
            "Plan" | "5-hour" => Some(30. * DAY),
            _ => None,
        },
        Provider::Antigravity => match label {
            "5-hour" => Some(5. * HOUR),
            "Daily" => Some(DAY),
            "Weekly" => Some(7. * DAY),
            "Monthly" => Some(30. * DAY),
            _ => {
                let lower = label.to_ascii_lowercase();
                if lower.contains("5-hour") || lower.contains("hour") {
                    Some(5. * HOUR)
                } else if lower.contains("day") || lower.contains("daily") {
                    Some(DAY)
                } else if lower.contains("week") {
                    Some(7. * DAY)
                } else if lower.contains("month") {
                    Some(30. * DAY)
                } else {
                    None
                }
            }
        },
        Provider::Codex => match label {
            "5-hour" => Some(5. * HOUR),
            "Daily" => Some(DAY),
            "Weekly" => Some(7. * DAY),
            "Monthly" => Some(30. * DAY),
            _ => {
                let mut parts = label.split_whitespace();
                let number = parts.next()?.parse::<f64>().ok()?;
                match parts.next()? {
                    "min" => Some(number * 60.),
                    "hours" => Some(number * HOUR),
                    "days" => Some(number * DAY),
                    _ => None,
                }
            }
        },
    }
}

/// How much of the window has elapsed, as a percentage, at `now`.
fn expected_percent(window: &LimitWindow, seconds: f64, now: SystemTime) -> Option<f32> {
    if seconds <= 0. {
        return None;
    }
    let remaining = window.resets_at?.duration_since(now).ok()?.as_secs_f64();
    let elapsed = (seconds - remaining).clamp(0., seconds);
    Some((elapsed / seconds * 100.) as f32)
}

/// Whether `used` is ahead of or behind `expected`, and by how much.
fn pace(used: f32, expected: f32) -> (String, bool) {
    let diff = used - expected;
    if diff.abs() < 1. {
        ("on pace".to_owned(), false)
    } else if diff > 0. {
        (format!("{}% over pace", diff.round() as i32), true)
    } else {
        (format!("{}% under pace", (-diff).round() as i32), false)
    }
}

/// The warning color for a limit that is running low; `None` while there is
/// plenty left, when the meter wears its provider's color.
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn window_lengths_come_from_the_provider_and_label() {
        assert_eq!(window_seconds(Provider::Claude, "Session"), Some(18_000.));
        assert_eq!(window_seconds(Provider::Claude, "Weekly"), Some(604_800.));
        assert_eq!(
            window_seconds(Provider::Claude, "Weekly · Opus"),
            Some(604_800.)
        );
        assert_eq!(window_seconds(Provider::OpenCode, "5-hour"), Some(18_000.));
        assert_eq!(
            window_seconds(Provider::OpenCode, "Monthly"),
            Some(2_592_000.)
        );
        assert_eq!(window_seconds(Provider::Codex, "Daily"), Some(86_400.));
        assert_eq!(window_seconds(Provider::Codex, "3 days"), Some(259_200.));
    }

    #[test]
    fn expected_percent_is_the_elapsed_share_of_the_window() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let window = LimitWindow {
            label: "5-hour".into(),
            used_percent: 40.,
            resets_at: Some(now + Duration::from_secs(3_600)),
        };
        // 4 of the 5 hours have elapsed.
        assert_eq!(expected_percent(&window, 18_000., now), Some(80.));
        assert_eq!(pace(40., 80.), ("40% under pace".to_owned(), false));
        assert_eq!(pace(90., 80.), ("10% over pace".to_owned(), true));
        assert_eq!(pace(80.4, 80.), ("on pace".to_owned(), false));
    }
}
