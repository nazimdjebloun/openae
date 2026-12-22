//! Live updates: the relay as the account's push source.
//!
//! Turning them on signs in to the relay through the browser (the relay
//! learns who the user is from GitHub and keeps no GitHub token) and keeps
//! the relay's refresh token in the keychain. At every start with a GitHub
//! sign-in, a kept relay sign-in connects again by itself. Each repo's store
//! says which repo it shows ([`GitHubAccount::watch_repo`]); the relay sends
//! invalidations for those only. While the relay is live polling is a slow
//! safety net; when it drops, polling takes over again.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use forge::{RepoKey, SourceStatus};
use gpui_kit::prelude::*;
use gpui_kit::{Entity, EntityId, SharedString, Subscription, Task};
use host::log::LogErr as _;
use relay_client::{Credentials, RelayConfig, RelaySource, store};

use super::{AccountChanged, GitHubAccount};
use crate::github::forge_store::ForgeStore;

/// The relay this build talks to, when it has one. `OPENAE_RELAY_URL`
/// overrides it (a local relay while developing).
const RELAY_URL: Option<&str> = None;

/// How long the browser has to come back.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The relay's base URL, if live updates exist in this build.
pub fn relay_url() -> Option<String> {
    std::env::var("OPENAE_RELAY_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
        .or_else(|| RELAY_URL.map(str::to_owned))
        .map(|url| url.trim().trim_end_matches('/').to_owned())
}

/// Where live updates stand, for the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveStatus {
    /// This build has no relay.
    Unavailable,
    /// Off; `note` says why, after a failure.
    Off {
        /// Why, if not by choice.
        note: Option<SharedString>,
    },
    /// Waiting for the browser.
    SigningIn,
    /// On, and how the connection is doing.
    On(SourceStatus),
}

/// The account's live-update state.
#[derive(Default)]
pub(super) struct Live {
    signing_in: Option<(Task<()>, Arc<AtomicBool>)>,
    note: Option<SharedString>,
    /// The repo each store shows.
    watched: HashMap<EntityId, RepoKey>,
    watch_subscriptions: HashMap<EntityId, Subscription>,
    last_status: Option<SourceStatus>,
    status_poll: Option<Task<()>>,
}

impl GitHubAccount {
    /// Where live updates stand.
    pub fn live_status(&self) -> LiveStatus {
        if relay_url().is_none() {
            return LiveStatus::Unavailable;
        }
        if self.live.signing_in.is_some() {
            return LiveStatus::SigningIn;
        }
        match &self.source {
            Some(source) => LiveStatus::On(source.status()),
            None => LiveStatus::Off {
                note: self.live.note.clone(),
            },
        }
    }

