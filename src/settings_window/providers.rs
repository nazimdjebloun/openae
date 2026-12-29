//! The Providers settings page: one card per agent harness, with its account,
//! default model, a "View all" model browser, an on/off switch and usage
//! access permission.
//!
//! Provider identity and model catalogs come from [`ProviderStore`], which
//! reads the local CLIs in the background. Provider choices, the default
//! model, pinned models and disabled models are saved in [`SettingsStore`].

use crate::ui::Button;
use crate::ui::glyph::short_loop;
use agent::events::ModelRef;
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, Context, Div, Entity, FontWeight, Hsla, Pixels, Role,
    SharedString, TestSupportExt as _, Window, div, ease_in_out, px, relative,
};
use settings::{ProviderPreference, ProviderPreferences};

use super::SettingsWindow;
use super::controls::row_label;
use super::masked_email::masked_email;
use crate::chat::store::HarnessKind;
use crate::chat::ui::brand::Harness;
use crate::chat::ui::mode_picker::mode_name;
use crate::provider_store::{ProviderInfo, ProviderStatus, ProviderStore, model_preference};
use crate::provider_updates::{Step, menu};
use crate::ui::tokens;
use crate::ui::tokens::{radius, size, space, text};
use crate::ui::{self, color, motion, skeleton, tight, wash_chip};

/// How wide the current default model's name grows before it truncates.
const DEFAULT_LABEL_WIDTH: Pixels = px(220.);
/// Height of one model row, the gap between rows, and the fixed viewport that
/// shows exactly five models at once before the list scrolls.
const MODEL_ROW_HEIGHT: Pixels = px(40.);
const MODEL_ROW_GAP: Pixels = px(2.);
const MODEL_LIST_ROWS: usize = 5;
/// Five 40 px rows and the four 2 px gaps between them.
const MODEL_LIST_HEIGHT: Pixels = px(208.);

/// Identifies the provider reset toast so a second reset replaces it.
struct ProviderResetToast;

