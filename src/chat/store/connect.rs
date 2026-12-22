//! Connecting providers and reading what they offer.

use super::*;

impl ChatStore {
    /// Applies provider switches and default models from settings. A disabled
    /// provider cannot be picked for new chats, handoffs or discovery; if it
    /// was where new chats started, the next enabled provider takes over.
    pub fn set_provider_prefs(&mut self, prefs: ProviderPreferences, cx: &mut Context<Self>) {
        if self.provider_prefs == prefs {
            return;
        }
        self.provider_prefs = prefs;
        if !self.provider_enabled(self.harness_kind)
            && let Some(next) = HarnessKind::ALL
                .into_iter()
                .find(|kind| self.provider_enabled(*kind))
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

    /// The default new chat, when there is one and its provider is on.
    pub(super) fn default_chat(&self) -> Option<(HarnessKind, settings::DefaultChat)> {
        let default = self.default_chat.clone()?;
        let kind = HarnessKind::from_id(&default.provider)?;
        self.provider_enabled(kind).then_some((kind, default))
    }

    /// Whether this provider is switched on in settings.
    pub fn provider_enabled(&self, kind: HarnessKind) -> bool {
        self.provider_prefs.enabled(kind.id())
    }

    /// The default model saved for a provider, when one was picked.
    pub(super) fn preferred_model(&self, kind: HarnessKind) -> Option<ModelRef> {
        let model: ProviderModelPreference = self.provider_prefs.get(kind.id()).model?;
        Some(ModelRef {
            provider_id: model.provider_id,
            model_id: model.model_id,
            name: String::new(),
        })
    }

    /// Connects the active provider if it is not connected yet.
    pub fn ensure_connected(&mut self, cx: &mut Context<Self>) {
        self.ensure_provider_connected(self.harness_kind, cx);
    }

    /// Whether any provider is connected or about to be.
    pub(crate) fn has_connections(&self) -> bool {
        !self.harnesses.is_empty() || !self.connecting.is_empty()
    }

    /// Connects one provider if it is not connected yet: when it is first
    /// used, so that a project whose chats stay closed runs none. Errors surface in
    /// [`ChatStore::provider_error`] once they settle.
    pub fn ensure_provider_connected(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        if !self.provider_enabled(kind)
            || self.harnesses.contains_key(&kind)
            || self.connecting.contains(&kind)
        {
            return;
        }
        if let Some(wanted) = self.held.get_mut(&kind) {
            *wanted = true;
            return;
        }
        self.connecting.insert(kind);
        cx.notify();
        // Headless tests put their own providers in place; a real one is
        // never started for them.
        if cfg!(test) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let (tools, asks) = crate::agent_tools::toolbox();
            let (program, connected) = smol::unblock(move || {
                let program = host::process::program_stamp(kind.agent().program());
                (program, kind.start(Some(tools)))
            })
            .await;
            this.update(cx, |this, cx| {
                this.connecting.remove(&kind);
                match program {
                    Some(program) => this.programs.insert(kind, program),
                    None => this.programs.remove(&kind),
                };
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

    /// Why the active provider is unavailable, once known.
    pub fn connect_error(&self) -> Option<SharedString> {
        self.provider_error(self.harness_kind)
    }

    /// Why one provider is unavailable or its discovery failed.
    pub fn provider_error(&self, kind: HarnessKind) -> Option<SharedString> {
        self.errors.get(&kind).cloned()
    }

    /// Errors currently known, in provider order.
    pub fn errors(&self) -> Vec<(HarnessKind, SharedString)> {
        HarnessKind::ALL
            .into_iter()
            .filter_map(|kind| self.errors.get(&kind).cloned().map(|error| (kind, error)))
            .collect()
    }

    /// Whether one provider is connecting.
    pub fn connecting_provider(&self, kind: HarnessKind) -> bool {
        self.connecting.contains(&kind)
    }

    /// Whether one provider supports external session discovery, once its
    /// capabilities are known.
    #[cfg(test)]
    pub fn discovery_supported(&self, kind: HarnessKind) -> Option<bool> {
        self.capabilities
            .get(&kind)
            .map(|capabilities| capabilities.session_discovery)
    }

    pub(super) fn harness_for(&self, kind: HarnessKind) -> Option<Arc<dyn Harness>> {
        self.harnesses.get(&kind).cloned()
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
            self.connect_waiters.entry(kind).or_default().push(tx);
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
        self.harnesses.insert(kind, harness.clone());
        self.capabilities.insert(kind, capabilities);
        self.errors.remove(&kind);
        if capabilities.session_discovery {
            self.unsupported_discovery.remove(&kind);
        } else {
            self.unsupported_discovery.insert(kind);
            self.sessions_db
                .replace_discovered_sessions(
                    &self.project_root_string(),
                    kind.id(),
                    &[],
                    when::unix_now(),
                )
                .log_err("chat", "clear discovered sessions");
        }
        self.load_catalog(kind, cx);
        self.start_pump(kind, cx);
        for waiter in self.connect_waiters.remove(&kind).unwrap_or_default() {
            let _ = waiter.try_send(Ok(harness.clone()));
        }
        self.refresh_sessions(kind, cx);
        self.attach_live_on(kind, cx);
        self.reload_lists();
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
        for waiter in self.connect_waiters.remove(&kind).unwrap_or_default() {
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
        self.errors.insert(kind, error.into());
        if let Some(harness) = self.harnesses.remove(&kind) {
            retire(harness);
        }
        self.connecting.remove(&kind);
        self.changed(cx);
    }

    /// Reads the active provider's catalog once.
    pub(super) fn load_catalog(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let Some(harness) = self.harness_for(kind) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let read = smol::unblock(move || harness.catalog()).await;
            this.update(cx, |this, cx| {
                if let Some(catalog) =
                    read.log_err("chat", &format!("read what {} offers", kind.label()))
                {
                    this.catalogs.insert(kind, catalog);
                    this.changed(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The models a provider offers for pickers: disabled models are hidden,
    /// pinned models come first, and the rest keep the catalog's order.
    pub fn models_for(&self, kind: HarnessKind) -> Vec<ModelRef> {
        let preference = self.provider_prefs.get(kind.id());
        let mut models: Vec<ModelRef> = self
            .catalogs
            .get(&kind)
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
        if !self.harnesses.contains_key(&kind) {
            // Connecting reads it.
            return self.ensure_provider_connected(kind, cx);
        }
        self.load_catalog(kind, cx);
        // OpenCode's models come from its service, whichever program is
        // installed.
        if kind == HarnessKind::OpenCode {
            return;
        }
        let Some(started_from) = self.programs.get(&kind).cloned() else {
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
        self.connecting.contains(&kind)
            || self
                .live
                .values()
                .any(|live| live.harness == kind && live.working())
            || self
                .queued_sends
                .keys()
                .chain(&self.creating)
                .chain(&self.applying)
                .any(|id| self.live.get(id).is_none_or(|live| live.harness == kind))
    }

    /// Lets go of `kind` while its program is updated. What is sent
    /// meanwhile waits for [`Self::release_provider`]. The caller drops the harness
    /// away from the UI thread: that ends its processes.
    pub(crate) fn hold_provider(&mut self, kind: HarnessKind) -> Option<Arc<dyn Harness>> {
        self.outdated.remove(&kind);
        let harness = self.harnesses.remove(&kind);
        *self.held.entry(kind).or_default() |= harness.is_some();
        harness
    }

    /// Its service was stopped: only a message that waits for it is worth
    /// starting `kind` again.
    pub(crate) fn release_stopped(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let awaited = self.connect_waiters.contains_key(&kind)
            || self
                .queued_sends
                .keys()
                .any(|id| self.live.get(id).is_some_and(|live| live.harness == kind));
        if self.held.remove(&kind).is_some() && awaited {
            self.ensure_provider_connected(kind, cx);
        }
    }

    /// The update is over: connects `kind` again, on what is installed now,
    /// if it was in use or has been asked for since.
    pub(crate) fn release_provider(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        if self.held.remove(&kind) == Some(true) {
            self.ensure_provider_connected(kind, cx);
        }
    }

    /// Starts `kind` again on the program installed now, as soon as none of
    /// its replies is under way. Its chats carry on where they were.
    pub(crate) fn restart_when_idle(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        if self.harnesses.contains_key(&kind) {
            self.outdated.insert(kind);
            self.restart_outdated(cx);
        }
    }

    pub(super) fn restart_outdated(&mut self, cx: &mut Context<Self>) {
        let idle: Vec<HarnessKind> = self
            .outdated
            .iter()
            .copied()
            .filter(|kind| !self.busy_with(*kind))
            .collect();
        for kind in idle {
            self.outdated.remove(&kind);
            if let Some(harness) = self.harnesses.remove(&kind) {
                retire(harness);
            }
            self.ensure_provider_connected(kind, cx);
        }
    }

    /// Providers whose capabilities are known and do not support session
    /// discovery.
    pub fn unsupported_discovery(&self) -> impl Iterator<Item = HarnessKind> + '_ {
        self.unsupported_discovery.iter().copied()
    }
}

/// Lets go of a provider without making the window wait: closing one ends
/// its processes and threads.
pub(super) fn retire(harness: Arc<dyn Harness>) {
    std::thread::spawn(move || drop(harness));
}
