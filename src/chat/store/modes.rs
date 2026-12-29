//! Permission modes and reasoning effort: the settings each provider names
//! its own way.
//!
//! A mode belongs to the provider it was picked on. When a conversation
//! moves to another provider, the setting moves with it: back to what that
//! provider last used here, or else to its closest mode that allows no more
//! than the user had picked. What the chooser shows is always what the next
//! message runs with.

use agent::ModelEfforts;
use agent::events::permission_for_new_chats;

use super::helpers::model_ref_from_spec;
use super::*;

/// The permission modes a conversation can choose from right now.
#[derive(Clone, Debug, PartialEq)]
pub struct ModeChoice {
    /// The provider they belong to: the one the next message goes to.
    pub provider: HarnessKind,
    /// The provider's modes, its default first.
    pub modes: Vec<AgentKindRef>,
    /// The one the next message runs with.
    pub current: AgentKindRef,
}

/// The reasoning effort levels of the model the next message uses.
#[derive(Clone, Debug, PartialEq)]
pub struct EffortChoice {
    /// The levels' ids, lowest first.
    pub levels: Vec<String>,
    /// The level in use; `None` for the model's default.
    pub current: Option<String>,
}

impl ChatStore {
    /// The modes to offer for a conversation's next message, once its
    /// provider has said which it has.
    pub fn mode_choice(&self, conversation_id: &str) -> Option<ModeChoice> {
        let provider = self.next_provider(conversation_id);
        let modes = self.providers[provider].catalog.as_ref()?.agents.clone();
        let picked = if self.staged_provider(conversation_id).is_some() {
            self.mode_after_switch(conversation_id, provider)
        } else {
            self.current_mode(conversation_id)
                .or_else(|| self.mode_to_start_in(conversation_id)?)
        };
        let current = modes
            .iter()
            .find(|mode| Some(&mode.id) == picked.as_ref())
            // A mode the catalog doesn't list is still the one in use.
            .cloned()
            .or_else(|| {
                picked.map(|id| AgentKindRef {
                    name: id.clone(),
                    id,
                    description: String::new(),
                    access: None,
                })
            })
            .or_else(|| modes.first().cloned())?;
        Some(ModeChoice {
            provider,
            modes,
            current,
        })
    }

    /// Sets the mode the conversation's next message runs with. With a
    /// provider switch staged it is staged along with it; otherwise it takes
    /// effect right away, or when the first message creates the session.
    pub fn set_mode(&mut self, conversation_id: &str, mode: AgentKindRef, cx: &mut Context<Self>) {
        if self.staged_provider(conversation_id).is_some() {
            if let Some(pending) = self.chats.staged_mut(conversation_id) {
                pending.mode = Some(mode.id);
            }
            self.changed(cx);
            return;
        }
        let before = self.current_mode(conversation_id);
        if before.as_ref() == Some(&mode.id) {
            return;
        }
        // Remembered before the provider confirms, so a session that starts
        // meanwhile starts with it.
        self.store_mode(conversation_id, Some(&mode.id));
        self.changed(cx);
        let id = conversation_id.to_owned();
        let picked = mode.id.clone();
        self.change_session(
            conversation_id,
            move |harness, session| harness.set_agent(session, &mode),
            move |this, error, cx| {
                if this.current_mode(&id) == Some(picked) {
                    this.store_mode(&id, before.as_deref());
                }
                this.report(&id, "Couldn't change the permission mode", error, cx);
            },
            cx,
        );
    }

    /// The separate permission modes a conversation can choose from right
    /// now. Empty when the provider's modes already include permissions.
    pub fn permission_choice(&self, conversation_id: &str) -> Option<ModeChoice> {
        let provider = self.next_provider(conversation_id);
        let modes = self.providers[provider]
            .catalog
            .as_ref()?
            .permissions
            .clone();
        if modes.is_empty() {
            return None;
        }
        let picked = if self.staged_provider(conversation_id).is_some() {
            self.permission_after_switch(conversation_id, provider)
        } else {
            self.current_permission(conversation_id)
                .or_else(|| self.permission_to_start_in(conversation_id)?)
        };
        let current = modes
            .iter()
            .find(|mode| Some(&mode.id) == picked.as_ref())
            .cloned()
            .or_else(|| {
                picked.map(|id| AgentKindRef {
                    name: id.clone(),
                    id,
                    description: String::new(),
                    access: None,
                })
            })
            .or_else(|| modes.first().cloned())?;
        Some(ModeChoice {
            provider,
            modes,
            current,
        })
    }

