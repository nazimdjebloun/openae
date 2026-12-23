//! Error and retry cards: a plain headline first, the provider's own words
//! behind a click.

use agent::events::ErrorCategory;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, ClickEvent, Div, FontWeight, Rgba, Role, SharedString,
    Window, div, ease_out_quint, relative,
};

use super::{error_key, message_id};
use crate::chat::store::ErrorLine;
use crate::ui::glyph::{Glyph, glyph, once};
use crate::ui::tokens::{color, radius, size, space, text};
use crate::ui::{chevron, motion, unfold};
use crate::when;

/// The friendly headline and explanation for one error category.
pub fn error_copy(category: ErrorCategory) -> (&'static str, &'static str) {
    match category {
        ErrorCategory::Authentication => (
            "Check your sign-in",
            "The provider didn't accept your credentials. Sign in with its CLI, then try again.",
        ),
        ErrorCategory::RateLimit => (
            "Rate limit reached",
            "The provider is limiting requests right now. Wait a moment and try again.",
        ),
        ErrorCategory::UsageLimit => (
            "Usage limit reached",
            "You've hit the plan's usage limit. Wait for it to reset, or switch providers and continue.",
        ),
        ErrorCategory::Billing => (
            "Billing issue",
            "The provider rejected the request because of billing or credits. Check your plan or credit balance.",
        ),
        ErrorCategory::ContextWindow => (
            "Conversation too long",
            "This conversation no longer fits in the model's context window. Start a new chat to continue.",
        ),
        ErrorCategory::ModelUnavailable => (
            "Model unavailable",
            "The selected model isn't available on this account. Pick a different model and try again.",
        ),
        ErrorCategory::ProviderUnavailable => (
            "Provider is having trouble",
            "The provider reported a server problem or is overloaded. Wait a moment and try again.",
        ),
        ErrorCategory::Connection => (
            "Connection lost",
            "openAE lost its connection to the provider. Make sure its CLI or local service is running, then try again.",
        ),
        ErrorCategory::InvalidRequest => (
            "Request rejected",
            "The provider rejected the request as invalid. Expand the details below to see why.",
        ),
        ErrorCategory::PolicyRefusal => (
            "Request refused",
            "The provider's policy refused this request. Try rephrasing it or switch models.",
        ),
        ErrorCategory::RunLimit => (
            "Run limit reached",
            "The agent stopped because it reached a configured limit. Expand the details below to see which one.",
        ),
        ErrorCategory::Unknown => (
            "The agent hit an error",
            "Something went wrong while the agent was running. Expand the details to see the provider's error.",
        ),
    }
}

/// The provider's raw error in a quiet monospace well, used when an error
/// card is expanded.
fn error_detail_block(detail: &str) -> Div {
    div()
        .w_full()
        .min_w_0()
        .rounded(radius::MD)
        .bg(color::sunken().opacity(0.75))
        .px(space::s2())
        .py(space::s2())
        .font_family(crate::ui::fonts::code())
        .text_size(text::xs())
        .line_height(relative(1.55))
        .text_color(color::text_secondary())
        .child(detail.to_owned())
}

/// The raw provider error, arriving with a short rise. Shared by the
/// activity panel and the handoff banner.
pub fn animated_error_detail(key: impl Into<SharedString>, detail: &str) -> AnyElement {
    error_detail_block(detail)
        .with_animation(
            key.into(),
            once(220).with_easing(ease_out_quint()),
            |detail, delta| detail.opacity(delta).top(motion::SETTLE * (1. - delta)),
        )
        .into_any_element()
}

/// What an error or retry card says, and what it can do.
struct Trouble {
    key: String,
    tint: Rgba,
    mark: AnyElement,
    title: String,
    explanation: String,
    /// What the card offers at its right edge.
    action: Option<AnyElement>,
    /// The provider's words, behind a click.
    detail: Option<AnyElement>,
}

