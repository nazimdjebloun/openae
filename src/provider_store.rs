//! The live details of the four agent providers, shared app-wide: who each
//! local CLI is signed in as and which models its harness currently offers.
//!
//! The settings window reads this store for the Providers page. Nothing is
//! started until the page first asks for the data; each provider is loaded on
//! a background thread so opening the page never blocks on a CLI.

use agent::events::{
    AgentKindRef, Catalog, ModelEfforts, ModelRef, mode_for_new_chats_with_default,
    permission_for_new_chats,
};
use agent::{HarnessOptions, ProviderAccount};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, SharedString};
use settings::{ProviderModelPreference, ProviderPreference};

use crate::chat::store::HarnessKind;

/// The dropdown entry that leaves a provider on its own default model.
pub const PROVIDER_DEFAULT_MODEL: &str = "Provider default";

/// Whether a provider can be used right now, and why not when it can't.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProviderStatus {
    /// Its account and installation haven't been read yet.
    #[default]
    Checking,
    /// Installed, signed in, and its plan is active.
    Ready,
    /// Its program isn't on this computer.
    NotInstalled,
    /// Installed, but no sign-in was found.
    NoLogin,
    /// Signed in, but its subscription has ended.
    SubscriptionEnded,
}

impl ProviderStatus {
    /// Whether the provider can be used in chats and the model pickers.
    pub fn is_usable(self) -> bool {
        matches!(self, Self::Ready)
    }

    /// Whether the provider is known to be unusable right now.
    pub fn is_unavailable(self) -> bool {
        matches!(
            self,
            Self::NotInstalled | Self::NoLogin | Self::SubscriptionEnded
        )
    }

    /// The short status shown beside a card that isn't ready.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Checking | Self::Ready => None,
            Self::NotInstalled => Some("Not installed"),
            Self::NoLogin => Some("No login detected"),
            Self::SubscriptionEnded => Some("Subscription ended"),
        }
    }
}

/// What one provider's card shows, and how far loading it has got.
#[derive(Clone, Debug, Default)]
pub struct ProviderInfo {
    /// Whether the provider is installed, signed in and its plan active.
    pub status: ProviderStatus,
    /// The account the local CLI is signed in with.
    pub account: ProviderAccount,
    /// The models the provider's harness currently offers.
    pub models: Vec<ModelRef>,
    /// The effort levels of the models that have them.
    pub efforts: Vec<ModelEfforts>,
    /// The agent modes the provider currently offers, its own default first.
    pub modes: Vec<AgentKindRef>,
    /// The provider's own reported default mode id, when it has one.
    pub default_agent: Option<String>,
    /// The separate permission modes it offers, when it has a second axis.
    pub permissions: Vec<AgentKindRef>,
    /// A load is running right now.
    pub loading: bool,
    /// At least one load finished, so the page need not load it again.
    pub loaded: bool,
    /// Why the last catalog read failed, while earlier models (if any) stay.
    pub error: Option<SharedString>,
}

impl ProviderInfo {
    /// The text of one model row. Duplicate display names keep their provider
    /// so every row stays distinct.
    pub fn model_label(&self, model: &ModelRef) -> SharedString {
        let base = model_base_name(model);
        let duplicates = self
            .models
            .iter()
            .filter(|other| model_base_name(other) == base)
            .count()
            > 1;
        if duplicates {
            format!("{base} · {}", model.provider_id).into()
        } else {
            base.to_owned().into()
        }
    }

