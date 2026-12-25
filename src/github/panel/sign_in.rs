//! The panel while there is no account to read with: signing in, waiting
//! for the code to be typed on GitHub, and signed in but offline.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Div, Entity, FontWeight, SharedString, Window, div,
};

use super::GitHubPanel;
use crate::github::account::GitHubAccount;
use crate::github::widgets::{banner, framed, placeholder};
use crate::ui::glyph::{Glyph, glyph, ongoing, resting};
use crate::ui::tokens;
use crate::ui::{self, Button, PromptField, color, fonts, radius, size, space, text};

/// A page of its own in the panel's middle, no wider than reads well.
fn page() -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .items_center()
        .justify_center()
        .p(space::s4())
        .child(div())
}

/// GitHub's mark on a tile.
fn mark() -> Div {
    div()
        .flex_shrink_0()
        .size(tokens::github::SIGN_IN_MARK)
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::LG)
        .bg(color::hover())
        .child(
            Icon::new(Lucide::Github)
                .size(tokens::github::SIGN_IN_ICON)
                .text_color(color::text()),
        )
}

fn title(words: &'static str) -> Div {
    div()
        .text_size(text::base())
        .font_weight(FontWeight::MEDIUM)
        .text_color(color::text())
        .text_center()
        .child(words)
}

fn explanation(words: impl Into<SharedString>) -> Div {
    div()
        .text_size(text::sm())
        .text_color(color::text_secondary())
        .text_center()
        .child(words.into())
}

fn fine_print(words: impl Into<SharedString>) -> Div {
    div()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .text_center()
        .child(words.into())
}

/// What signing in brings, one line each.
fn brings(icon: Lucide, words: &'static str) -> Div {
    h_flex()
        .gap(space::s2())
        .items_center()
        .text_size(text::sm())
        .text_color(color::text_secondary())
        .child(
            Icon::new(icon)
                .size(size::icon_sm())
                .flex_shrink_0()
                .text_color(color::text_tertiary()),
        )
        .child(div().min_w_0().truncate().child(words))
}

/// Asks for a personal access token and signs `account` in with it.
pub(crate) fn ask_for_token(account: &Entity<GitHubAccount>, window: &mut Window, cx: &mut App) {
    let account = account.downgrade();
    ui::text_prompt(
        window,
        cx,
        "Sign in with a token",
        "Sign in",
        vec![
            PromptField::new("Personal access token")
                .placeholder("github_pat_… or ghp_…")
                .secret(),
        ],
        move |values, _, cx| {
            let token = values.into_iter().next().unwrap_or_default();
            account
                .update(cx, |account, cx| account.sign_in_with_token(token, cx))
                .ok();
        },
    );
}

impl GitHubPanel {
    /// Signed in before, but GitHub can't be reached.
    pub(super) fn offline(&self, note: SharedString, cx: &mut Context<Self>) -> AnyElement {
        placeholder(
            Glyph::Error,
            "Can't reach GitHub",
            Some(format!("{note}. You are still signed in; openAE keeps trying.").into()),
            Some(
                Button::new("github-retry")
                    .label("Try now")
                    .icon(Lucide::RefreshCw)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.account
                            .update(cx, |account, cx| account.connect_saved(cx));
                    }))
                    .into_any_element(),
            ),
        )
    }

    pub(super) fn signed_out(
        &self,
        note: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let account = self.account.read(cx);
        let device = account.can_use_device_flow();
        let new_token = account.new_token_url();
        let token = Button::new("github-token")
            .label("Use a personal access token…")
            .small()
            .on_click(cx.listener(|this, _, window, cx| ask_for_token(&this.account, window, cx)));
        let column = v_flex()
            .w_full()
            .max_w(tokens::github::SIGN_IN_WIDTH)
            .gap(space::s4())
            .items_center()
            .child(mark())
            .child(
                v_flex()
                    .gap(space::s1())
                    .items_center()
                    .child(title("Connect GitHub"))
                    .child(explanation("Local git works without it.")),
            )
            .child(
                framed().w_full().p(space::s3()).gap(space::s2()).children([
                    brings(Lucide::GitPullRequest, "Review and merge pull requests"),
                    brings(Lucide::CircleDot, "Follow this repo's issues"),
                    brings(Lucide::Workflow, "Watch CI runs and read their logs"),
                    brings(Lucide::Inbox, "See your notifications"),
                ]),
            )
            .children(note.map(|note| {
                banner(
                    "github-sign-in-note",
                    color::warning(),
                    resting(Glyph::Error, 16., color::warning()).into_any_element(),
                    note,
                    None,
                    None,
                )
            }))
            .child(
                v_flex()
                    .w_full()
                    .gap(space::s2())
                    .items_center()
                    .when(device, |column| {
                        column.child(
                            Button::new("github-sign-in")
                                .label("Sign in with GitHub")
                                .icon(Lucide::Github)
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.account
                                        .update(cx, |account, cx| account.sign_in_with_browser(cx));
                                })),
                        )
                    })
                    .child(if device { token.ghost() } else { token.primary() }),
            )
            .child(
                Button::new("github-make-token")
                    .label("Create a token on GitHub")
                    .icon(Lucide::ExternalLink)
                    .ghost()
                    .small()
                    .on_click(move |_, _, cx| cx.open_url(&new_token)),
            )
            .child(fine_print(
                "openAE has no shared GitHub app: you sign in with your own token. It goes from this computer straight to GitHub and is kept in the system keychain.",
            ));
        page().child(column).child(div()).into_any_element()
    }

    /// The code GitHub asks for, large enough to read across.
    pub(super) fn waiting(
        &self,
        code: SharedString,
        uri: SharedString,
        expires_at: std::time::Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let minutes = expires_at
            .saturating_duration_since(std::time::Instant::now())
            .as_secs()
            .div_ceil(60);
        let (copy_code, open_uri) = (code.clone(), uri.clone());
        let column = v_flex()
            .w_full()
            .max_w(tokens::github::SIGN_IN_WIDTH)
            .gap(space::s4())
            .items_center()
            .child(mark())
            .child(
                v_flex()
                    .gap(space::s1())
                    .items_center()
                    .child(title("Enter this code on GitHub"))
                    .child(explanation(uri)),
            )
            .child(
                div()
                    .w_full()
                    .py(space::s3())
                    .rounded(radius::LG)
                    .border_1()
                    .border_color(color::border_subtle())
                    .bg(color::sunken())
                    .text_center()
                    .text_size(text::lg())
                    .font_family(fonts::code())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color::text())
                    .child(code),
            )
            .child(
                v_flex()
                    .gap(space::s2())
                    .items_center()
                    .child(
                        Button::new("github-open-device")
                            .label("Copy code and open GitHub")
                            .icon(Lucide::ExternalLink)
                            .primary()
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_code.to_string(),
                                ));
                                cx.open_url(&open_uri);
                            }),
                    )
                    .child(
                        Button::new("github-cancel")
                            .label("Cancel")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.account
                                    .update(cx, |account, cx| account.cancel_sign_in(cx));
                            })),
                    ),
            )
            .child(
                v_flex()
                    .items_center()
                    .text_size(text::xs())
                    .child(
                        h_flex()
                            .gap(space::s2())
                            .items_center()
                            .child(glyph(
                                "github-waiting",
                                Glyph::Spin,
                                12.,
                                color::text_tertiary(),
                            ))
                            .child(ongoing("Waiting for GitHub", color::text_tertiary())),
                    )
                    .child(fine_print(format!(
                        "The code works for {minutes} more min."
                    ))),
            );
        page().child(column).child(div()).into_any_element()
    }
}