    /// After a GitHub sign-in: connect with the kept relay sign-in, if any.
    pub(super) fn start_live(&mut self, cx: &mut Context<Self>) {
        let Some(relay) = relay_url() else {
            return;
        };
        if self.source.is_some() {
            return;
        }
        // A sign-in given for this run only (testing against a local relay).
        if let Ok(refresh_token) = std::env::var("OPENAE_RELAY_REFRESH_TOKEN") {
            let credentials = Credentials {
                refresh_token,
                login: String::new(),
                user_id: 0,
            };
            self.connect_relay(relay, credentials, false, cx);
            return;
        }
        let key = relay.clone();
        cx.spawn(async move |this, cx| {
            let kept = smol::unblock(move || store::load(&key)).await;
            this.update(cx, |this, cx| match kept {
                Ok(Some(credentials)) => this.connect_relay(relay, credentials, true, cx),
                Ok(None) => {}
                Err(note) => {
                    this.live.note = Some(note.into());
                    cx.emit(AccountChanged);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Signs in to the relay through the browser, then connects.
    pub fn turn_on_live(&mut self, cx: &mut Context<Self>) {
        let Some(relay) = relay_url() else {
            return;
        };
        if self.live.signing_in.is_some() {
            return;
        }
        let pending = match relay_client::begin_sign_in(&relay) {
            Ok(pending) => pending,
            Err(error) => {
                self.live.note = Some(error.to_string().into());
                cx.emit(AccountChanged);
                cx.notify();
                return;
            }
        };
        cx.open_url(&pending.url);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            let finished = smol::unblock(move || pending.finish(&stop, SIGN_IN_TIMEOUT)).await;
            this.update(cx, |this, cx| {
                this.live.signing_in = None;
                match finished {
                    Ok(tokens) => {
                        let credentials = Credentials {
                            refresh_token: tokens.refresh_token,
                            login: tokens.login,
                            user_id: tokens.user_id,
                        };
                        let (key, kept) = (relay.clone(), credentials.clone());
                        cx.background_spawn(async move {
                            store::save(&key, &kept).log_err("relay", "keep the sign-in");
                        })
                        .detach();
                        this.live.note = None;
                        this.connect_relay(relay, credentials, true, cx);
                    }
                    Err(error) => {
                        this.live.note = Some(error.to_string().into());
                    }
                }
                cx.emit(AccountChanged);
                cx.notify();
            })
            .ok();
        });
        self.live.signing_in = Some((task, cancel));
        cx.emit(AccountChanged);
        cx.notify();
    }

    /// Turns live updates off: ends the relay session and forgets it.
    pub fn turn_off_live(&mut self, cx: &mut Context<Self>) {
        if let Some((_, cancel)) = self.live.signing_in.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.drop_source();
        self.live.note = None;
        if let Some(relay) = relay_url() {
            cx.background_spawn(async move {
                if let Ok(Some(credentials)) = store::load(&relay) {
                    // The session ends by itself if this can't reach it.
                    relay_client::revoke(&relay, &credentials.refresh_token).ok();
                }
                store::delete(&relay).ok();
            })
            .detach();
        }
        cx.emit(AccountChanged);
        cx.notify();
    }

    /// Stops the connection but keeps the relay sign-in (signing out of
    /// GitHub, say).
    pub(super) fn drop_source(&mut self) {
        self.source = None;
        self._source_task = None;
        self.live.status_poll = None;
        self.live.last_status = None;
    }

    fn connect_relay(
        &mut self,
        relay: String,
        credentials: Credentials,
        persist: bool,
        cx: &mut Context<Self>,
    ) {
        let source = RelaySource::new(RelayConfig {
            relay,
            credentials,
            persist,
            client: concat!("openae/", env!("CARGO_PKG_VERSION")).to_owned(),
        });
        self.attach_source(Box::new(source), cx);
        self.push_watched();
        // The connection changes state on its own thread: look now and then.
        self.live.status_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(()) = this.update(cx, |this, cx| {
                    let status = this.source.as_ref().map(|source| source.status());
                    if status != this.live.last_status {
                        this.live.last_status = status;
                        cx.emit(AccountChanged);
                        cx.notify();
                    }
                }) else {
                    return;
                };
            }
        }));
    }

    /// Store `store` shows `key` (with its id) now, or nothing.
    pub fn watch_repo(
        &mut self,
        store: &Entity<ForgeStore>,
        key: Option<RepoKey>,
        cx: &mut Context<Self>,
    ) {
        let id = store.entity_id();
        match key.filter(|key| key.id.is_some()) {
            Some(key) => {
                self.live.watched.insert(id, key);
                self.live.watch_subscriptions.entry(id).or_insert_with(|| {
                    cx.observe_release(store, move |this, _, _| {
                        this.live.watched.remove(&id);
                        this.live.watch_subscriptions.remove(&id);
                        this.push_watched();
                    })
                });
            }
            None => {
                self.live.watched.remove(&id);
            }
        }
        self.push_watched();
    }

    fn push_watched(&mut self) {
        let Some(source) = &mut self.source else {
            return;
        };
        let mut repos: Vec<RepoKey> = Vec::new();
        for key in self.live.watched.values() {
            if !repos
                .iter()
                .any(|kept| kept.id == key.id && kept.host == key.host)
            {
                repos.push(key.clone());
            }
        }
        source.watch(repos);
    }
}