    /// The models shown for a search query, pinned first and disabled last.
    /// Pinned and disabled choices survive across refreshes by their catalog
    /// identity, so the stable sort is the only ordering applied.
    pub fn listed_models<'a>(
        &'a self,
        preference: &ProviderPreference,
        query: &str,
    ) -> Vec<&'a ModelRef> {
        let query = query.trim().to_lowercase();
        let mut models: Vec<&ModelRef> = self
            .models
            .iter()
            .filter(|model| {
                query.is_empty()
                    || model.name.to_lowercase().contains(&query)
                    || model.model_id.to_lowercase().contains(&query)
                    || model.provider_id.to_lowercase().contains(&query)
            })
            .collect();
        models.sort_by_key(|model| {
            let key = model_preference(model);
            (
                preference.disabled_models.contains(&key),
                !preference.pinned_models.contains(&key),
            )
        });
        models
    }

    /// The effort levels `model` accepts, or `None` when it has none.
    pub fn levels_for(&self, model: &ModelRef) -> Option<&[String]> {
        self.efforts
            .iter()
            .find(|efforts| {
                efforts.provider_id == model.provider_id && efforts.model_id == model.model_id
            })
            .map(|efforts| efforts.levels.as_slice())
            .filter(|levels| !levels.is_empty())
    }

    /// The agent mode new chats start in, once the provider said which it has.
    pub fn default_mode(&self, preference: &ProviderPreference) -> Option<&AgentKindRef> {
        mode_for_new_chats_with_default(
            &self.modes,
            self.default_agent.as_deref(),
            preference.mode.as_deref(),
        )
    }

    /// The separate permission mode new chats start in.
    pub fn default_permission(&self, preference: &ProviderPreference) -> Option<&AgentKindRef> {
        permission_for_new_chats(&self.permissions, preference.permission.as_deref())
    }

    /// The label for the default-model row: the chosen model's display name,
    /// the provider's own default, or a saved id whose model is no longer
    /// offered.
    pub fn default_label(&self, preference: &ProviderPreference) -> SharedString {
        let Some(choice) = &preference.model else {
            return SharedString::from(PROVIDER_DEFAULT_MODEL);
        };
        self.models
            .iter()
            .find(|model| {
                model.provider_id == choice.provider_id && model.model_id == choice.model_id
            })
            .map(|model| self.model_label(model))
            .unwrap_or_else(|| choice.model_id.clone().into())
    }
}

/// The stable settings key for one catalog model.
pub fn model_preference(model: &ModelRef) -> ProviderModelPreference {
    ProviderModelPreference {
        provider_id: model.provider_id.clone(),
        model_id: model.model_id.clone(),
    }
}

fn model_base_name(model: &ModelRef) -> &str {
    let name = model.name.trim();
    if name.is_empty() {
        model.model_id.trim()
    } else {
        name
    }
}

struct ProviderLoad {
    status: ProviderStatus,
    account: ProviderAccount,
    catalog: Result<Catalog, String>,
}

fn status_of(installed: bool, account: &ProviderAccount) -> ProviderStatus {
    if !installed {
        ProviderStatus::NotInstalled
    } else if account.plan_ended {
        ProviderStatus::SubscriptionEnded
    } else if !account.logged_in {
        ProviderStatus::NoLogin
    } else {
        ProviderStatus::Ready
    }
}

/// The app-wide provider store, created and loaded on first use.
pub struct ProviderStore {
    providers: [ProviderInfo; HarnessKind::ALL.len()],
    options: [HarnessOptions; HarnessKind::ALL.len()],
}

struct GlobalProviders(Entity<ProviderStore>);
impl Global for GlobalProviders {}

