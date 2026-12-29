//! The General page's "Chats" group: the model every new chat starts on and
//! its reasoning effort, picked in the same popup as in a chat, from what the
//! providers offer now, and what a message does while the agent works.

use std::rc::Rc;

use agent::events::ModelRef;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, Context, Div, Entity, FocusHandle, Focusable as _, SharedString, StyleRefinement,
    Subscription, Window, div,
};
use settings::{DefaultChat, ProviderModelPreference, Settings};

use super::SettingsWindow;
use super::controls::{Setting, group, row};
use crate::chat::store::{EffortChoice, HarnessKind};
use crate::chat::ui::brand::{Harness, display_model_name};
use crate::chat::ui::harness_picker::{
    HarnessPill, OnRetry, PickerBody, Picks, content, effort_label, harness_kind,
    model_matches_query,
};
use crate::provider_store::{ProviderStatus, ProviderStore, model_preference};
use crate::settings_store::SettingsStore;
use crate::ui::{radius, size, space};

/// The default model's field and its popup.
pub(super) struct DefaultModelPicker {
    settings: Entity<SettingsStore>,
    providers: Entity<ProviderStore>,
    open: bool,
    /// The provider whose models the popup lists, once one was turned to.
    /// Looking through a provider's models picks nothing.
    shown: Option<HarnessKind>,
    search: Entity<InputState>,
    focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl DefaultModelPicker {
    pub(super) fn new(
        settings: Entity<SettingsStore>,
        providers: Entity<ProviderStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models..."));
        let subscriptions = [
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe(&settings, |_, _, cx| cx.notify()),
            cx.observe(&providers, |_, _, cx| cx.notify()),
        ];
        Self {
            settings,
            providers,
            open: false,
            shown: None,
            search,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// The saved default, with its provider.
    fn saved(&self, cx: &App) -> Option<(HarnessKind, DefaultChat)> {
        let default = self.settings.read(cx).settings().default_chat.clone()?;
        Some((HarnessKind::from_id(&default.provider)?, default))
    }

    /// The providers to choose from: the ones that are on and have an active
    /// plan.
    fn available(&self, cx: &App) -> Vec<Harness> {
        let providers = &self.settings.read(cx).settings().providers;
        let store = self.providers.read(cx);
        Harness::ALL
            .into_iter()
            .filter(|harness| {
                let kind = harness_kind(*harness);
                providers.enabled(kind.id()) && store.info(kind).status.is_usable()
            })
            .collect()
    }

    /// The provider whose models are listed: the one turned to, else the
    /// default's, else the first there is.
    fn listed(&self, available: &[Harness], cx: &App) -> Harness {
        self.shown
            .or_else(|| self.saved(cx).map(|(kind, _)| kind))
            .map(Harness::from)
            .filter(|harness| available.contains(harness))
            .or_else(|| available.first().copied())
            .unwrap_or(Harness::Claude)
    }

    /// Empties the search and reads the listed provider's models again, so
    /// the list is what its program offers right now.
    fn turn_to(&mut self, harness: Harness, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.providers
            .update(cx, |store, cx| store.refresh(harness_kind(harness), cx));
        cx.notify();
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.shown = None;
            let harness = self.listed(&self.available(cx), cx);
            self.turn_to(harness, window, cx);
            let search = self.search.read(cx).focus_handle(cx);
            window.focus(&search, cx);
        }
        cx.notify();
    }

    fn pick_model(&mut self, model: &ModelRef, cx: &mut Context<Self>) {
        let kind = harness_kind(self.listed(&self.available(cx), cx));
        self.settings.update(cx, |store, cx| {
            store.update_settings(cx, |settings| {
                save_model(settings, kind, model_preference(model));
            });
        });
    }

    fn pick_effort(&mut self, level: Option<String>, cx: &mut Context<Self>) {
        self.settings.update(cx, |store, cx| {
            store.update_settings(cx, |settings| {
                if let Some(default) = &mut settings.default_chat {
                    default.effort = level;
                }
            });
        });
    }

    /// Why the saved default isn't what new chats start on right now: in a
    /// word or two, and in full.
    fn problem(&self, cx: &App) -> Option<(&'static str, &'static str)> {
        let (kind, default) = self.saved(cx)?;
        let providers = &self.settings.read(cx).settings().providers;
        if !providers.enabled(kind.id()) {
            let why = "Its agent is turned off. Until it's on, you pick a model in each new chat.";
            return Some(("Turned off", why));
        }
        let info = self.providers.read(cx).info(kind);
        match info.status {
            ProviderStatus::NotInstalled => {
                return Some((
                    "Not installed",
                    "Its agent isn't installed on this computer. Until it is, you pick a model in \
                     each new chat.",
                ));
            }
            ProviderStatus::NoLogin => {
                return Some((
                    "No login detected",
                    "Its agent isn't signed in. Until it is, you pick a model in each new chat.",
                ));
            }
            ProviderStatus::SubscriptionEnded => {
                let why = "Its subscription ended. Until it's active again, you pick a model in \
                           each new chat.";
                return Some(("Not available", why));
            }
            _ => {}
        }
        if providers
            .get(kind.id())
            .disabled_models
            .contains(&default.model)
        {
            let why =
                "You turned this model off. Until it's on, you pick a model in each new chat.";
            return Some(("Turned off", why));
        }
        let gone = info.loaded
            && info.error.is_none()
            && !info.models.is_empty()
            && !info
                .models
                .iter()
                .any(|model| model_preference(model) == default.model);
        gone.then(|| {
            let why = "Its agent doesn't offer this model now. Until it does, you pick a model in \
                       each new chat.";
            ("Not available", why)
        })
    }

    /// The saved default in words: its model's name, and its effort.
    fn label(&self, saved: Option<&(HarnessKind, DefaultChat)>, cx: &App) -> SharedString {
        let Some((kind, default)) = saved else {
            return "None, pick in each chat".into();
        };
        let name = self
            .providers
            .read(cx)
            .info(*kind)
            .models
            .iter()
            .find(|model| model_preference(model) == default.model)
            .map(|model| display_model_name(&model.name))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| default.model.model_id.clone());
        match &default.effort {
            Some(effort) => format!("{name} · {}", effort_label(effort)).into(),
            None => name.into(),
        }
    }
}

/// Saves `model` as what new chats start on. The effort stays only while the
/// model does.
fn save_model(settings: &mut Settings, kind: HarnessKind, model: ProviderModelPreference) {
    let effort = settings
        .default_chat
        .take()
        .filter(|default| default.provider == kind.id() && default.model == model)
        .and_then(|default| default.effort);
    settings.default_chat = Some(DefaultChat {
        provider: kind.id().to_owned(),
        model,
        effort,
    });
}

impl Render for DefaultModelPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let saved = self.saved(cx);
        let available = self.available(cx);
        let harness = self.listed(&available, cx);
        let kind = harness_kind(harness);
        // The default, when it is one of the listed provider's models.
        let current = saved
            .as_ref()
            .filter(|(saved, _)| *saved == kind)
            .map(|(_, default)| default);
        let query = self.search.read(cx).value().trim().to_lowercase();
        let info = self.providers.read(cx).info(kind);
        let preference = self.settings.read(cx).settings().providers.get(kind.id());
        let models: Vec<ModelRef> = if !info.status.is_usable() {
            Vec::new()
        } else {
            info.listed_models(&preference, "")
                .into_iter()
                .filter(|model| {
                    !preference
                        .disabled_models
                        .contains(&model_preference(model))
                        && model_matches_query(model, &query)
                })
                .cloned()
                .collect()
        };
        let selected = current.and_then(|default| {
            models
                .iter()
                .position(|model| model_preference(model) == default.model)
        });
        let efforts = current.and_then(|default| {
            let model = ModelRef {
                provider_id: default.model.provider_id.clone(),
                model_id: default.model.model_id.clone(),
                name: String::new(),
            };
            Some(EffortChoice {
                levels: info.levels_for(&model)?.to_vec(),
                current: default.effort.clone(),
            })
        });
        let empty: SharedString = if !query.is_empty() {
            "No models match your search.".into()
        } else if info.status.is_unavailable() {
            match info.status {
                ProviderStatus::NotInstalled => {
                    format!("{} isn't installed on this computer.", kind.label()).into()
                }
                ProviderStatus::NoLogin => {
                    format!("No login detected for {}.", kind.label()).into()
                }
                _ => format!("{}'s subscription ended.", kind.label()).into(),
            }
        } else if info.loading {
            format!("Reading {}'s models…", kind.label()).into()
        } else if info.error.is_some() {
            format!("{}'s models couldn't be read.", kind.label()).into()
        } else {
            "No models offered.".into()
        };
        let retry = (query.is_empty() && !info.loading && info.status.is_usable()).then(|| {
            let providers = self.providers.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                providers.update(cx, |store, cx| store.refresh(kind, cx));
            }) as OnRetry
        });
        let body = PickerBody {
            search: self.search.clone(),
            available,
            harness,
            models,
            selected,
            staged: false,
            empty,
            retry,
            efforts,
            picked: current.is_some(),
            picks: Picks::to(
                cx.weak_entity(),
                |this: &mut Self, harness, window, cx| {
                    this.shown = Some(harness_kind(harness));
                    this.turn_to(harness, window, cx);
                },
                |this, model, _, cx| this.pick_model(&model, cx),
                |this, level, _, cx| this.pick_effort(level, cx),
            ),
        };
        let this = cx.weak_entity();
        Popover::new("default-model")
            // The row is the page's last, so the popup opens over it.
            .anchor(Anchor::BottomRight)
            .trigger_style(StyleRefinement::default().w_full())
            .offset(space::s1())
            .p_0()
            .rounded(radius::XL)
            .open(self.open)
            .track_focus(&self.focus)
            .on_open_change(move |open, window, cx| {
                this.update(cx, |this, cx| this.set_open(*open, window, cx))
                    .ok();
            })
            .trigger(HarnessPill {
                open: self.open,
                harness: saved.as_ref().map(|(kind, _)| Harness::from(*kind)),
                model: self.label(saved.as_ref(), cx),
                note: self.problem(cx).map(|(note, _)| note.into()),
                field: true,
            })
            .content(move |_, _, _| content(body.clone()))
    }
}