impl SettingsWindow {
    /// The Providers page: a short explanation with refresh and reset actions,
    /// then one card per harness.
    pub(super) fn providers_page(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let preferences = self.current(cx).providers;
        let infos: Vec<ProviderInfo> = HarnessKind::ALL
            .iter()
            .map(|kind| self.provider_store.read(cx).info(*kind).clone())
            .collect();
        let provider_store = self.provider_store.clone();
        let mut page = vec![
            self.updates_group(cx),
            h_flex()
                .w_full()
                .items_center()
                .gap(space::s3())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(text::sm())
                        .text_color(color::text_tertiary())
                        .child("Accounts and model catalogs come from the local CLIs."),
                )
                .child(
                    Button::new("providers-reset-all")
                        .icon(IconName::RotateCcw)
                        .label("Reset all")
                        .ghost()
                        .small()
                        .tooltip("Reset every provider option to its default")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reset_all_providers(window, cx);
                        })),
                )
                .child(
                    Button::new("providers-refresh-all")
                        .icon(IconName::RefreshCw)
                        .label("Refresh")
                        .ghost()
                        .small()
                        .tooltip("Reload accounts and model catalogs for every provider")
                        .on_click(move |_, _, cx| {
                            provider_store.update(cx, |store, cx| store.refresh_all(cx));
                        }),
                ),
        ];
        for (index, (kind, info)) in HarnessKind::ALL.into_iter().zip(infos).enumerate() {
            let preference = preferences.get(kind.id());
            page.push(self.provider_card(index, kind, preference, info, cx));
        }
        page
    }

    fn provider_card(
        &self,
        index: usize,
        kind: HarnessKind,
        preference: ProviderPreference,
        info: ProviderInfo,
        cx: &mut Context<Self>,
    ) -> Div {
        let header = self.provider_header(kind, &preference, &info, cx);
        let account_row = card_row(
            "Account",
            "Sign-in status read from this provider's CLI.",
            self.account_control(index, kind, &info, cx),
        );
        let default_row = self.default_model_row(index, kind, &preference, &info, cx);
        let mode_row = card_row(
            "Default mode",
            "How the agent works in new chats; the mode picker changes it for one chat.",
            self.default_mode_control(kind, &preference, &info),
        );
        let permission_row = (!info.permissions.is_empty()).then(|| {
            card_row(
                "Default permissions",
                "What agents in new chats may do without asking you.",
                self.default_permission_control(kind, &preference, &info),
            )
        });
        let usage_row = self.usage_row(kind, preference.allow_usage);

        let expandable = self.provider_models_open[index];
        let mut card = v_flex()
            .w_full()
            .rounded(radius::LG)
            .bg(color::group())
            .border_1()
            .border_color(color::separator())
            .overflow_hidden()
            .when(info.status.is_unavailable(), |card| card.opacity(0.62))
            .child(header)
            .child(divider())
            .child(account_row)
            .child(divider())
            .child(default_row);
        if expandable {
            card =
                card.child(divider())
                    .child(self.models_panel(index, kind, &preference, &info, cx));
        }
        card.child(divider())
            .child(mode_row)
            .when_some(permission_row, |card, row| card.child(divider()).child(row))
            .child(divider())
            .child(usage_row)
            .child(divider())
            .child(self.delegation_row(kind, preference.allow_delegation))
            .when(kind == HarnessKind::Antigravity, |card| {
                card.child(divider())
                    .child(self.antigravity_telemetry_row(
                        preference.disable_telemetry,
                        preference.skip_permissions,
                        cx,
                    ))
                    .child(divider())
                    .child(self.antigravity_skip_permissions_row(
                        preference.skip_permissions,
                        preference.disable_telemetry,
                        cx,
                    ))
            })
            .when(kind == HarnessKind::OpenCode, |card| {
                card.child(divider()).child(self.service_row(cx))
            })
    }

    /// Ends the server OpenCode leaves running.
    fn service_row(&self, cx: &App) -> Div {
        let updates = self.updates.clone();
        let program = updates.read(cx).program(HarnessKind::OpenCode);
        let (there, idle) = (program.installed.is_some(), program.step == Step::Idle);
        card_row(
            "Background service",
            "Keeps running after openAE closes, and can take over 1 GB of memory. The next \
             OpenCode chat starts it again.",
            Button::new("opencode-stop-service")
                .label("Stop service")
                .small()
                .secondary()
                .disabled(!there || !idle)
                .loading(program.step == Step::Stopping)
                .tooltip("Unless a session is working in it")
                .on_click(move |_, _, cx| {
                    updates.update(cx, |updates, cx| updates.stop_service(cx));
                })
                .into_any_element(),
        )
    }

    fn provider_header(
        &self,
        kind: HarnessKind,
        preference: &ProviderPreference,
        info: &ProviderInfo,
        cx: &Context<Self>,
    ) -> Div {
        let enabled = preference.enabled;
        let unavailable = info.status.is_unavailable();
        let (version, path) = if enabled {
            self.version_words(kind, cx)
        } else {
            (None, None)
        };
        let subtitle: SharedString = match version {
            Some(version) => format!("{} · {version}", provider_subtitle(kind)).into(),
            None => provider_subtitle(kind).into(),
        };
        let update = enabled.then(|| self.update_action(kind, cx)).flatten();
        let problem = enabled
            .then(|| menu::problem(&self.updates, kind, cx))
            .flatten();
        let status_chip = info
            .status
            .label()
            .map(|label| wash_chip(label, color::warning(), None));
        let settings = self.settings.clone();
        let enable_id = format!("provider-enabled-{}", kind.id());
        let enable_switch = ui::switch(enable_id, enabled, format!("Enable {}", kind.label()))
            .on_click(move |_, _, cx| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| {
                        settings.update_provider(kind.id(), |preference| {
                            preference.enabled = !enabled;
                        });
                    });
                });
            })
            .test_support();

        let reset = (preference != &ProviderPreference::default()).then(|| {
            let settings = self.settings.clone();
            ui::icon_button(
                format!("provider-reset-{}", kind.id()),
                IconName::RotateCcw,
                format!("Reset {} to defaults", kind.label()),
            )
            .on_click(move |_, _, cx| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| {
                        settings.update_provider(kind.id(), |preference| {
                            *preference = ProviderPreference::default();
                        });
                    });
                });
                if kind == HarnessKind::Antigravity {
                    let provider_store = crate::provider_store::ProviderStore::global(cx);
                    provider_store.update(cx, |store, _| {
                        store.set_options(
                            HarnessKind::Antigravity,
                            agent::HarnessOptions::default(),
                        );
                    });
                }
            })
            .into_any_element()
        });

        h_flex()
            .w_full()
            .px(space::s4())
            .py(space::s3())
            .gap(space::s3())
            .items_center()
            .child(
                Harness::from(kind)
                    .mark()
                    .when(!enabled || unavailable, |mark| mark.opacity(0.5)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(tight::XXS)
                    .child(
                        div()
                            .text_size(text::base())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if enabled && !unavailable {
                                color::text()
                            } else {
                                color::text_secondary()
                            })
                            .child(kind.label()),
                    )
                    .child(
                        h_flex().child(
                            div()
                                .id(SharedString::from(format!(
                                    "provider-version-{}",
                                    kind.id()
                                )))
                                .text_size(text::xs())
                                .text_color(color::text_tertiary())
                                .truncate()
                                .when_some(path, |line, path| {
                                    line.tooltip(move |window, cx| {
                                        Tooltip::new(path.clone()).build(window, cx)
                                    })
                                })
                                .child(subtitle),
                        ),
                    )
                    .children(problem),
            )
            .children(status_chip)
            .children(update)
            .children(reset)
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(if enabled {
                        color::text_secondary()
                    } else {
                        color::text_tertiary()
                    })
                    .child(if enabled { "On" } else { "Off" }),
            )
            .child(enable_switch)
    }

    fn account_control(
        &self,
        index: usize,
        kind: HarnessKind,
        info: &ProviderInfo,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match info.status {
            ProviderStatus::NotInstalled => {
                return status_text("Not installed");
            }
            ProviderStatus::NoLogin => {
                return status_text("No login detected");
            }
            ProviderStatus::SubscriptionEnded if info.account.email.is_none() => {
                return v_flex()
                    .items_end()
                    .child(wash_chip("Subscription ended", color::warning(), None))
                    .into_any_element();
            }
            ProviderStatus::Checking if info.loading && !info.loaded => {
                return status_text("Checking…");
            }
            _ => {}
        }
        if let Some(email) = info.account.email.clone() {
            let (plan, tint) =
                if info.account.plan_ended || info.status == ProviderStatus::SubscriptionEnded {
                    (Some("Subscription ended".to_owned()), color::warning())
                } else {
                    (info.account.plan.clone(), color::accent())
                };
            let hide = self.settings.read(cx).settings().hide_emails;
            let revealed = !hide || self.revealed_emails[index];
            let email_row: AnyElement = if revealed {
                let id = format!("provider-email-{}", kind.id());
                let text = div()
                    .max_w(tokens::settings::ACCOUNT)
                    .truncate()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(email);
                let row = div().id(id).test_support().child(text);
                if hide {
                    row.role(Role::Button)
                        .aria_label("Hide email address")
                        .cursor_pointer()
                        .rounded(radius::SM)
                        .px(px(2.))
                        .hover(|row| row.bg(color::hover()))
                        .tooltip(|window, cx| Tooltip::new("Click to hide email").build(window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.revealed_emails[index] = false;
                            cx.notify();
                        }))
                        .into_any_element()
                } else {
                    row.into_any_element()
                }
            } else {
                let id = format!("provider-email-mask-{}", kind.id());
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label("Reveal email address")
                    .cursor_pointer()
                    .rounded(radius::SM)
                    .px(px(2.))
                    .hover(|row| row.bg(color::hover()))
                    .tooltip(|window, cx| Tooltip::new("Click to reveal email").build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.revealed_emails[index] = true;
                        cx.notify();
                    }))
                    .test_support()
                    .child(masked_email(&email))
                    .into_any_element()
            };
            return v_flex()
                .items_end()
                .gap(space::s1())
                .child(email_row)
                .when_some(plan, |column, plan| {
                    column.child(wash_chip(plan, tint, None))
                })
                .into_any_element();
        }
        if info.status == ProviderStatus::Ready {
            status_text("Signed in")
        } else {
            status_text("No login detected")
        }
    }

    /// The permission mode new chats start in, picked from those the provider
    /// has.
    fn default_mode_control(
        &self,
        kind: HarnessKind,
        preference: &ProviderPreference,
        info: &ProviderInfo,
    ) -> AnyElement {
        let Some(chosen) = info.default_mode(preference).cloned() else {
            return div()
                .text_size(text::sm())
                .text_color(color::text_tertiary())
                .child(if info.loading {
                    "Loading\u{2026}"
                } else {
                    "Unavailable"
                })
                .into_any_element();
        };
        let modes = info.modes.clone();
        // Picking what is used anyway is no choice to remember.
        let unasked = info
            .default_mode(&ProviderPreference::default())
            .map(|mode| mode.id.clone());
        let settings = self.settings.clone();
        Button::new(format!("provider-mode-{}", kind.id()))
            .label(mode_name(&chosen))
            .small()
            .secondary()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                modes.iter().fold(menu, |menu, mode| {
                    let settings = settings.clone();
                    let picked = Some(mode.id.clone()).filter(|id| Some(id) != unasked.as_ref());
                    menu.item(
                        PopupMenuItem::new(mode_name(mode))
                            .checked(mode.id == chosen.id)
                            .on_click(move |_, _, cx| {
                                settings.update(cx, |store, cx| {
                                    store.update_settings(cx, |settings| {
                                        settings.update_provider(kind.id(), |preference| {
                                            preference.mode.clone_from(&picked);
                                        });
                                    });
                                });
                            }),
                    )
                })
            })
            .into_any_element()
    }

    /// The separate permission mode new chats start in, for providers that
    /// have two axes.
    fn default_permission_control(
        &self,
        kind: HarnessKind,
        preference: &ProviderPreference,
        info: &ProviderInfo,
    ) -> AnyElement {
        let Some(chosen) = info.default_permission(preference).cloned() else {
            return div().into_any_element();
        };
        let modes = info.permissions.clone();
        let unasked = info
            .default_permission(&ProviderPreference::default())
            .map(|mode| mode.id.clone());
        let settings = self.settings.clone();
        Button::new(format!("provider-permission-{}", kind.id()))
            .label(mode_name(&chosen))
            .small()
            .secondary()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                modes.iter().fold(menu, |menu, mode| {
                    let settings = settings.clone();
                    let picked = Some(mode.id.clone()).filter(|id| Some(id) != unasked.as_ref());
                    menu.item(
                        PopupMenuItem::new(mode_name(mode))
                            .checked(mode.id == chosen.id)
                            .on_click(move |_, _, cx| {
                                settings.update(cx, |store, cx| {
                                    store.update_settings(cx, |settings| {
                                        settings.update_provider(kind.id(), |preference| {
                                            preference.permission.clone_from(&picked);
                                        });
                                    });
                                });
                            }),
                    )
                })
            })
            .into_any_element()
    }

    /// The current default on the left of the action, and the "View all"
    /// button that opens the model browser below this row.
    fn default_model_row(
        &self,
        index: usize,
        kind: HarnessKind,
        preference: &ProviderPreference,
        info: &ProviderInfo,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.provider_models_open[index];
        let current = info.default_label(preference);
        let unavailable = preference.model.as_ref().is_some_and(|choice| {
            info.status.is_unavailable()
                || (info.loaded
                    && info.error.is_none()
                    && !info.models.is_empty()
                    && !info.models.iter().any(|model| {
                        model.provider_id == choice.provider_id && model.model_id == choice.model_id
                    }))
        });
        let toggle = Button::new(format!("provider-models-toggle-{}", kind.id()))
            .icon(if open {
                IconName::ChevronUp
            } else {
                IconName::ChevronDown
            })
            .label(if open { "Hide" } else { "View all" })
            .ghost()
            .small()
            .tooltip(if open {
                "Hide the model list"
            } else {
                "View all models"
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.provider_models_open[index] = !this.provider_models_open[index];
                if this.provider_models_open[index] {
                    this.provider_store
                        .update(cx, |store, cx| store.ensure_loaded(cx));
                }
                cx.notify();
            }));
        let value = h_flex()
            .gap(space::s2())
            .items_center()
            .child(
                div()
                    .max_w(DEFAULT_LABEL_WIDTH)
                    .truncate()
                    .text_size(text::sm())
                    .text_color(if preference.model.is_some() {
                        color::text()
                    } else {
                        color::text_secondary()
                    })
                    .child(current),
            )
            .when(unavailable, |row| {
                row.child(wash_chip("Not available", color::warning(), None))
            })
            .child(toggle);
        card_row(
            "Default model",
            "Used for new chats on this provider.",
            value.into_any_element(),
        )
    }

    /// The expandable model list under the default-model row: search, a
    /// fixed-height scrolling list of five rows, and skeleton loading.
    fn models_panel(
        &self,
        index: usize,
        kind: HarnessKind,
        preference: &ProviderPreference,
        info: &ProviderInfo,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = self.provider_searches[index]
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let status_note: Option<SharedString> = match info.status {
            ProviderStatus::NotInstalled => Some(
                format!(
                    "{} isn't installed on this computer. Install it from the Updates section \
                     above.",
                    kind.label()
                )
                .into(),
            ),
            ProviderStatus::NoLogin => Some(
                format!(
                    "No login detected for {}. Sign in with its CLI to load its models.",
                    kind.label()
                )
                .into(),
            ),
            ProviderStatus::SubscriptionEnded => Some(
                format!(
                    "{}'s subscription ended. Its models come back when a plan is active again.",
                    kind.label()
                )
                .into(),
            ),
            ProviderStatus::Checking | ProviderStatus::Ready => None,
        };
        let unavailable = status_note.is_some();
        let loading = info.loading && info.models.is_empty();
        let failed = info.error.is_some() && info.models.is_empty();
        let listed = if unavailable || loading || failed {
            Vec::new()
        } else {
            info.listed_models(preference, &query)
        };

        let count = if let Some(label) = info.status.label() {
            label.to_owned()
        } else if loading {
            "Loading models…".to_owned()
        } else if failed {
            "Unavailable".to_owned()
        } else if info.models.is_empty() {
            "No models".to_owned()
        } else if query.is_empty() {
            format!("{} models", info.models.len())
        } else {
            format!("{} of {}", listed.len(), info.models.len())
        };

        let search = ui::field_with(&self.provider_searches[index], cx, |input| {
            input.prefix(
                Icon::new(IconName::Search)
                    .size(size::icon_sm())
                    .text_color(color::text_tertiary()),
            )
        });
        let search_row = h_flex()
            .w_full()
            .gap(space::s3())
            .items_center()
            .child(div().flex_1().min_w_0().child(search))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(count),
            );

        let mut panel = v_flex()
            .w_full()
            .px(space::s4())
            .py(space::s3())
            .gap(space::s2())
            .bg(color::sunken())
            .child(search_row);

        if let Some(error) = info.error.clone()
            && !info.models.is_empty()
            && !unavailable
        {
            let category = agent::events::classify_error(&error, None);
            let (_, explanation) = crate::chat::ui::transcript::error_copy(category);
            let expanded = self.provider_errors_open[index];
            let toggle = cx.listener(move |this, _, _, cx| {
                this.provider_errors_open[index] = !this.provider_errors_open[index];
                cx.notify();
            });
            panel = panel.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(space::s2())
                    .rounded(radius::LG)
                    .bg(color::danger().opacity(0.07))
                    .px(space::s3())
                    .py(space::s2())
                    .child(
                        h_flex()
                            .id(format!("provider-error-toggle-{}", kind.id()))
                            .w_full()
                            .gap(space::s2())
                            .items_start()
                            .role(gpui_kit::Role::Button)
                            .aria_label("Show error details")
                            .cursor_pointer()
                            .on_click(toggle)
                            .child(
                                Icon::new(IconName::CircleAlert)
                                    .size(size::icon_md())
                                    .flex_shrink_0()
                                    .text_color(color::danger()),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(tight::XXS)
                                    .child(
                                        div()
                                            .text_size(text::sm())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(color::danger())
                                            .child("Couldn't refresh the model list"),
                                    )
                                    .child(
                                        div()
                                            .text_size(text::xs())
                                            .line_height(relative(1.5))
                                            .text_color(color::text_secondary())
                                            .child(explanation),
                                    ),
                            )
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(size::icon_xs())
                                .flex_shrink_0()
                                .text_color(color::text_tertiary()),
                            ),
                    )
                    .when(expanded, |card| {
                        card.child(crate::chat::ui::transcript::animated_error_detail(
                            format!("provider-error-detail-{}", kind.id()),
                            &error,
                        ))
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .justify_end()
                            .child(retry_models_button(&self.provider_store, kind)),
                    ),
            );
        }

        let body = if let Some(note) = status_note {
            v_flex()
                .h(MODEL_LIST_HEIGHT)
                .w_full()
                .items_center()
                .justify_center()
                .gap(space::s2())
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(size::icon_md())
                        .text_color(color::warning()),
                )
                .child(
                    div()
                        .max_w(size::prompt())
                        .text_center()
                        .text_size(text::sm())
                        .text_color(color::text_tertiary())
                        .child(note),
                )
                .into_any_element()
        } else if loading {
            skeleton_list(kind).into_any_element()
        } else if failed {
            let error = info.error.clone().unwrap_or_default();
            let category = agent::events::classify_error(&error, None);
            let (title, explanation) = crate::chat::ui::transcript::error_copy(category);
            let expanded = self.provider_errors_open[index];
            let toggle = cx.listener(move |this, _, _, cx| {
                this.provider_errors_open[index] = !this.provider_errors_open[index];
                cx.notify();
            });
            v_flex()
                .w_full()
                .min_h(MODEL_LIST_HEIGHT)
                .h(MODEL_LIST_HEIGHT)
                .items_center()
                .justify_center()
                .child(
                    v_flex()
                        .w_full()
                        .max_w(tokens::settings::MODELS_PROBLEM)
                        .min_w_0()
                        .gap(space::s2())
                        .rounded(radius::LG)
                        .bg(color::danger().opacity(0.07))
                        .px(space::s3())
                        .py(space::s2())
                        .child(
                            h_flex()
                                .id(format!("provider-error-toggle-{}", kind.id()))
                                .w_full()
                                .gap(space::s2())
                                .items_start()
                                .role(gpui_kit::Role::Button)
                                .aria_label("Show error details")
                                .cursor_pointer()
                                .on_click(toggle)
                                .child(
                                    Icon::new(IconName::CircleAlert)
                                        .size(size::icon_md())
                                        .flex_shrink_0()
                                        .text_color(color::danger()),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(tight::XXS)
                                        .child(
                                            div()
                                                .text_size(text::sm())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(color::danger())
                                                .child(format!(
                                                    "Couldn't load models from {}. · {title}",
                                                    kind.label()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_size(text::xs())
                                                .line_height(relative(1.5))
                                                .text_color(color::text_secondary())
                                                .child(explanation),
                                        ),
                                )
                                .child(
                                    Icon::new(if expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    })
                                    .size(size::icon_xs())
                                    .flex_shrink_0()
                                    .text_color(color::text_tertiary()),
                                ),
                        )
                        .when(expanded, |card| {
                            card.child(crate::chat::ui::transcript::animated_error_detail(
                                format!("provider-error-detail-{}", kind.id()),
                                &error,
                            ))
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .justify_end()
                                .child(retry_models_button(&self.provider_store, kind)),
                        ),
                )
                .into_any_element()
        } else if listed.is_empty() {
            let message = if info.models.is_empty() {
                format!("{} didn't report any models.", kind.label())
            } else {
                format!("No models match \"{}\".", query.trim())
            };
            v_flex()
                .h(MODEL_LIST_HEIGHT)
                .w_full()
                .items_center()
                .justify_center()
                .gap(space::s2())
                .child(
                    Icon::new(IconName::Inbox)
                        .size(tokens::settings::MODELS_ICON)
                        .text_color(color::text_tertiary()),
                )
                .child(
                    div()
                        .max_w(size::prompt())
                        .text_center()
                        .text_size(text::sm())
                        .text_color(color::text_tertiary())
                        .child(message),
                )
                .into_any_element()
        } else {
            let rows: Vec<Div> = listed
                .iter()
                .map(|model| self.model_row(kind, preference, info, model))
                .collect();
            v_flex()
                .id(("provider-model-list", index))
                .w_full()
                .h(MODEL_LIST_HEIGHT)
                .overflow_y_scrollbar()
                .gap(MODEL_ROW_GAP)
                .children(rows)
                .into_any_element()
        };

        panel.child(body)
    }

    fn model_row(
        &self,
        kind: HarnessKind,
        preference: &ProviderPreference,
        info: &ProviderInfo,
        model: &ModelRef,
    ) -> Div {
        let key = model_preference(model);
        let label = info.model_label(model);
        let pinned = preference.pinned_models.contains(&key);
        let disabled = preference.disabled_models.contains(&key);
        let is_default = preference.model.as_ref() == Some(&key);

        let pin_id = format!(
            "provider-model-pin-{}-{}-{}",
            kind.id(),
            model.provider_id,
            model.model_id
        );
        let pin = {
            let settings = self.settings.clone();
            let key = key.clone();
            ui::toggle_button(
                pin_id,
                IconName::Pin,
                if pinned { "Unpin model" } else { "Pin model" },
                pinned,
            )
            .on_click(move |_, _, cx| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| {
                        settings.update_provider(kind.id(), |preference| {
                            if !preference.pinned_models.remove(&key) {
                                preference.pinned_models.insert(key.clone());
                            }
                        });
                    });
                });
            })
        };

        let default_id = format!(
            "provider-model-default-{}-{}-{}",
            kind.id(),
            model.provider_id,
            model.model_id
        );
        let default = if disabled {
            div()
                .opacity(0.35)
                .child(ui::toggle_button(
                    default_id,
                    IconName::Check,
                    "Re-enable this model to make it the default",
                    false,
                ))
                .into_any_element()
        } else {
            let settings = self.settings.clone();
            let key = key.clone();
            ui::toggle_button(
                default_id,
                IconName::Check,
                if is_default {
                    "Default model — click to clear"
                } else {
                    "Make default model"
                },
                is_default,
            )
            .on_click(move |_, _, cx| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| {
                        settings.update_provider(kind.id(), |preference| {
                            if preference.model.as_ref() == Some(&key) {
                                preference.model = None;
                            } else {
                                preference.model = Some(key.clone());
                            }
                        });
                    });
                });
            })
            .into_any_element()
        };

        let disable_id = format!(
            "provider-model-disable-{}-{}-{}",
            kind.id(),
            model.provider_id,
            model.model_id
        );
        let disable = {
            let settings = self.settings.clone();
            let key = key.clone();
            ui::icon_button(
                disable_id,
                if disabled {
                    IconName::CircleCheck
                } else {
                    IconName::CircleOff
                },
                if disabled {
                    "Enable model"
                } else {
                    "Disable model"
                },
            )
            .on_click(move |_, _, cx| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| {
                        settings.update_provider(kind.id(), |preference| {
                            if preference.disabled_models.remove(&key) {
                                return;
                            }
                            preference.disabled_models.insert(key.clone());
                            if preference.model.as_ref() == Some(&key) {
                                preference.model = None;
                            }
                        });
                    });
                });
            })
        };

        let meta = if model.name.trim().is_empty() || model.name.trim() == model.model_id.trim() {
            model.provider_id.clone()
        } else {
            format!("{} · {}", model.provider_id, model.model_id)
        };

        h_flex()
            .h(MODEL_ROW_HEIGHT)
            .w_full()
            .flex_shrink_0()
            .px(space::s2())
            .gap(space::s3())
            .items_center()
            .rounded(radius::MD)
            .hover(|row| row.bg(color::hover()))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(0.))
                    .when(disabled, |left| left.opacity(0.55))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(space::s2())
                            .items_center()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text::sm())
                                    .font_weight(if is_default {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if disabled {
                                        color::text_tertiary()
                                    } else {
                                        color::text_secondary()
                                    })
                                    .child(label),
                            )
                            .when(is_default, |row| {
                                row.child(wash_chip("Default", color::accent(), None))
                            })
                            .when(disabled, |row| {
                                row.child(wash_chip(
                                    "Disabled",
                                    Hsla::from(color::text_tertiary()),
                                    None,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .truncate()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(meta),
                    ),
            )
            .child(pin)
            .child(default)
            .child(disable)
    }

    /// openAE's per-session telemetry flag for Antigravity. Antigravity's own
    /// account-level toggle stays untouched.
    fn antigravity_telemetry_row(
        &self,
        disabled: bool,
        skip_permissions: bool,
        _cx: &Context<Self>,
    ) -> Div {
        let settings = self.settings.clone();
        let row_id = "provider-antigravity-disable-telemetry";
        let switch = ui::switch(
            row_id,
            disabled,
            "Disable Antigravity telemetry for openAE sessions",
        )
        .on_click(move |_, _, cx| {
            let next = !disabled;
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| {
                    settings.update_provider("antigravity", |preference| {
                        preference.disable_telemetry = next;
                    });
                });
            });
            let provider_store = crate::provider_store::ProviderStore::global(cx);
            provider_store.update(cx, |store, _| {
                store.set_options(
                    HarnessKind::Antigravity,
                    agent::HarnessOptions {
                        disable_telemetry: next,
                        skip_permissions,
                    },
                );
            });
        })
        .test_support();
        card_row(
            "Disable Antigravity telemetry for openAE sessions",
            "Antigravity's own telemetry toggle is in Antigravity settings (/config). Turning this on \
             passes --disable-telemetry to new Antigravity sessions openAE launches after the change \
             (open chats keep their current process); disabling telemetry may hide third-party models \
             that require logging/retention (such as certain Claude models). The model list comes from \
             `agy models`, which does not accept this flag, so it may still list models unavailable in \
             telemetry-off sessions. openAE never changes your Antigravity account telemetry setting.",
            switch.into_any_element(),
        )
    }

    /// openAE's native `--dangerously-skip-permissions` launch option for new
    /// Antigravity ACP sessions.
    fn antigravity_skip_permissions_row(
        &self,
        skip_permissions: bool,
        disable_telemetry: bool,
        _cx: &Context<Self>,
    ) -> Div {
        let settings = self.settings.clone();
        let row_id = "provider-antigravity-skip-permissions";
        let switch = ui::switch(
            row_id,
            skip_permissions,
            "Auto-approve Antigravity tool permissions (--dangerously-skip-permissions)",
        )
        .on_click(move |_, _, cx| {
            let next = !skip_permissions;
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| {
                    settings.update_provider("antigravity", |preference| {
                        preference.skip_permissions = next;
                    });
                });
            });
            let provider_store = crate::provider_store::ProviderStore::global(cx);
            provider_store.update(cx, |store, _| {
                store.set_options(
                    HarnessKind::Antigravity,
                    agent::HarnessOptions {
                        disable_telemetry,
                        skip_permissions: next,
                    },
                );
            });
        })
        .test_support();
        card_row(
            "Auto-approve Antigravity tool permissions (--dangerously-skip-permissions)",
            "Passes Antigravity's native --dangerously-skip-permissions flag to new agy acp sessions \
             openAE launches after the change (open chats keep their current process; the flag is \
             fixed for that process and cannot be switched mid-chat). Terminal sandboxing is off by \
             default unless --sandbox is enabled, and plan/review pauses can also be bypassed. \
             Explicit Antigravity Deny rules and organization/admin policies still apply.",
            switch.into_any_element(),
        )
    }

    fn delegation_row(&self, kind: HarnessKind, allowed: bool) -> Div {
        let settings = self.settings.clone();
        let delegation_id = format!("provider-delegation-{}", kind.id());
        let switch = ui::switch(
            delegation_id,
            allowed,
            format!("Allow other agents to delegate to {}", kind.label()),
        )
        .on_click(move |_, _, cx| {
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| {
                    settings.update_provider(kind.id(), |preference| {
                        preference.allow_delegation = !allowed;
                    });
                });
            });
        })
        .test_support();
        let title = match kind {
            HarnessKind::Claude => "Allow other agents to delegate to Claude",
            HarnessKind::OpenCode => "Allow other agents to delegate to OpenCode",
            HarnessKind::Codex => "Allow other agents to delegate to Codex",
            HarnessKind::Grok => "Allow other agents to delegate to Grok",
            HarnessKind::Antigravity => "Allow other agents to delegate to Antigravity",
        };
        card_row(
            title,
            "Let agents on other providers start sub-agents or chats on this provider. Off by default.",
            switch.into_any_element(),
        )
    }

    fn usage_row(&self, kind: HarnessKind, allow_usage: bool) -> Div {
        let settings = self.settings.clone();
        let usage_id = format!("provider-usage-{}", kind.id());
        let usage_switch = ui::switch(
            usage_id,
            allow_usage,
            format!("Allow usage access for {}", kind.label()),
        )
        .on_click(move |_, _, cx| {
            settings.update(cx, |store, cx| {
                store.update_settings(cx, |settings| {
                    settings.update_provider(kind.id(), |preference| {
                        preference.allow_usage = !allow_usage;
                    });
                });
            });
        })
        .test_support();
        card_row(
            "Allow fetching usage",
            "Let openAE read this provider's usage limits. Off unless you allow it.",
            usage_switch.into_any_element(),
        )
    }

    /// Saves `providers`, collapses the model lists and clears their searches.
    fn apply_provider_preferences(
        &mut self,
        providers: ProviderPreferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.current(cx).providers.get("antigravity");
        let next = providers.get("antigravity");
        self.settings.update(cx, |store, cx| {
            store.update_settings(cx, |settings| settings.providers = providers);
        });
        if previous.disable_telemetry != next.disable_telemetry
            || previous.skip_permissions != next.skip_permissions
        {
            let provider_store = self.provider_store.clone();
            provider_store.update(cx, |store, _| {
                store.set_options(
                    HarnessKind::Antigravity,
                    agent::HarnessOptions {
                        disable_telemetry: next.disable_telemetry,
                        skip_permissions: next.skip_permissions,
                    },
                );
            });
        }
        self.provider_models_open = [false; HarnessKind::ALL.len()];
        for search in &self.provider_searches {
            search.update(cx, |search, cx| search.set_value("", window, cx));
        }
        cx.notify();
    }

    /// Resets every provider option (switches, usage access, defaults, pins and
    /// disabled models) and offers an Undo toast that restores what was there.
    fn reset_all_providers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.current(cx).providers;
        if before == ProviderPreferences::default() {
            return;
        }
        self.apply_provider_preferences(ProviderPreferences::default(), window, cx);

        let weak = cx.entity().downgrade();
        let note = Notification::success("Provider settings reset to defaults.")
            .id::<ProviderResetToast>()
            .placement(gpui_kit::Anchor::BottomCenter)
            .action(move |_, _window, _cx| {
                let weak = weak.clone();
                let before = before.clone();
                gpui_kit::component::button::Button::new("providers-reset-undo")
                    .label("Undo")
                    .ghost()
                    .small()
                    .on_click(move |_, window, cx| {
                        weak.update(cx, |this, cx| {
                            this.apply_provider_preferences(before.clone(), window, cx);
                        })
                        .ok();
                        window.remove_notification::<ProviderResetToast>(cx);
                    })
            })
            .autohide(true);
        window.push_notification(note, cx);
    }
}