    /// Sets the independent permission mode for the conversation's next
    /// message.
    pub fn set_permission(
        &mut self,
        conversation_id: &str,
        permission: AgentKindRef,
        cx: &mut Context<Self>,
    ) {
        if self.staged_provider(conversation_id).is_some() {
            if let Some(pending) = self.chats.staged_mut(conversation_id) {
                pending.permission = Some(permission.id);
            }
            self.changed(cx);
            return;
        }
        let before = self.current_permission(conversation_id);
        if before.as_ref() == Some(&permission.id) {
            return;
        }
        self.store_permission(conversation_id, Some(&permission.id));
        self.changed(cx);
        let id = conversation_id.to_owned();
        let picked = permission.id.clone();
        self.change_session(
            conversation_id,
            move |harness, session| harness.set_permission(session, &permission),
            move |this, error, cx| {
                if this.current_permission(&id) == Some(picked) {
                    this.store_permission(&id, before.as_deref());
                }
                this.report(&id, "Couldn't change the permission mode", error, cx);
            },
            cx,
        );
    }

    /// The model the next message runs on: the staged or current one, or the
    /// provider's own default while nothing is picked. `None` when the
    /// provider doesn't say what that is, or the user is still to pick one.
    pub fn next_model(&self, conversation_id: &str) -> Option<ModelRef> {
        if self.needs_model(conversation_id) {
            return None;
        }
        let provider = self.next_provider(conversation_id);
        let pending = self.pending_switch(conversation_id);
        let picked = match pending.and_then(|pending| pending.model.clone()) {
            Some(model) => Some(model),
            None if pending.is_some_and(|pending| pending.provider.is_some()) => {
                self.model_after_switch(conversation_id, provider)
            }
            None => self.active_model_of(conversation_id),
        };
        picked.or_else(|| {
            self.providers[provider]
                .catalog
                .as_ref()?
                .default_model
                .clone()
        })
    }

    /// The effort levels to offer for the next message's model, or `None`
    /// when it has none to choose from.
    pub fn effort_choice(&self, conversation_id: &str) -> Option<EffortChoice> {
        let provider = self.next_provider(conversation_id);
        let catalog = self.providers[provider].catalog.as_ref()?;
        let pending = self.pending_switch(conversation_id);
        let staged =
            pending.is_some_and(|pending| pending.provider.is_some() || pending.model.is_some());
        let model = self.next_model(conversation_id)?;
        let efforts: &ModelEfforts = catalog.efforts_for(&model)?;
        let current = if staged {
            pending.and_then(|pending| pending.effort.clone())
        } else {
            self.chats
                .live(conversation_id)
                .and_then(|live| live.effort.clone())
        };
        Some(EffortChoice {
            levels: efforts.levels.clone(),
            current: current.filter(|level| efforts.levels.contains(level)),
        })
    }

    /// The effort levels one model offers, whether or not it is the model in
    /// use. Read-only, for pickers that preview a model before staging it.
    pub fn model_efforts(&self, provider: HarnessKind, model: &ModelRef) -> Option<ModelEfforts> {
        self.providers[provider]
            .catalog
            .as_ref()?
            .efforts_for(model)
            .cloned()
    }

    /// Sets the reasoning effort of the next message; `None` for the model's
    /// default. Like a mode, it goes with a staged provider or model when
    /// there is one.
    pub fn set_effort(
        &mut self,
        conversation_id: &str,
        effort: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(pending) = self.chats.staged_mut(conversation_id)
            && !pending.is_empty()
        {
            pending.effort = effort;
            self.changed(cx);
            return;
        }
        let before = self
            .chats
            .live(conversation_id)
            .and_then(|live| live.effort.clone());
        if before == effort {
            return;
        }
        self.store_effort(conversation_id, effort.as_deref());
        self.changed(cx);
        let id = conversation_id.to_owned();
        let picked = effort.clone();
        self.change_session(
            conversation_id,
            move |harness, session| harness.set_effort(session, effort.as_deref()),
            move |this, error, cx| {
                let current = this.chats.live(&id).and_then(|live| live.effort.clone());
                if current == picked {
                    this.store_effort(&id, before.as_deref());
                }
                this.report(&id, "Couldn't change the reasoning effort", error, cx);
            },
            cx,
        );
    }