type OnToggle = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The card both share: glyph, headline and explanation, the way out at the
/// right, and the provider's own words folded under them.
fn trouble_card(
    trouble: Trouble,
    expanded: bool,
    on_toggle: OnToggle,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Trouble {
        key,
        tint,
        mark,
        title,
        explanation,
        action,
        detail,
    } = trouble;
    let has_detail = detail.is_some();
    let words = v_flex()
        .text_size(text::sm())
        .line_height(relative(1.5))
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(title),
        )
        .child(
            div()
                .text_size(text::xs())
                .text_color(color::text_secondary())
                .child(explanation),
        );
    let head = h_flex()
        .id(SharedString::from(format!("trouble-head-{key}")))
        .w_full()
        .min_w_0()
        .gap(space::s3())
        .items_center()
        .when(has_detail, |row| {
            row.role(Role::Button)
                .aria_label("Show the provider's error")
                .aria_expanded(expanded)
                .cursor_pointer()
                .on_click(on_toggle)
        })
        .child(mark)
        .child(div().flex_1().min_w_0().child(words))
        .children(action)
        .when(has_detail, |row| {
            row.child(chevron(
                SharedString::from(format!("trouble-chevron-{key}")),
                expanded,
            ))
        });
    v_flex()
        .w_full()
        .min_w_0()
        .rounded(radius::LG)
        .bg(tint.opacity(0.09))
        .pl(space::s3())
        .pr(space::s2())
        .py(space::s2())
        .child(head)
        .children(detail.map(|detail| {
            unfold(
                format!("trouble-detail-{key}"),
                expanded,
                window,
                cx,
                |_, _| {
                    div()
                        .pt(space::s2())
                        .pr(space::s1())
                        .child(detail)
                        .into_any_element()
                },
            )
        }))
        .into_any_element()
}

/// A failure: a plain headline and what to do about it, "Try again" when
/// `retry` can do it, and the provider's raw error behind a click.
pub fn error_card(
    error: &ErrorLine,
    expanded: bool,
    retry: Option<AnyElement>,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (default_title, explanation) = error_copy(error.category);
    let key = error_key(error);
    let detail = error.detail.trim();
    let trouble = Trouble {
        tint: color::danger(),
        mark: glyph(
            SharedString::from(format!("error-mark-{key}")),
            Glyph::Error,
            16.,
            color::danger(),
        ),
        title: error.context.as_deref().unwrap_or(default_title).to_owned(),
        explanation: explanation.to_owned(),
        action: retry,
        detail: (!detail.is_empty()).then(|| error_detail_block(detail).into_any_element()),
        key,
    };
    trouble_card(trouble, expanded, Box::new(on_toggle), window, cx)
}

/// The provider stopped and is trying again by itself.
pub struct RetryState<'a> {
    pub attempt: u64,
    pub message: &'a str,
    pub reason: Option<&'a str>,
    pub link: Option<&'a str>,
    pub resets_at: Option<f64>,
    pub category: ErrorCategory,
}

/// The provider's retry state: a clock running down for a limit, a turning
/// mark for the rest, and its raw message behind a click.
pub fn retry_banner(
    retry: &RetryState,
    expanded: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (title, explanation) = error_copy(retry.category);
    let left = retry
        .resets_at
        .map(|at| (at as i64 - when::unix_now()).max(0))
        .filter(|left| *left > 0);
    let tint = color::warning();
    let limit = match retry.category {
        ErrorCategory::RateLimit => Some(120.),
        ErrorCategory::UsageLimit => Some(5. * 3600.),
        _ => None,
    };
    let mark = match (limit, left) {
        (Some(span), left) => Glyph::Limit(left.map_or(1., |left| left as f32 / span)),
        (None, _) => Glyph::Spin,
    };
    let mut words = retry.message.trim().to_owned();
    if let Some(reason) = retry.reason.filter(|reason| !reason.is_empty()) {
        words.push_str(&format!(" · {reason}"));
    }
    let link = retry.link.filter(|link| !link.is_empty());
    let detail = (!words.is_empty() || link.is_some()).then(|| {
        v_flex()
            .w_full()
            .min_w_0()
            .gap(space::s2())
            .child(error_detail_block(&words))
            .children(link.map(retry_link))
            .into_any_element()
    });
    let trouble = Trouble {
        key: "retry".to_owned(),
        tint,
        mark: glyph("retry-mark", mark, 16., tint),
        title: format!("{title} · attempt {}", retry.attempt),
        explanation: match left {
            Some(left) => format!("Trying again in {}.", when::elapsed(left)),
            None => explanation.to_owned(),
        },
        action: None,
        detail,
    };
    trouble_card(trouble, expanded, Box::new(on_toggle), window, cx)
}

fn retry_link(link: &str) -> AnyElement {
    let url = link.to_owned();
    h_flex()
        .id(SharedString::from(format!(
            "retry-link-{}",
            message_id(link)
        )))
        .gap(space::s1())
        .items_center()
        .cursor_pointer()
        .text_size(text::xs())
        .text_color(color::info())
        .on_click(move |_, _, cx| cx.open_url(&url))
        .child(link.to_owned())
        .child(
            Icon::new(IconName::ExternalLink)
                .size(size::chat_icon_xs())
                .text_color(color::info()),
        )
        .into_any_element()
}
