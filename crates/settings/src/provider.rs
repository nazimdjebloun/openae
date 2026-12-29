//! What the user chose for each agent provider.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// One model a provider offers, stored as the pair that identifies it in the
/// harness catalog.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProviderModelPreference {
    /// The model provider the harness reports (for example `anthropic`).
    pub provider_id: String,
    /// The model's id on that provider.
    pub model_id: String,
}

/// What every new chat starts on: a provider, one of its models and,
/// optionally, a reasoning effort.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultChat {
    /// The stable provider id (`codex`, `claude`, `opencode`).
    pub provider: String,
    /// The model on that provider.
    pub model: ProviderModelPreference,
    /// The reasoning effort level, or `None` for the model's default.
    #[serde(default)]
    pub effort: Option<String>,
}

/// What the user chose for one agent provider: whether it is available, whether
/// openAE may read its usage, its default model, and the model list customizations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderPreference {
    /// Whether the provider can be picked for new chats and handoffs.
    pub enabled: bool,
    /// Whether the usage meter may read this provider's limits, cost and tokens.
    pub allow_usage: bool,
    /// Pass `--disable-telemetry` to Antigravity sessions openAE launches.
    /// Off by default, leaving Antigravity's account-level setting in charge.
    pub disable_telemetry: bool,
    /// Pass `--dangerously-skip-permissions` to new `agy acp` sessions openAE
    /// launches. Off by default.
    pub skip_permissions: bool,
    /// Allow agents of other providers to delegate tasks or chats to this
    /// provider. Off by default.
    pub allow_delegation: bool,
    /// The model new chats start on, or `None` for the provider's own default.
    pub model: Option<ProviderModelPreference>,
    /// The agent mode new chats start in, or `None` for the provider's default.
    pub mode: Option<String>,
    /// The permission mode new chats start in when the provider keeps it
    /// separate, or `None` for the one that never asks.
    pub permission: Option<String>,
    /// Models pinned to the top of the provider's model list.
    pub pinned_models: BTreeSet<ProviderModelPreference>,
    /// Models hidden from new chats and shown dimmed in the provider's list.
    pub disabled_models: BTreeSet<ProviderModelPreference>,
    /// The newest version the user didn't want, so it isn't offered again.
    pub skipped_update: Option<String>,
}

impl Default for ProviderPreference {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_usage: false,
            disable_telemetry: false,
            skip_permissions: false,
            allow_delegation: false,
            model: None,
            mode: None,
            permission: None,
            pinned_models: BTreeSet::new(),
            disabled_models: BTreeSet::new(),
            skipped_update: None,
        }
    }
}

/// Per-provider preferences keyed by the stable provider id (`codex`,
/// `claude`, `opencode`). A provider missing from the map keeps
/// [`ProviderPreference::default`], so new harnesses need no migration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProviderPreferences(pub BTreeMap<String, ProviderPreference>);

impl ProviderPreferences {
    /// The preference for `id`, or the defaults when none was saved yet.
    pub fn get(&self, id: &str) -> ProviderPreference {
        self.0.get(id).cloned().unwrap_or_default()
    }

    /// Whether the provider is available for new chats and handoffs.
    pub fn enabled(&self, id: &str) -> bool {
        self.get(id).enabled
    }

    /// Whether the usage meter may read this provider.
    pub fn usage_allowed(&self, id: &str) -> bool {
        self.0
            .get(id)
            .is_some_and(|preference| preference.enabled && preference.allow_usage)
    }

    /// The mutable entry for `id`, created with defaults when absent.
    pub fn preference_mut(&mut self, id: &str) -> &mut ProviderPreference {
        self.0.entry(id.to_owned()).or_default()
    }
}
