//! Connecting providers and reading what they offer.

use std::thread::JoinHandle;

use parking_lot::Mutex;

use super::*;

/// How far the models a provider offers are known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelsRead {
    /// They are being asked for.
    Reading,
    /// They couldn't be read.
    Failed,
    /// They are known, or nobody asked yet.
    Done,
}

impl ChatStore {
    /// Applies provider switches and default models from settings. A disabled
    /// provider cannot be picked for new chats, handoffs or discovery; if it
    /// was where new chats started, the next enabled provider takes over.
    pub fn set_provider_prefs(&mut self, prefs: ProviderPreferences, cx: &mut Context<Self>) {
        if self.provider_prefs == prefs {
            return;
        }
        let telemetry_changed = self
            .provider_prefs
            .get(HarnessKind::Antigravity.id())
            .disable_telemetry
            != prefs.get(HarnessKind::Antigravity.id()).disable_telemetry;
        self.provider_prefs = prefs;
        for kind in HarnessKind::ALL {
            if let Some(harness) = self.providers[kind].harness.as_ref() {
                harness.set_options(HarnessOptions {
                    disable_telemetry: self.provider_prefs.get(kind.id()).disable_telemetry,
                });
            }
        }
        if telemetry_changed && self.providers[HarnessKind::Antigravity].connected() {
            self.refresh_catalog(HarnessKind::Antigravity, cx);
        }
        if !self.provider_available(self.harness_kind)
            && let Some(next) = HarnessKind::ALL
                .into_iter()
                .find(|kind| self.provider_available(*kind))
        {
            self.harness_kind = next;
        }
        cx.notify();
        cx.emit(ChatEvent::Changed);
    }

    /// Takes the settings' choice of what new chats start on.
    pub fn set_default_chat(&mut self, default: Option<settings::DefaultChat>) {
        self.default_chat = default;
    }

    /// The default new chat, when there is one and its provider is on and
    /// can be used.
    pub(super) fn default_chat(&self) -> Option<(HarnessKind, settings::DefaultChat)> {
        let default = self.default_chat.clone()?;
        let kind = HarnessKind::from_id(&default.provider)?;
        self.provider_available(kind).then_some((kind, default))
    }

    /// Whether this provider is switched on in settings.
    pub fn provider_enabled(&self, kind: HarnessKind) -> bool {
        self.provider_prefs.enabled(kind.id())
    }

    /// Whether agents of other providers may delegate to `kind`.
    pub fn delegation_allowed(&self, kind: HarnessKind) -> bool {
        self.provider_prefs.get(kind.id()).allow_delegation
    }

    /// Why another agent may not delegate to `kind`, when it may not.
    pub fn delegation_unavailable(&self, kind: HarnessKind) -> Option<String> {
        if self.delegation_allowed(kind) {
            None
        } else {
            Some(format!(
                "Delegating to {} is turned off. Turn on “Allow other agents to delegate to {}” \
                 in Settings → Providers first.",
                kind.label(),
                kind.label()
            ))
        }
    }

    /// Whether the provider's paid subscription has ended. It remains signed
    /// in, but its models can't be used until a plan is active again.
    pub fn provider_plan_ended(&self, kind: HarnessKind) -> bool {
        self.providers[kind].plan_ended
    }

    /// Whether a provider can be used for new chats and in the model picker:
    /// switched on in settings and not known to have no active plan.
    pub fn provider_available(&self, kind: HarnessKind) -> bool {
        self.provider_enabled(kind) && !self.provider_plan_ended(kind)
    }

    /// Why a provider can't be used for something new, when it can't.
    pub fn provider_unavailable(&self, kind: HarnessKind) -> Option<String> {
        if self.provider_plan_ended(kind) {
            Some(format!("{}'s subscription ended.", kind.label()))
        } else if !self.provider_enabled(kind) {
            Some(format!("{} is switched off in settings.", kind.label()))
        } else {
            None
        }
    }

