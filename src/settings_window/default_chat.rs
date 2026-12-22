//! The General page's "New chats" group: the model every new chat starts on,
//! picked from what the providers offer now, and its reasoning effort.

use agent::events::ModelRef;
use gpui_kit::component::select::{
    Select, SelectGroup, SelectItem, SelectState, SearchableVec,
};
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, SharedString, Window, div};
use settings::{DefaultChat, ProviderModelPreference, Settings};

use super::SettingsWindow;
use super::controls::{group, stacked_row};
use crate::chat::store::HarnessKind;
use crate::chat::ui::harness_picker::effort_label;
use crate::provider_store::model_preference;
use crate::ui::{self, color, size, text};

/// What the dropdown picks: a provider and one of its models.
pub(super) type ModelChoice = (HarnessKind, ProviderModelPreference);

/// One model in the dropdown.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ModelOption {
    value: ModelChoice,
    title: SharedString,
}

impl SelectItem for ModelOption {
    type Value = ModelChoice;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    /// The closed dropdown says whose model it is too.
    fn display_title(&self) -> Option<AnyElement> {
        Some(format!("{} · {}", self.value.0.label(), self.title).into_any_element())
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }

    fn matches(&self, query: &str) -> bool {
        format!(
            "{} {} {}",
            self.value.0.label(),
            self.title,
            self.value.1.model_id
        )
        .to_lowercase()
        .contains(&query.to_lowercase())
    }
}

pub(super) type ModelItems = SearchableVec<SelectGroup<ModelOption>>;

/// The dropdown's state.
pub(super) type ModelSelect = SelectState<ModelItems>;

/// The saved default as the dropdown's value.
fn saved_choice(default: Option<&DefaultChat>) -> Option<ModelChoice> {
    let default = default?;
    Some((
        HarnessKind::from_id(&default.provider)?,
        default.model.clone(),
    ))
}

/// Saves `choice` as what new chats start on. The effort stays only while the
/// model does.
pub(super) fn pick_model(settings: &mut Settings, choice: Option<ModelChoice>) {
    settings.default_chat = choice.map(|(kind, model)| {
        let effort = settings
            .default_chat
            .as_ref()
            .filter(|default| default.provider == kind.id() && default.model == model)
            .and_then(|default| default.effort.clone());
        DefaultChat {
            provider: kind.id().to_owned(),
            model,
            effort,
        }
    });
}

impl SettingsWindow {
    /// Every model that can be the default, by provider. The saved one is
    /// listed even before its catalog is read, so it always shows.
    fn model_options(&self, cx: &App) -> Vec<(HarnessKind, Vec<ModelOption>)> {
        let current = self.current(cx);
        let saved = saved_choice(current.default_chat.as_ref());
        let providers = self.provider_store.read(cx);
        HarnessKind::ALL
            .into_iter()
            .filter(|kind| current.providers.enabled(kind.id()))
            .filter_map(|kind| {
                let info = providers.info(kind);
                let preference = current.providers.get(kind.id());
                let mut options: Vec<ModelOption> = info
                    .listed_models(&preference, "")
                    .into_iter()
                    .filter(|model| {
                        !preference
                            .disabled_models
                            .contains(&model_preference(model))
                    })
                    .map(|model| ModelOption {
                        value: (kind, model_preference(model)),
                        title: info.model_label(model),
                    })
                    .collect();
                if let Some((_, model)) = saved.as_ref().filter(|(saved, _)| *saved == kind)
                    && !options.iter().any(|option| &option.value.1 == model)
                {
                    options.insert(
                        0,
                        ModelOption {
                            value: (kind, model.clone()),
                            title: model.model_id.clone().into(),
                        },
                    );
                }
                (!options.is_empty()).then_some((kind, options))
            })
            .collect()
    }