impl ProviderStore {
    /// The shared store; opening the Providers page loads it lazily.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(global) = cx.try_global::<GlobalProviders>() {
            return global.0.clone();
        }
        let store = cx.new(|_| Self {
            providers: std::array::from_fn(|_| ProviderInfo::default()),
            options: std::array::from_fn(|_| HarnessOptions::default()),
        });
        cx.set_global(GlobalProviders(store.clone()));
        store
    }

    /// The current details for `kind`.
    pub fn info(&self, kind: HarnessKind) -> &ProviderInfo {
        &self.providers[index(kind)]
    }

    /// Loads every provider that has not been read yet.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        for kind in HarnessKind::ALL {
            if !self.providers[index(kind)].loaded {
                self.load(kind, cx);
            }
        }
    }

    /// Re-reads every provider's account and model catalog.
    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        for kind in HarnessKind::ALL {
            self.load(kind, cx);
        }
    }

    /// A provider's program was updated: its models may be others now. Left
    /// alone when nobody has looked at them yet.
    pub(crate) fn program_changed(kind: HarnessKind, cx: &mut App) {
        let Some(store) = cx.try_global::<GlobalProviders>().map(|it| it.0.clone()) else {
            return;
        };
        store.update(cx, |store, cx| {
            if store.info(kind).loaded {
                store.load(kind, cx);
            }
        });
    }

    /// Updates one provider's launch options used when starting harnesses for
    /// catalog reads.
    pub fn set_options(&mut self, kind: HarnessKind, options: HarnessOptions) {
        self.options[index(kind)] = options;
    }

    /// Copies the official Antigravity modes/default learned from a chat
    /// session into the provider card, so Settings shows ACP's real list
    /// before the next CLI catalog read. Falls back to the known modes when
    /// the cache is empty (first run, account change, or upgraded CLI).
    pub fn refresh_antigravity_modes(&mut self, cx: &mut Context<Self>) {
        let info = &mut self.providers[index(HarnessKind::Antigravity)];
        let (modes, default_agent) = match agent::antigravity::learned_modes() {
            Some((modes, default_agent)) => (modes, default_agent),
            None => (
                agent::antigravity::fallback_modes(),
                Some("default".to_string()),
            ),
        };
        let mut changed = info.modes != modes;
        info.modes = modes;
        if let Some(default_agent) = default_agent
            && info.default_agent != Some(default_agent.clone())
        {
            info.default_agent = Some(default_agent);
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    /// Called when a chat session learns Antigravity's official modes, so an
    /// already open Settings card updates live.
    pub(crate) fn antigravity_modes_learned(cx: &mut App) {
        let Some(store) = cx.try_global::<GlobalProviders>().map(|it| it.0.clone()) else {
            return;
        };
        store.update(cx, |store, cx| store.refresh_antigravity_modes(cx));
    }

    /// Re-reads one provider's account and model catalog.
    pub fn refresh(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        self.load(kind, cx);
    }

    fn load(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let ix = index(kind);
        let info = &mut self.providers[ix];
        if info.loading {
            return;
        }
        info.loading = true;
        info.error = None;
        cx.notify();
        let options = self.options[ix];
        let previous_account = self.providers[ix].loaded.then(|| {
            (
                self.providers[ix].account.email.clone(),
                self.providers[ix].account.logged_in,
            )
        });
        cx.spawn(async move |this, cx| {
            let loaded =
                smol::unblock(move || load_provider(kind, options, previous_account)).await;
            this.update(cx, |this, cx| {
                let info = &mut this.providers[ix];
                info.status = loaded.status;
                info.account = loaded.account;
                info.loading = false;
                info.loaded = true;
                match loaded.catalog {
                    Ok(catalog) => {
                        info.models = catalog.models;
                        info.efforts = catalog.efforts;
                        info.modes = catalog.agents;
                        info.default_agent = catalog.default_agent;
                        info.permissions = catalog.permissions;
                        info.error = None;
                    }
                    Err(error) => {
                        info.error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Seeds one provider without starting a CLI; for headless UI tests.
    #[cfg(test)]
    pub fn seed_for_test(
        &mut self,
        kind: HarnessKind,
        account: ProviderAccount,
        models: Vec<ModelRef>,
    ) {
        let status = status_of(true, &account);
        self.providers[index(kind)] = ProviderInfo {
            status,
            account,
            models,
            efforts: Vec::new(),
            modes: Vec::new(),
            default_agent: None,
            permissions: Vec::new(),
            loading: false,
            loaded: true,
            error: None,
        };
    }
}

fn index(kind: HarnessKind) -> usize {
    HarnessKind::ALL
        .iter()
        .position(|candidate| *candidate == kind)
        .unwrap_or(0)
}

#[cfg(not(test))]
fn load_provider(
    kind: HarnessKind,
    options: HarnessOptions,
    previous_account: Option<(Option<String>, bool)>,
) -> ProviderLoad {
    let installed = host::process::find_program(kind.agent().program()).is_some();
    let account = match kind {
        HarnessKind::Claude => agent::account::claude_account(),
        HarnessKind::OpenCode => agent::account::opencode_account(),
        HarnessKind::Codex => agent::account::codex_account(),
        HarnessKind::Grok => agent::account::grok_account(),
        HarnessKind::Antigravity => agent::account::antigravity_account(),
    };
    if kind == HarnessKind::Antigravity
        && let Some((email, logged_in)) = previous_account
        && (email != account.email || logged_in != account.logged_in)
    {
        agent::antigravity::clear_learned_modes();
    }
    let status = status_of(installed, &account);
    let catalog = kind
        .start(None, options)
        .and_then(|harness| harness.catalog(None))
        .map_err(|error| error.to_string());
    ProviderLoad {
        status,
        account,
        catalog,
    }
}

/// Tests never start real CLIs; they seed the providers they show.
#[cfg(test)]
fn load_provider(
    _kind: HarnessKind,
    _options: HarnessOptions,
    _previous_account: Option<(Option<String>, bool)>,
) -> ProviderLoad {
    let account = ProviderAccount {
        logged_in: true,
        ..ProviderAccount::default()
    };
    ProviderLoad {
        status: ProviderStatus::Ready,
        account,
        catalog: Ok(Catalog::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(provider_id: &str, model_id: &str, name: &str) -> ModelRef {
        ModelRef {
            provider_id: provider_id.into(),
            model_id: model_id.into(),
            name: name.into(),
        }
    }

    #[test]
    fn labels_keep_duplicate_names_distinct() {
        let info = ProviderInfo {
            models: vec![
                model("anthropic", "sonnet", "Sonnet"),
                model("bedrock", "sonnet", "Sonnet"),
                model("anthropic", "opus", "Opus"),
            ],
            ..ProviderInfo::default()
        };
        let labels: Vec<String> = info
            .models
            .iter()
            .map(|model| info.model_label(model).to_string())
            .collect();
        assert_eq!(
            labels,
            vec!["Sonnet · anthropic", "Sonnet · bedrock", "Opus"]
        );
    }

    #[test]
    fn default_label_falls_back_to_the_saved_id_when_the_model_is_gone() {
        let info = ProviderInfo {
            models: vec![model("anthropic", "sonnet", "Sonnet")],
            ..ProviderInfo::default()
        };
        assert_eq!(
            info.default_label(&ProviderPreference::default()),
            PROVIDER_DEFAULT_MODEL
        );
        let mut preference = ProviderPreference {
            model: Some(model_preference(&model("anthropic", "sonnet", "Sonnet"))),
            ..ProviderPreference::default()
        };
        assert_eq!(info.default_label(&preference), "Sonnet");
        preference.model = Some(model_preference(&model("anthropic", "gone", "Gone")));
        assert_eq!(info.default_label(&preference), "gone");
    }

    #[test]
    fn status_distinguishes_missing_login_and_ended_plan() {
        let ready = ProviderAccount {
            logged_in: true,
            ..ProviderAccount::default()
        };
        assert_eq!(status_of(false, &ready), ProviderStatus::NotInstalled);
        assert_eq!(
            status_of(true, &ProviderAccount::default()),
            ProviderStatus::NoLogin
        );
        assert_eq!(
            status_of(
                true,
                &ProviderAccount {
                    plan_ended: true,
                    ..ready.clone()
                }
            ),
            ProviderStatus::SubscriptionEnded
        );
        assert_eq!(status_of(true, &ready), ProviderStatus::Ready);
    }

    #[test]
    fn listed_models_puts_pinned_first_disabled_last_and_searches() {
        let opus = model("anthropic", "opus", "Opus");
        let sonnet = model("anthropic", "sonnet", "Sonnet");
        let haiku = model("anthropic", "haiku", "Haiku");
        let info = ProviderInfo {
            models: vec![opus.clone(), sonnet.clone(), haiku.clone()],
            ..ProviderInfo::default()
        };
        let mut preference = ProviderPreference::default();
        preference.pinned_models.insert(model_preference(&haiku));
        preference.disabled_models.insert(model_preference(&opus));

        let listed: Vec<&str> = info
            .listed_models(&preference, "")
            .iter()
            .map(|model| model.model_id.as_str())
            .collect();
        assert_eq!(listed, vec!["haiku", "sonnet", "opus"]);

        let searched: Vec<&str> = info
            .listed_models(&preference, "SON")
            .iter()
            .map(|model| model.model_id.as_str())
            .collect();
        assert_eq!(searched, vec!["sonnet"]);
        let by_provider: Vec<&str> = info
            .listed_models(&preference, "anthropic")
            .iter()
            .map(|model| model.model_id.as_str())
            .collect();
        assert_eq!(by_provider, vec!["haiku", "sonnet", "opus"]);
    }
}