    /// Applies one setting to the conversation's session, connecting its
    /// provider first if needed. A conversation without a session yet has
    /// nothing to apply it to: the session is created with it.
    fn change_session(
        &mut self,
        conversation_id: &str,
        apply: impl FnOnce(&dyn Harness, &SessionRef) -> Result<(), HarnessError> + Send + 'static,
        failed: impl FnOnce(&mut Self, HarnessError, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.chats.live(conversation_id) else {
            return;
        };
        let Some(native) = live.native_session_id.clone() else {
            return;
        };
        let (folder, setup) = (live.folder.clone(), live.setup());
        let connected = self.connected(live.harness, cx);
        cx.spawn(async move |this, cx| {
            let result = match connected.recv().await {
                Ok(Ok(harness)) => {
                    smol::unblock(move || {
                        let session = SessionRef {
                            provider_session_id: native,
                        };
                        harness.attach(&session, &folder, &setup)?;
                        apply(harness.as_ref(), &session)
                    })
                    .await
                }
                Ok(Err(error)) => Err(HarnessError::Unreachable(error)),
                Err(_) => return,
            };
            if let Err(error) = result {
                this.update(cx, |this, cx| failed(this, error, cx)).ok();
            }
        })
        .detach();
    }

    /// The provider the next message goes to.
    pub(super) fn next_provider(&self, conversation_id: &str) -> HarnessKind {
        self.staged_provider(conversation_id)
            .unwrap_or_else(|| self.harness_of_conversation(conversation_id))
    }

    /// The mode id the conversation runs with, when one was picked or
    /// reported.
    fn current_mode(&self, conversation_id: &str) -> Option<String> {
        self.chats
            .live(conversation_id)
            .and_then(|live| live.agent.clone())
    }

    /// The mode the first message of a conversation starts its session in,
    /// when none was picked for it: the default from settings. The inner
    /// `None` leaves it to the provider, whose own default that is; the
    /// outer one means the conversation has started already, and keeps what
    /// it started with, or the provider's modes aren't known yet.
    pub(super) fn mode_to_start_in(&self, conversation_id: &str) -> Option<Option<String>> {
        let live = self.chats.live(conversation_id)?;
        let started = live.native_session_id.is_some() || !live.entries.is_empty();
        if started || live.agent.is_some() {
            return None;
        }
        let picked = self.provider_prefs.get(live.harness.id()).mode;
        let catalog = self.providers[live.harness].catalog.as_ref()?;
        Some(new_chat_mode(catalog, picked.as_deref()))
    }

    /// The independent permission mode id the conversation runs with.
    fn current_permission(&self, conversation_id: &str) -> Option<String> {
        self.chats
            .live(conversation_id)
            .and_then(|live| live.permission.clone())
    }

    /// The separate permission mode the first message starts its session in.
    pub(super) fn permission_to_start_in(&self, conversation_id: &str) -> Option<Option<String>> {
        let live = self.chats.live(conversation_id)?;
        let started = live.native_session_id.is_some() || !live.entries.is_empty();
        if started || live.permission.is_some() {
            return None;
        }
        let picked = self.provider_prefs.get(live.harness.id()).permission;
        let catalog = self.providers[live.harness].catalog.as_ref()?;
        Some(new_chat_permission(catalog, picked.as_deref()))
    }

    /// Whether the user let the conversation's agent do anything without
    /// asking.
    pub(super) fn allows_all(&self, conversation_id: &str) -> bool {
        let kind = self.harness_of_conversation(conversation_id);
        let Some(catalog) = self.providers[kind].catalog.as_ref() else {
            return false;
        };
        let access = self.picked_access(conversation_id).or_else(|| {
            combined_access(
                catalog,
                self.current_mode(conversation_id).as_deref(),
                self.current_permission(conversation_id).as_deref(),
            )
        });
        access == Some(ModeAccess::Full)
    }

    /// How much the conversation's picked modes allow. `None` when nothing
    /// was picked, or its provider can't say.
    pub(super) fn picked_access(&self, conversation_id: &str) -> Option<ModeAccess> {
        let kind = self.harness_of_conversation(conversation_id);
        let catalog = self.providers[kind].catalog.as_ref()?;
        if self.current_mode(conversation_id).is_none()
            && self.current_permission(conversation_id).is_none()
        {
            return None;
        }
        combined_access(
            catalog,
            self.current_mode(conversation_id).as_deref(),
            self.current_permission(conversation_id).as_deref(),
        )
    }

    /// The permission mode a conversation gets on `to`, when that provider
    /// has a separate permission axis.
    pub(super) fn permission_after_switch(
        &self,
        conversation_id: &str,
        to: HarnessKind,
    ) -> Option<String> {
        let catalog = self.providers[to].catalog.as_ref()?;
        if catalog.permissions.is_empty() {
            return None;
        }
        if let Some(pending) = self.pending_switch(conversation_id)
            && pending.provider == Some(to)
            && pending.permission.is_some()
        {
            return pending.permission.clone();
        }
        if let Some(earlier) = self
            .participation_of(conversation_id, to)
            .and_then(|participation| participation.permission.clone())
        {
            return Some(earlier);
        }
        let access = self.picked_access(conversation_id)?;
        catalog
            .permission_for_access(Some(access))
            .map(|permission| permission.id.clone())
    }

    /// The mode a conversation gets on `to`: the one staged for it, the one
    /// it last used there, or the closest to what it has now. `None` leaves
    /// the provider's default.
    pub(super) fn mode_after_switch(
        &self,
        conversation_id: &str,
        to: HarnessKind,
    ) -> Option<String> {
        if let Some(pending) = self.pending_switch(conversation_id)
            && pending.provider == Some(to)
            && pending.mode.is_some()
        {
            return pending.mode.clone();
        }
        if let Some(earlier) = self
            .participation_of(conversation_id, to)
            .and_then(|participation| participation.agent.clone())
        {
            return Some(earlier);
        }
        let access = self.picked_access(conversation_id)?;
        self.providers[to]
            .catalog
            .as_ref()?
            .mode_for_access(Some(access))
            .map(|mode| mode.id.clone())
    }

    /// The model a conversation gets on `to` when none is staged: the one it
    /// last used there, or the default from settings.
    pub(super) fn model_after_switch(
        &self,
        conversation_id: &str,
        to: HarnessKind,
    ) -> Option<ModelRef> {
        self.participation_of(conversation_id, to)
            .and_then(|participation| participation.model.as_ref())
            .map(model_ref_from_spec)
            .or_else(|| self.preferred_model(to))
    }

    pub(super) fn participation_of(
        &self,
        conversation_id: &str,
        kind: HarnessKind,
    ) -> Option<&ProviderParticipation> {
        self.row(conversation_id)?
            .participations
            .iter()
            .find(|participation| participation.provider_id == kind.id())
    }

    /// Records the active provider's mode, on screen and on disk.
    pub(super) fn store_mode(&mut self, conversation_id: &str, mode: Option<&str>) {
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.agent = mode.map(str::to_owned);
        }
        let (id, mode) = (conversation_id.to_owned(), mode.map(str::to_owned));
        let now = when::unix_now();
        self.db.write("store the permission mode", move |db| {
            db.set_conversation_agent(&id, mode.as_deref(), now)
        });
    }