    /// Keeps the dropdown in step with the catalogs and the saved choice.
    pub(super) fn sync_default_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.model_options(cx);
        let saved = saved_choice(self.current(cx).default_chat.as_ref());
        let changed = options != self.default_model_options;
        if changed {
            let items: ModelItems = SearchableVec::new(
                options
                    .iter()
                    .map(|(kind, models)| {
                        SelectGroup::new(kind.label()).items(models.iter().cloned())
                    })
                    .collect::<Vec<_>>(),
            );
            self.default_model_options = options;
            self.default_model
                .update(cx, |select, cx| select.set_items(items, window, cx));
        }
        if changed || self.default_model.read(cx).selected_value() != saved.as_ref() {
            self.default_model.update(cx, |select, cx| match &saved {
                Some(choice) => select.set_selected_value(choice, window, cx),
                None => select.set_selected_index(None, window, cx),
            });
        }
    }

    /// Reads the catalogs the dropdown offers. Tests seed them instead of
    /// starting the CLIs.
    pub(super) fn load_models(&mut self, cx: &mut Context<Self>) {
        if !cfg!(test) {
            self.provider_store
                .update(cx, |store, cx| store.ensure_loaded(cx));
        }
    }

    pub(super) fn new_chats_group(&self, cx: &mut Context<Self>) -> Div {
        let default = self.current(cx).default_chat;
        let select = div().w(size::settings_model_field()).max_w_full().child(
            Select::new(&self.default_model)
                .small()
                .cleanable(true)
                .placeholder("Provider default")
                .search_placeholder("Search models"),
        );
        group(
            "New chats",
            vec![
                stacked_row(
                    "Default model",
                    "Every new chat starts on this model. With none, a chat starts on the provider's own default.",
                    h_flex().child(select),
                    self.store_reset(
                        "reset-default-model",
                        default.is_some(),
                        |settings| settings.default_chat = None,
                        cx,
                    ),
                ),
                stacked_row(
                    "Reasoning effort",
                    "How hard the default model thinks before it answers.",
                    self.effort_control(default.as_ref(), cx),
                    self.store_reset(
                        "reset-default-effort",
                        default
                            .as_ref()
                            .is_some_and(|default| default.effort.is_some()),
                        |settings| {
                            if let Some(default) = &mut settings.default_chat {
                                default.effort = None;
                            }
                        },
                        cx,
                    ),
                ),
            ],
        )
    }

    /// The default model's effort levels, or why there are none to pick.
    fn effort_control(&self, default: Option<&DefaultChat>, cx: &mut Context<Self>) -> AnyElement {
        let note = |words: &'static str| {
            div()
                .text_size(text::sm())
                .text_color(color::text_tertiary())
                .child(words)
                .into_any_element()
        };
        let Some((default, kind)) =
            default.and_then(|default| Some((default, HarnessKind::from_id(&default.provider)?)))
        else {
            return note("Pick a default model first.");
        };
        let info = self.provider_store.read(cx).info(kind);
        let model = ModelRef {
            provider_id: default.model.provider_id.clone(),
            model_id: default.model.model_id.clone(),
            name: String::new(),
        };
        let Some(levels) = info.levels_for(&model) else {
            return note(if info.loading {
                "Reading the model's effort levels…"
            } else {
                "This model has no effort levels to choose from."
            });
        };
        let levels: Vec<String> = levels.to_vec();
        let selected = default
            .effort
            .as_ref()
            .and_then(|effort| levels.iter().position(|level| level == effort))
            .map_or(0, |ix| ix + 1);
        // Owned, so `levels` is free to move into the click handler.
        let labels: Vec<String> = std::iter::once("Default".to_owned())
            .chain(levels.iter().map(|level| effort_label(level)))
            .collect();
        let settings = self.settings.clone();
        h_flex()
            .child(ui::segmented_control(
                labels
                    .into_iter()
                    .enumerate()
                    .map(|(ix, label)| ui::SegmentItem::new(("default-effort", ix), label)),
                selected,
                false,
                move |ix, _, cx| {
                    let effort = ix.checked_sub(1).and_then(|ix| levels.get(ix)).cloned();
                    settings.update(cx, |store, cx| {
                        store.update_settings(cx, |settings| {
                            if let Some(default) = &mut settings.default_chat {
                                default.effort = effort;
                            }
                        });
                    });
                },
            ))
            .into_any_element()
    }
}