impl SettingsWindow {
    /// Reads the catalogs the default model is picked from. Tests seed them
    /// instead of starting the CLIs.
    pub(super) fn load_models(&mut self, cx: &mut Context<Self>) {
        if !cfg!(test) {
            self.provider_store
                .update(cx, |store, cx| store.ensure_loaded(cx));
        }
    }

    pub(super) fn chats_group(&self, cx: &mut Context<Self>) -> Div {
        let current = self.current(cx);
        let about = self.default_model.read(cx).problem(cx).map_or_else(
            || "The model and reasoning effort every new chat starts with.",
            |(_, why)| why,
        );
        group(
            "Chats",
            vec![
                row(
                    "Default model",
                    about,
                    self.with_reset(
                        "default-model",
                        current.default_chat.is_some(),
                        div()
                            .w(size::settings_model_field())
                            .child(self.default_model.clone()),
                        |settings| settings.default_chat = None,
                        cx,
                    ),
                ),
                self.switch_row(
                    Setting {
                        id: "steer-agents",
                        title: "Send messages while the agent works",
                        about: "It reads them between steps. Off, they wait until it's done.",
                        get: |settings| settings.steer_agents,
                        set: |settings, on| settings.steer_agents = on,
                    },
                    cx,
                ),
                self.switch_row(
                    Setting {
                        id: "summarize-switches",
                        title: "Sum up long chats when switching agents",
                        about: "The agent you leave writes the summary, which uses some of its \
                                tokens. Off, the next one gets the newest messages only.",
                        get: |settings| settings.summarize_switches,
                        set: |settings, on| settings.summarize_switches = on,
                    },
                    cx,
                ),
                self.switch_row(
                    Setting {
                        id: "unfold-steps",
                        title: "Show the agent's steps unfolded",
                        about: "The files it read, the commands it ran and so on. Off, they are \
                                folded into one line, and a click opens it.",
                        get: |settings| settings.unfold_steps,
                        set: |settings, on| settings.unfold_steps = on,
                    },
                    cx,
                ),
                self.switch_row(
                    Setting {
                        id: "wrap-code-blocks",
                        title: "Word wrap code blocks in chat",
                        about: "Long code lines break to fit the card width. Off, they stay on one \
                                line with a horizontal scrollbar.",
                        get: |settings| settings.wrap_code_blocks,
                        set: |settings, on| settings.wrap_code_blocks = on,
                    },
                    cx,
                ),
                self.switch_row(
                    Setting {
                        id: "wrap-tables",
                        title: "Word wrap tables in chat",
                        about: "Long cells break across lines to fit the table width. Off, each row \
                                stays on one line with a horizontal scrollbar.",
                        get: |settings| settings.wrap_tables,
                        set: |settings, on| settings.wrap_tables = on,
                    },
                    cx,
                ),
                self.switch_row(
                    Setting {
                        id: "warn-limits",
                        title: "Warn when a usage limit is near",
                        about: "A line in the chat, for every agent that reports it. You can hide \
                                it there until the limit resets. A limit you reach is always \
                                shown.",
                        get: |settings| settings.warn_limits,
                        set: |settings, on| {
                            settings.warn_limits = on;
                            // Turned on again, it shows the hidden ones too.
                            settings.hidden_limits.clear();
                        },
                    },
                    cx,
                ),
                self.switch_row(
                    Setting {
                        id: "mark-chats",
                        title: "Mark openAE chats in other apps",
                        about: "Chats started here get a title that begins with “openAE” in \
                                Claude Code, Codex, OpenCode and Grok Build. Off, openAE leaves the titles \
                                there alone.",
                        get: |settings| settings.mark_chats,
                        set: |settings, on| settings.mark_chats = on,
                    },
                    cx,
                ),
            ],
        )
    }
}