    /// Records the active provider's separate permission mode, on screen and
    /// on disk.
    pub(super) fn store_permission(&mut self, conversation_id: &str, permission: Option<&str>) {
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.permission = permission.map(str::to_owned);
        }
        let (id, permission) = (conversation_id.to_owned(), permission.map(str::to_owned));
        let now = when::unix_now();
        self.db.write("store the permission mode", move |db| {
            db.set_conversation_permission(&id, permission.as_deref(), now)
        });
    }

    /// Records the active provider's effort, on screen and on disk.
    pub(super) fn store_effort(&mut self, conversation_id: &str, effort: Option<&str>) {
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.effort = effort.map(str::to_owned);
        }
        let (id, effort) = (conversation_id.to_owned(), effort.map(str::to_owned));
        let now = when::unix_now();
        self.db.write("store the reasoning effort", move |db| {
            db.set_conversation_effort(&id, effort.as_deref(), now)
        });
    }
}

/// The mode to start a new chat in. `None` when that is what the provider
/// starts in anyway: OpenCode's own configuration can name the agent.
pub(super) fn new_chat_mode(catalog: &Catalog, picked: Option<&str>) -> Option<String> {
    let mode =
        mode_for_new_chats_with_default(&catalog.agents, catalog.default_agent.as_deref(), picked)?;
    let own_default = catalog.agents.first().map(|first| &first.id) == Some(&mode.id);
    (picked.is_some() || !own_default).then(|| mode.id.clone())
}

/// The permission mode to start a new chat in.
pub(super) fn new_chat_permission(catalog: &Catalog, picked: Option<&str>) -> Option<String> {
    let permission = permission_for_new_chats(&catalog.permissions, picked)?;
    let own_default = catalog.permissions.first().map(|first| &first.id) == Some(&permission.id);
    (picked.is_some() || !own_default).then(|| permission.id.clone())
}

/// How much an agent mode and a separate permission mode together allow.
fn combined_access(
    catalog: &Catalog,
    agent: Option<&str>,
    permission: Option<&str>,
) -> Option<ModeAccess> {
    let agent = agent
        .and_then(|id| catalog.agents.iter().find(|mode| mode.id == id))
        .or_else(|| catalog.agents.first())?;
    if catalog.permissions.is_empty() {
        return agent.access;
    }
    let permission = permission
        .and_then(|id| catalog.permissions.iter().find(|mode| mode.id == id))
        .or_else(|| catalog.permissions.first())?;
    match (agent.access, permission.access) {
        (Some(agent), Some(permission)) => Some(agent.min(permission)),
        (Some(access), None) | (None, Some(access)) => Some(access),
        (None, None) => None,
    }
}