fn status_text(label: &'static str) -> AnyElement {
    div()
        .text_size(text::sm())
        .text_color(color::text_secondary())
        .child(label)
        .into_any_element()
}

fn retry_models_button(
    provider_store: &Entity<ProviderStore>,
    kind: HarnessKind,
) -> ui::IconButton {
    let provider_store = provider_store.clone();
    ui::icon_button(
        format!("provider-refresh-{}", kind.id()),
        IconName::RefreshCw,
        "Retry loading models",
    )
    .on_click(move |_, _, cx| {
        provider_store.update(cx, |store, cx| store.refresh(kind, cx));
    })
}

fn skeleton_list(kind: HarnessKind) -> impl IntoElement {
    v_flex()
        .h(MODEL_LIST_HEIGHT)
        .w_full()
        .gap(MODEL_ROW_GAP)
        .children((0..MODEL_LIST_ROWS).map(skeleton_row))
        .with_animation(
            SharedString::from(format!("provider-models-skeleton-{}", kind.id())),
            short_loop(motion::pulse()).with_easing(ease_in_out),
            |list, delta| list.opacity(0.45 + 0.45 * delta),
        )
}

fn skeleton_row(index: usize) -> Div {
    let name_width = [184., 148., 212., 164., 196.][index % 5];
    let meta_width = [92., 68., 118., 82., 104.][index % 5];
    h_flex()
        .h(MODEL_ROW_HEIGHT)
        .w_full()
        .flex_shrink_0()
        .px(space::s2())
        .gap(space::s3())
        .items_center()
        .child(
            div()
                .size(size::icon_md())
                .rounded_full()
                .bg(color::raised()),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(space::s1())
                .child(
                    div()
                        .w(px(name_width))
                        .h(skeleton::TITLE)
                        .rounded(radius::SM)
                        .bg(color::raised()),
                )
                .child(
                    div()
                        .w(px(meta_width))
                        .h(skeleton::META)
                        .rounded(radius::SM)
                        .bg(color::raised()),
                ),
        )
        .child(
            div()
                .size(size::control_xs())
                .rounded(radius::MD)
                .bg(color::raised()),
        )
        .child(
            div()
                .size(size::control_xs())
                .rounded(radius::MD)
                .bg(color::raised()),
        )
        .child(
            div()
                .size(size::control_xs())
                .rounded(radius::MD)
                .bg(color::raised()),
        )
}

fn card_row(title: &'static str, description: &'static str, control: AnyElement) -> Div {
    h_flex()
        .min_h(size::settings_row())
        .px(space::s4())
        .py(space::s3())
        .gap(space::s6())
        .items_center()
        .child(row_label(title, description))
        .child(div().flex_shrink_0().child(control))
}

fn divider() -> Div {
    div()
        .h(size::hairline())
        .w_full()
        .flex_shrink_0()
        .bg(color::separator())
}

fn provider_subtitle(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::Claude => "Anthropic · Claude Code",
        HarnessKind::OpenCode => "OpenCode · Coding agent",
        HarnessKind::Codex => "OpenAI · Codex",
        HarnessKind::Grok => "SpaceXSI · Grok Build",
        HarnessKind::Antigravity => "Google · Antigravity CLI",
    }
}
