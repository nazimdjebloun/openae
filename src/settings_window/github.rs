//! GitHub account settings, including the app-wide sign-out action.

use crate::ui::Button;
use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, div};

use super::SettingsWindow;
use super::controls::{group, row, stacked_row};
use crate::github::account::Connection;
use crate::github::panel::ask_for_token;
use crate::ui::tokens;
use crate::ui::{color, fonts, space, text};

/// What each permission `github::auth::SCOPES` asks for is used for.
const PERMISSIONS: [(&str, &str); 4] = [
    (
        "repo",
        "Pull requests, issues and checks, private repositories included",
    ),
    ("workflow", "Starting and re-running CI"),
    ("notifications", "The inbox"),
    ("read:org", "Teams and organization repositories"),
];

fn permissions() -> Div {
    v_flex()
        .gap(space::s2())
        .text_size(text::sm())
        .children(PERMISSIONS.map(|(name, used_for)| {
            h_flex()
                .gap(space::s3())
                .items_start()
                .child(
                    div()
                        .flex_shrink_0()
                        .w(tokens::settings::PERMISSION)
                        .font_family(fonts::code())
                        .text_color(color::text())
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(color::text_secondary())
                        .child(used_for),
                )
        }))
}

impl SettingsWindow {
    pub(super) fn github(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.account.read(cx).connection().clone() {
            Connection::Connected { account } => group(
                "Account",
                vec![row(
                    "Signed in as",
                    "This account is shared across projects. Signing out removes its saved token.",
                    h_flex()
                        .gap(crate::ui::space::s3())
                        .items_center()
                        .child(
                            div()
                                .text_size(text::sm())
                                .text_color(color::text_secondary())
                                .child(format!("@{}", account.login)),
                        )
                        .child(
                            Button::new("settings-github-sign-out")
                                .label("Sign out")
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let account = this.account.clone();
                                    crate::ui::confirm(
                                        window,
                                        cx,
                                        "Sign out of GitHub?",
                                        "The saved token is removed from this \
                                         device. You'll need to sign in again \
                                         to use GitHub features.",
                                        "Sign out",
                                        true,
                                        move |_, cx| {
                                            account.update(cx, |account, cx| account.sign_out(cx));
                                        },
                                    );
                                })),
                        ),
                )],
            )
            .into_any_element(),
            Connection::Offline { note } => group(
                "Account",
                vec![row(
                    "GitHub",
                    "Signed in, but GitHub can't be reached. openAE keeps trying.",
                    div()
                        .text_size(text::sm())
                        .text_color(color::text_tertiary())
                        .child(note),
                )],
            )
            .into_any_element(),
            Connection::SignedOut { note } => v_flex()
                .gap(crate::ui::space::s3())
                .child(group(
                    "Account",
                    vec![row(
                        "GitHub",
                        "Optional; local Git works without it. Everyone signs in with their own token.",
                        div()
                            .text_size(text::sm())
                            .text_color(color::text_tertiary())
                            .child("Not signed in"),
                    )],
                ))
                .children(note.map(crate::ui::note_line))
                .child(self.token_guide(cx))
                .into_any_element(),
            Connection::Loading | Connection::Validating => group(
                "Account",
                vec![row(
                    "GitHub",
                    "Checking the saved account connection.",
                    div()
                        .text_size(text::sm())
                        .text_color(color::text_tertiary())
                        .child("Loading…"),
                )],
            )
            .into_any_element(),
            Connection::Starting | Connection::WaitingForCode { .. } => group(
                "Account",
                vec![row(
                    "GitHub",
                    "Finish signing in from the GitHub prompt.",
                    div()
                        .text_size(text::sm())
                        .text_color(color::text_tertiary())
                        .child("Sign-in in progress"),
                )],
            )
            .into_any_element(),
        }
    }

    /// How to make a GitHub token and sign in with it, step by step.
    fn token_guide(&self, cx: &mut Context<Self>) -> Div {
        let new_token = self.account.read(cx).new_token_url();
        let fine_grained = format!(
            "https://{}/settings/personal-access-tokens/new",
            self.account.read(cx).host(),
        );
        group(
            "Connect with a token",
            vec![
                row(
                    "1. Create a token",
                    "GitHub opens with the permissions below already ticked.",
                    Button::new("settings-github-make-token")
                        .label("Create a token on GitHub")
                        .icon(IconName::ExternalLink)
                        .small()
                        .on_click(move |_, _, cx| cx.open_url(&new_token)),
                ),
                stacked_row(
                    "2. Choose what openAE may do",
                    "Untick what you don't need, set an expiry and generate the token.",
                    permissions(),
                    None,
                ),
                row(
                    "3. Paste it into openAE",
                    "Kept in this computer's system keychain, never in a file, and sent only to \
                     GitHub.",
                    Button::new("settings-github-token")
                        .label("Paste token…")
                        .primary()
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| {
                            ask_for_token(&this.account, window, cx);
                        })),
                ),
                row(
                    "Tighter limits",
                    "A fine-grained token covers only the repositories you pick. GitHub gives \
                     those no notifications, so the inbox stays empty.",
                    Button::new("settings-github-fine-grained")
                        .label("Fine-grained token")
                        .icon(IconName::ExternalLink)
                        .ghost()
                        .small()
                        .on_click(move |_, _, cx| cx.open_url(&fine_grained)),
                ),
            ],
        )
    }
}