    /// Reads the local account files again, so a Claude subscription that
    /// ended or came back shows up without restarting. Runs off the UI thread.
    pub fn refresh_provider_accounts(&mut self, cx: &mut Context<Self>) {
        // Headless tests seed the ended flag themselves; they never read the
        // real account files.
        if cfg!(test) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let ended = smol::unblock(|| agent::account::claude_account().plan_ended).await;
            this.update(cx, |this, cx| {
                let provider = &mut this.providers[HarnessKind::Claude];
                if provider.plan_ended == ended {
                    return;
                }
                provider.plan_ended = ended;
                let needs_catalog = !ended && provider.catalog.is_none();
                if needs_catalog {
                    this.refresh_catalog(HarnessKind::Claude, cx);
                }
                this.changed(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The default model saved for a provider, when one was picked that it
    /// offers.
    pub(super) fn preferred_model(&self, kind: HarnessKind) -> Option<ModelRef> {
        let model: ProviderModelPreference = self.provider_prefs.get(kind.id()).model?;
        Some(ModelRef {
            provider_id: model.provider_id,
            model_id: model.model_id,
            name: String::new(),
        })
        .filter(|model| self.offers(kind, model))
    }

    /// Whether `model` can be picked on `kind`. Until the provider said what it
    /// offers, one that isn't switched off is taken to be there: openAE may
    /// be offline, or the provider still starting.
    pub(super) fn offers(&self, kind: HarnessKind, model: &ModelRef) -> bool {
        let key = ProviderModelPreference {
            provider_id: model.provider_id.clone(),
            model_id: model.model_id.clone(),
        };
        let switched_off = self.providers[kind].plan_ended
            || self
                .provider_prefs
                .0
                .get(kind.id())
                .is_some_and(|preference| {
                    !preference.enabled || preference.disabled_models.contains(&key)
                });
        let listed = match &self.providers[kind].catalog {
            // A list with nothing on it says nothing about one model.
            Some(catalog) if !catalog.models.is_empty() => {
                catalog.models.iter().any(|other| same_model(other, model))
            }
            _ => true,
        };
        !switched_off && listed
    }

    /// How far it is known which models `kind` offers.
    pub fn models_read(&self, kind: HarnessKind) -> ModelsRead {
        let provider = &self.providers[kind];
        if provider.connecting || provider.reading_catalog || provider.held.is_some() {
            ModelsRead::Reading
        } else if provider.catalog_failed || (!provider.connected() && provider.error.is_some()) {
            ModelsRead::Failed
        } else {
            ModelsRead::Done
        }
    }

    /// Connects the provider new chats start on, if a default says which one
    /// that is.
    pub fn ensure_connected(&mut self, cx: &mut Context<Self>) {
        if let Some((kind, _)) = self.default_chat() {
            self.ensure_provider_connected(kind, cx);
        }
    }

    /// Whether any provider is connected or about to be.
    pub(crate) fn has_connections(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.connected() || provider.connecting)
    }

    /// Connects one provider if it is not connected yet: when it is first
    /// used, so that a project whose chats stay closed runs none. Errors surface in
    /// [`ChatStore::provider_error`] once they settle.
    pub fn ensure_provider_connected(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        if !self.provider_enabled(kind)
            || self.providers[kind].connected()
            || self.providers[kind].connecting
        {
            return;
        }
        if let Some(wanted) = &mut self.providers[kind].held {
            *wanted = true;
            return;
        }
        self.providers[kind].connecting = true;
        cx.notify();
        // Headless tests put their own providers in place; a real one is
        // never started for them.
        if cfg!(test) {
            return;
        }
        let options = HarnessOptions {
            disable_telemetry: self.provider_prefs.get(kind.id()).disable_telemetry,
        };
        cx.spawn(async move |this, cx| {
            let (tools, asks) = crate::agent_tools::toolbox();
            let (program, connected) = smol::unblock(move || {
                let program = host::process::program_stamp(kind.agent().program());
                (program, kind.start(Some(tools), options))
            })
            .await;
            this.update(cx, |this, cx| {
                this.providers[kind].connecting = false;
                this.providers[kind].program = program;
                match connected {
                    Ok(harness) => {
                        crate::agent_tools::serve(kind, asks, cx);
                        this.connection_made(kind, harness, cx);
                    }
                    Err(error) => this.fail(kind, error.to_string(), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Why the provider new chats start on is unavailable, once known.
    pub fn connect_error(&self) -> Option<SharedString> {
        self.provider_error(self.default_provider())
    }

    /// Why one provider is unavailable or its discovery failed.
    pub fn provider_error(&self, kind: HarnessKind) -> Option<SharedString> {
        self.providers[kind].error.clone()
    }

    /// Errors currently known, in provider order.
    pub fn errors(&self) -> Vec<(HarnessKind, SharedString)> {
        HarnessKind::ALL
            .into_iter()
            .filter_map(|kind| self.provider_error(kind).map(|error| (kind, error)))
            .collect()
    }

    /// Whether one provider is connecting.
    pub fn connecting_provider(&self, kind: HarnessKind) -> bool {
        self.providers[kind].connecting
    }

    /// Whether one provider supports external session discovery, once its
    /// capabilities are known.
    #[cfg(test)]
    pub fn discovery_supported(&self, kind: HarnessKind) -> Option<bool> {
        self.providers[kind]
            .capabilities
            .map(|capabilities| capabilities.session_discovery)
    }

    pub(super) fn harness_for(&self, kind: HarnessKind) -> Option<Arc<dyn Harness>> {
        self.providers[kind].harness.clone()
    }

    /// The connected provider, once it is: right away when it already is,
    /// and otherwise when the one connection attempt everybody shares ends.
    pub(super) fn connected(
        &mut self,
        kind: HarnessKind,
        cx: &mut Context<Self>,
    ) -> smol::channel::Receiver<Result<Arc<dyn Harness>, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        if let Some(harness) = self.harness_for(kind) {
            let _ = tx.try_send(Ok(harness));
        } else if self.provider_enabled(kind) {
            self.providers[kind].waiters.push(tx);
            self.ensure_provider_connected(kind, cx);
        } else {
            let _ = tx.try_send(Err(format!("{} is switched off in settings", kind.label())));
        }
        rx
    }

    /// Installs a freshly connected provider: capabilities, catalog, event
    /// pump, discovery refresh, open conversations and whoever waited.
    pub(super) fn connection_made(
        &mut self,
        kind: HarnessKind,
        harness: Arc<dyn Harness>,
        cx: &mut Context<Self>,
    ) {
        let capabilities = harness.capabilities();
        self.providers[kind].harness = Some(harness.clone());
        self.providers[kind].capabilities = Some(capabilities);
        self.providers[kind].error = None;
        if !capabilities.session_discovery {
            let (project, now) = (self.project.clone(), when::unix_now());
            self.db.write("clear discovered sessions", move |db| {
                for (checkout, _) in db.folders(&project)? {
                    db.replace_discovered_sessions(checkout, kind.id(), &[], now)?;
                }
                Ok(())
            });
        }
        self.load_catalog(kind, cx);
        self.start_pump(kind, cx);
        for waiter in self.providers[kind].waiters.split_off(0) {
            let _ = waiter.try_send(Ok(harness.clone()));
        }
        self.refresh_sessions(kind, cx);
        self.attach_live_on(kind, cx);
        self.reload_lists(cx);
        self.flush_queued_sends(kind, cx);
        self.changed(cx);
    }

    /// A provider could not be connected. Messages that waited for it go
    /// back to their composers.
    pub(super) fn fail(&mut self, kind: HarnessKind, error: String, cx: &mut Context<Self>) {
        host::log::warn(
            "chat",
            format_args!("couldn't connect to {}: {error}", kind.label()),
        );
        for waiter in self.providers[kind].waiters.split_off(0) {
            let _ = waiter.try_send(Err(error.clone()));
        }
        let doing = format!("Couldn't connect to {}", kind.label());
        for (id, text) in self.take_queued(kind) {
            self.report(&id, &doing, &error, cx);
            self.return_text(&id, text, cx);
        }
        self.disconnect(kind, error, cx);
    }

    /// Forgets a provider's connection, so the next action makes a new one.
    pub(super) fn disconnect(&mut self, kind: HarnessKind, error: String, cx: &mut Context<Self>) {
        self.providers[kind].error = Some(error.into());
        if let Some(harness) = self.providers[kind].harness.take() {
            retire(harness);
        }
        self.providers[kind].connecting = false;
        self.changed(cx);
    }

    /// Reads the active provider's catalog once.
    pub(super) fn load_catalog(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let Some(harness) = self.harness_for(kind) else {
            return;
        };
        let root = self.root.clone();
        self.providers[kind].reading_catalog = true;
        cx.spawn(async move |this, cx| {
            let read = smol::unblock(move || harness.catalog(Some(&root))).await;
            this.update(cx, |this, cx| {
                let read = read.log_err("chat", &format!("read what {} offers", kind.label()));
                let provider = &mut this.providers[kind];
                provider.reading_catalog = false;
                provider.catalog_failed = read.is_none();
                if read.is_some() {
                    provider.catalog = read;
                }
                this.changed(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The models a provider offers for pickers: disabled models are hidden,
    /// pinned models come first, and the rest keep the catalog's order.
    pub fn models_for(&self, kind: HarnessKind) -> Vec<ModelRef> {
        if self.providers[kind].plan_ended {
            return Vec::new();
        }
        let preference = self.provider_prefs.get(kind.id());
        let mut models: Vec<ModelRef> = self.providers[kind]
            .catalog
            .as_ref()
            .map(|catalog| {
                catalog
                    .models
                    .iter()
                    .filter(|model| {
                        let key = ProviderModelPreference {
                            provider_id: model.provider_id.clone(),
                            model_id: model.model_id.clone(),
                        };
                        !preference.disabled_models.contains(&key)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        models.sort_by_key(|model| {
            let key = ProviderModelPreference {
                provider_id: model.provider_id.clone(),
                model_id: model.model_id.clone(),
            };
            !preference.pinned_models.contains(&key)
        });
        models
    }

    /// Re-reads one provider's catalog so the model picker has the models
    /// the CLI currently offers (account plan and model list can change).
    pub fn refresh_catalog(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        if !self.providers[kind].connected() {
            // Connecting reads it.
            return self.ensure_provider_connected(kind, cx);
        }
        self.load_catalog(kind, cx);
        // OpenCode's models come from its service, whichever program is
        // installed.
        if kind == HarnessKind::OpenCode {
            return;
        }
        let Some(started_from) = self.providers[kind].program.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let now =
                smol::unblock(move || host::process::program_stamp(kind.agent().program())).await;
            if now.is_some_and(|now| now != started_from) {
                this.update(cx, |this, cx| this.restart_when_idle(kind, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Whether something in this project works on `kind`, or is about to.
    pub(crate) fn busy_with(&self, kind: HarnessKind) -> bool {
        self.providers[kind].connecting || self.has_work_on(kind)
    }

    /// Whether `kind` works in a chat, or a message is on its way to it.
    pub(super) fn has_work_on(&self, kind: HarnessKind) -> bool {
        self.chats
            .lives()
            .any(|live| live.harness == kind && live.working())
            || self.chats.iter().any(|(id, chat)| {
                chat.sending() && self.chats.live(id).is_none_or(|live| live.harness == kind)
            })
    }

    /// Lets go of `kind` while its program is updated. What is sent
    /// meanwhile waits for [`Self::release_provider`]. The caller drops the harness
    /// away from the UI thread: that ends its processes.
    pub(crate) fn hold_provider(&mut self, kind: HarnessKind) -> Option<Arc<dyn Harness>> {
        self.providers[kind].outdated = false;
        let harness = self.providers[kind].harness.take();
        *self.providers[kind].held.get_or_insert_default() |= harness.is_some();
        harness
    }

    /// Its service was stopped: only a message that waits for it is worth
    /// starting `kind` again.
    pub(crate) fn release_stopped(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let awaited = !self.providers[kind].waiters.is_empty()
            || self.chats.iter().any(|(id, chat)| {
                chat.queued.is_some()
                    && self.chats.live(id).is_some_and(|live| live.harness == kind)
            });
        if self.providers[kind].held.take().is_some() && awaited {
            self.ensure_provider_connected(kind, cx);
        }
    }

    /// The update is over: connects `kind` again, on what is installed now,
    /// if it was in use or has been asked for since.
    pub(crate) fn release_provider(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        if self.providers[kind].held.take() == Some(true) {
            self.ensure_provider_connected(kind, cx);
        }
    }

    /// Starts `kind` again on the program installed now, as soon as none of
    /// its replies is under way. Its chats carry on where they were.
    pub(crate) fn restart_when_idle(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        if self.providers[kind].connected() {
            self.providers[kind].outdated = true;
            self.restart_outdated(cx);
        }
    }

    pub(super) fn restart_outdated(&mut self, cx: &mut Context<Self>) {
        for kind in HarnessKind::ALL {
            if !self.providers[kind].outdated || self.busy_with(kind) {
                continue;
            }
            self.providers[kind].outdated = false;
            if let Some(harness) = self.providers[kind].harness.take() {
                retire(harness);
            }
            self.ensure_provider_connected(kind, cx);
        }
    }

    /// Providers whose capabilities are known and do not support session
    /// discovery.
    pub fn unsupported_discovery(&self) -> impl Iterator<Item = HarnessKind> + '_ {
        HarnessKind::ALL
            .into_iter()
            .filter(|kind| self.providers[*kind].lacks_discovery())
    }
}

/// Lets go of a provider without making the window wait: closing one ends
/// its processes and threads.
pub(super) fn retire(harness: Arc<dyn Harness>) {
    end(harness, Vec::new());
}

/// What ends each thing `live` runs in the background.
pub(super) fn stop_handles(live: &LiveSession) -> Vec<String> {
    live.activities
        .iter()
        .filter(|activity| activity.status.is_active())
        .filter_map(|activity| activity.stop_handle.clone())
        .collect()
}

/// What a session is on: its turn, and what it runs in the background by
/// their stop handles.
pub(super) struct Work {
    pub(super) session: SessionRef,
    pub(super) background: Vec<String>,
}

/// The providers being let go of.
static ENDING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Like [`retire`], after ending `work`.
pub(super) fn end(harness: Arc<dyn Harness>, work: Vec<Work>) {
    let ending = std::thread::spawn(move || {
        std::thread::scope(|scope| {
            for work in &work {
                scope.spawn(|| harness.end_work(&work.session, &work.background));
            }
        });
        drop(harness);
    });
    let mut all = ENDING.lock();
    all.retain(|other| !other.is_finished());
    all.push(ending);
}

/// Waits until every provider let go of has ended.
pub(crate) fn wait_for_ends() {
    for ending in std::mem::take(&mut *ENDING.lock()) {
        // One that panicked is over too.
        let _ = ending.join();
    }
}
