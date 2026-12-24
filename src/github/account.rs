//! The signed-in GitHub account: one for the app, shared by every window
//! and repo, so switching projects doesn't sign out.
//!
//! The token lives in the OS keychain (`github::token`), read once at
//! start. Signing in is the device flow (a code entered at github.com) when
//! the build has a client id, or a personal access token. A refused token
//! signs out with a note, and local git keeps working throughout.
//!
//! It also keeps the notification inbox, which is the account's rather
//! than a repo's, and is where remote changes arrive: polling here and in
//! each repo's [`ForgeStore`](super::forge_store::ForgeStore), and later a
//! relay ([`GitHubAccount::attach_source`], set up by [`live`]). Either way
//! the change goes out as an [`Invalidation`] for the stores to act on.

mod live;

pub use live::LiveStatus;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use forge::{Fetched, Forge, ForgeError, Invalidation, Notification, RemoteEventSource};
use futures::StreamExt as _;
use github::auth::{self, DeviceCode, DeviceFlowError};
use github::token::{self, StoredToken, TokenKind};
use github::{DEFAULT_HOST, GitHub};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EventEmitter, Global, SharedString, Task};
use host::log::LogErr as _;

/// How often the inbox is read: GitHub asks clients for no more than once a
/// minute, and an unchanged inbox (an ETag match) costs nothing.
const INBOX_EVERY: Duration = Duration::from_secs(60);
/// With a relay live, polling is a safety net only.
const INBOX_EVERY_WITH_PUSH: Duration = Duration::from_secs(10 * 60);

/// How soon a saved sign-in that couldn't be checked is tried again,
/// doubling up to [`RETRY_MOST`].
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MOST: Duration = Duration::from_secs(60);

/// Where signing in stands.
#[derive(Debug, Clone)]
pub enum Connection {
    /// Reading the keychain at start.
    Loading,
    /// No account; `note` says why, after a failure or a refused token.
    SignedOut {
        /// Why, if not by choice.
        note: Option<SharedString>,
    },
    /// Asking GitHub for a code.
    Starting,
    /// The user is to enter `code` at `uri`.
    WaitingForCode {
        /// What the user types.
        code: SharedString,
        /// Where.
        uri: SharedString,
        /// When it stops working.
        expires_at: Instant,
    },
    /// Checking a token with GitHub.
    Validating,
    /// There is a saved sign-in, but GitHub can't be reached to check it.
    /// It is tried again on its own.
    Offline {
        /// Why.
        note: SharedString,
    },
    /// Signed in.
    Connected {
        /// Who.
        account: forge::Account,
    },
}

/// The account or the inbox changed.
#[derive(Debug, Clone, Copy)]
pub struct AccountChanged;

/// Remote state that may be stale, from polling or a relay.
#[derive(Debug, Clone)]
pub struct RemoteInvalidated(pub Invalidation);

pub struct GitHubAccount {
    host: String,
    connection: Connection,
    /// Reads GitHub. There is one for a saved sign-in before GitHub has said
    /// whose it is, and while it can't be reached to ask.
    forge: Option<Arc<dyn Forge>>,
    /// Whose the saved sign-in was when it was kept.
    saved_login: Option<String>,
    /// How many clients there have been.
    sessions: u64,
    /// Stops a device flow waiting on the user.
    cancel: Arc<AtomicBool>,
    sign_in: Option<Task<()>>,
    /// The inbox, newest first.
    inbox: Option<Arc<[Notification]>>,
    inbox_etag: Option<String>,
    inbox_error: Option<SharedString>,
    /// This sign-in can't read notifications: GitHub gives the inbox only to
    /// classic tokens, not to GitHub App sign-ins or fine-grained tokens.
    inbox_unsupported: bool,
    inbox_read_at: Option<SystemTime>,
    /// A relay or other push source, while attached.
    source: Option<Box<dyn RemoteEventSource>>,
    _inbox_poll: Option<Task<()>>,
    _source_task: Option<Task<()>>,
    /// Live updates through the relay.
    live: live::Live,
}

impl EventEmitter<AccountChanged> for GitHubAccount {}
impl EventEmitter<RemoteInvalidated> for GitHubAccount {}

struct GlobalAccount(Entity<GitHubAccount>);
impl Global for GlobalAccount {}

/// Asks GitHub whose token `stored` is, and keeps it when `save`.
fn check(
    forge: &GitHub,
    host: &str,
    stored: StoredToken,
    save: bool,
) -> Result<forge::Account, ForgeError> {
    let account = forge.account()?;
    if save {
        let stored = StoredToken {
            login: Some(account.login.clone()),
            ..stored
        };
        token::save(host, &stored).map_err(ForgeError::Forbidden)?;
    }
    Ok(account)
}

impl GitHubAccount {
    /// The app's account, made (and its keychain entry read) on first use.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(global) = cx.try_global::<GlobalAccount>() {
            return global.0.clone();
        }
        let account = cx.new(Self::new);
        cx.set_global(GlobalAccount(account.clone()));
        account
    }

    fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self::blank();
        // Tests never touch the real keychain or network.
        if cfg!(test) {
            this.connection = Connection::SignedOut { note: None };
            return this;
        }
        this.connect_saved(cx);
        this
    }

    /// Nobody signed in, and nothing asked yet.
    fn blank() -> Self {
        Self {
            host: DEFAULT_HOST.to_owned(),
            connection: Connection::Loading,
            forge: None,
            saved_login: None,
            sessions: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            sign_in: None,
            inbox: None,
            inbox_etag: None,
            inbox_error: None,
            inbox_unsupported: false,
            inbox_read_at: None,
            source: None,
            _inbox_poll: None,
            _source_task: None,
            live: live::Live::default(),
        }
    }

    /// An account that is always signed in to `forge`, for the gallery's
    /// sample repo. It never touches the keychain.
    pub(super) fn sample(
        forge: Arc<dyn Forge>,
        account: forge::Account,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            host: account.host.clone(),
            connection: Connection::Connected { account },
            forge: Some(forge),
            ..Self::blank()
        };
        this.read_inbox(cx);
        this
    }

    /// Signs in with the token in the keychain, if there is one.
    pub fn connect_saved(&mut self, cx: &mut Context<Self>) {
        let host = self.host.clone();
        self.sign_in = Some(cx.spawn(async move |this, cx| {
            let stored = smol::unblock(move || token::load(&host)).await;
            this.update(cx, |this, cx| match stored {
                Ok(Some(stored)) => this.validate(stored, false, cx),
                Ok(None) => this.set(Connection::SignedOut { note: None }, cx),
                Err(note) => this.set(
                    Connection::SignedOut {
                        note: Some(note.into()),
                    },
                    cx,
                ),
            })
            .ok();
        }));
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// The client, while signed in.
    pub fn forge(&self) -> Option<Arc<dyn Forge>> {
        self.forge.clone()
    }

    /// The signed-in login: as GitHub said, or as it was kept with the
    /// sign-in while that is still being checked.
    pub fn login(&self) -> Option<&str> {
        match &self.connection {
            Connection::Connected { account } => Some(&account.login),
            _ if self.forge.is_some() => self.saved_login.as_deref(),
            _ => None,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// GitHub's page for making a token, with what openAE uses already
    /// ticked; the user can take any off.
    pub fn new_token_url(&self) -> String {
        format!(
            "https://{}/settings/tokens/new?description=openAE&scopes={}",
            self.host,
            auth::SCOPES.replace(' ', ","),
        )
    }

    /// The device flow can be used: the user gave their own GitHub App's
    /// client id.
    pub fn can_use_device_flow(&self) -> bool {
        auth::client_id().is_some()
    }

    pub fn inbox(&self) -> Option<&Arc<[Notification]>> {
        self.inbox.as_ref()
    }

    pub fn inbox_unsupported(&self) -> bool {
        self.inbox_unsupported
    }

    pub fn inbox_error(&self) -> Option<SharedString> {
        self.inbox_error.clone()
    }

    pub fn inbox_read_at(&self) -> Option<SystemTime> {
        self.inbox_read_at
    }

    /// A relay is attached and delivering: polling slows to a safety net.
    pub fn push_live(&self) -> bool {
        self.source.as_ref().is_some_and(|source| source.is_live())
    }

    fn set(&mut self, connection: Connection, cx: &mut Context<Self>) {
        self.connection = connection;
        cx.emit(AccountChanged);
        cx.notify();
    }

    /// Starts the device flow: shows a code, then waits for the user.
    pub fn sign_in_with_browser(&mut self, cx: &mut Context<Self>) {
        let Some(client_id) = auth::client_id() else {
            return;
        };
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let host = self.host.clone();
        self.set(Connection::Starting, cx);
        self.sign_in = Some(cx.spawn(async move |this, cx| {
            let (host_for_start, id_for_start) = (host.clone(), client_id.clone());
            let code = smol::unblock(move || auth::start(&host_for_start, &id_for_start)).await;
            let code: DeviceCode = match code {
                Ok(code) => code,
                Err(error) => {
                    this.update(cx, |this, cx| {
                        let note = format!("couldn't start signing in: {error}");
                        this.set(
                            Connection::SignedOut {
                                note: Some(note.into()),
                            },
                            cx,
                        );
                    })
                    .ok();
                    return;
                }
            };
            let shown = this.update(cx, |this, cx| {
                this.set(
                    Connection::WaitingForCode {
                        code: code.user_code.clone().into(),
                        uri: code.verification_uri.clone().into(),
                        expires_at: code.expires_at,
                    },
                    cx,
                );
            });
            if shown.is_err() {
                return;
            }
            let finished =
                smol::unblock(move || auth::finish(&host, &client_id, &code, &cancel)).await;
            this.update(cx, |this, cx| match finished {
                Ok(token) => {
                    let stored = StoredToken {
                        token,
                        kind: TokenKind::DeviceFlow,
                        login: None,
                    };
                    this.validate(stored, true, cx);
                }
                Err(DeviceFlowError::Cancelled) => {
                    this.set(Connection::SignedOut { note: None }, cx);
                }
                Err(error) => {
                    this.set(
                        Connection::SignedOut {
                            note: Some(error.to_string().into()),
                        },
                        cx,
                    );
                }
            })
            .ok();
        }));
    }

    /// Signs in with a personal access token the user made.
    pub fn sign_in_with_token(&mut self, token: String, cx: &mut Context<Self>) {
        let token = token.trim().to_owned();
        if token.is_empty() {
            return;
        }
        let stored = StoredToken {
            token,
            kind: TokenKind::Personal,
            login: None,
        };
        self.validate(stored, true, cx);
    }

    /// Stops a sign-in waiting on the user.
    pub fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.sign_in = None;
        self.set(Connection::SignedOut { note: None }, cx);
    }

    /// Forgets the token, here and in the keychain.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.sign_in = None;
        self.disconnect();
        let host = self.host.clone();
        cx.background_spawn(async move {
            // Nothing to tell the user if it fails: the token is unused now.
            token::delete(&host).log_err("github", "forget the token");
        })
        .detach();
        self.set(Connection::SignedOut { note: None }, cx);
    }

    /// Drops what the signed-in account had.
    fn disconnect(&mut self) {
        self.forge = None;
        self.saved_login = None;
        self.inbox = None;
        self.inbox_etag = None;
        self.inbox_error = None;
        self._inbox_poll = None;
        self.drop_source();
    }

    /// A read was refused: the token is no good any more.
    pub fn refused(&mut self, cx: &mut Context<Self>) {
        // While the sign-in is being checked, that check says so.
        if matches!(
            self.connection,
            Connection::Connected { .. } | Connection::Offline { .. }
        ) {
            self.sign_in = None;
            self.disconnect();
            let note = "GitHub refused the saved sign-in; sign in again".into();
            self.set(Connection::SignedOut { note: Some(note) }, cx);
        }
    }

    /// Checks `stored` with GitHub; keeps it (when `save`) and connects if
    /// it works. A saved token that can't be checked because GitHub is out
    /// of reach is kept and tried again, and so is what was read with it.
    fn validate(&mut self, stored: StoredToken, save: bool, cx: &mut Context<Self>) {
        self.saved_login = stored.login.clone();
        self.set(Connection::Validating, cx);
        let host = self.host.clone();
        self.sign_in = Some(cx.spawn(async move |this, cx| {
            let (at, token) = (host.clone(), stored.token.clone());
            let forge = Arc::new(smol::unblock(move || GitHub::new(&at, token)).await);
            // A saved token worked before and nearly always still does: what
            // is on show is read with it while GitHub is asked about it.
            if !save
                && this
                    .update(cx, |this, cx| this.read_with(&forge, cx))
                    .is_err()
            {
                return;
            }
            let mut wait = RETRY_FIRST;
            loop {
                let (host, stored, asked) = (host.clone(), stored.clone(), forge.clone());
                let checked = smol::unblock(move || check(&asked, &host, stored, save)).await;
                let retry = this.update(cx, |this, cx| match checked {
                    Ok(account) => {
                        if save || this.forge.is_none() {
                            this.read_with(&forge, cx);
                        }
                        let was_offline = matches!(this.connection, Connection::Offline { .. });
                        this.set(Connection::Connected { account }, cx);
                        if was_offline {
                            // What failed meanwhile can be read now.
                            cx.emit(RemoteInvalidated(Invalidation::Everything));
                        }
                        this.start_inbox(cx);
                        this.start_live(cx);
                        false
                    }
                    Err(error) if !save && error.is_transient() => {
                        let note = error.to_string().into();
                        this.set(Connection::Offline { note }, cx);
                        true
                    }
                    Err(error) => {
                        this.forge = None;
                        let note = match &error {
                            ForgeError::Unauthorized => "GitHub refused that token".to_owned(),
                            other => other.to_string(),
                        };
                        let note = Some(note.into());
                        this.set(Connection::SignedOut { note }, cx);
                        false
                    }
                });
                if !retry.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(wait).await;
                wait = (wait * 2).min(RETRY_MOST);
            }
        }));
    }

    /// Reads GitHub with `forge` from now on.
    fn read_with(&mut self, forge: &Arc<GitHub>, cx: &mut Context<Self>) {
        self.forge = Some(forge.clone());
        self.sessions += 1;
        cx.emit(AccountChanged);
    }

    /// Which client [`Self::forge`] is: another number after each sign-in,
    /// none while there is no client.
    pub fn session(&self) -> Option<u64> {
        self.forge.as_ref().map(|_| self.sessions)
    }

    fn start_inbox(&mut self, cx: &mut Context<Self>) {
        self.inbox_unsupported = false;
        self._inbox_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(every) = this.update(cx, |this, cx| {
                    this.read_inbox(cx);
                    if this.push_live() {
                        INBOX_EVERY_WITH_PUSH
                    } else {
                        INBOX_EVERY
                    }
                }) else {
                    return;
                };
                cx.background_executor().timer(every).await;
            }
        }));
    }

    /// Reads the inbox now (an unchanged one costs nothing).
    pub fn read_inbox(&mut self, cx: &mut Context<Self>) {
        let Some(forge) = self.forge.clone() else {
            return;
        };
        if self.inbox_unsupported {
            return;
        }
        let etag = self.inbox_etag.clone();
        cx.spawn(async move |this, cx| {
            let read = smol::unblock(move || forge.notifications(false, etag.as_deref())).await;
            this.update(cx, |this, cx| {
                this.inbox_read_at = Some(SystemTime::now());
                match read {
                    Ok(Fetched::NotModified) => {}
                    Ok(Fetched::Fresh { value, etag }) => {
                        this.inbox = Some(value.into());
                        this.inbox_etag = etag;
                        this.inbox_error = None;
                        cx.emit(RemoteInvalidated(Invalidation::Notifications));
                    }
                    Err(error) if error.needs_sign_in() => this.refused(cx),
                    Err(ForgeError::Forbidden(_) | ForgeError::NotFound) => {
                        // Asking again won't help: stop polling.
                        this.inbox_unsupported = true;
                        this._inbox_poll = None;
                    }
                    Err(error) => this.inbox_error = Some(error.to_string().into()),
                }
                cx.emit(AccountChanged);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Marks a notification read, here at once and on GitHub.
    pub fn mark_read(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(inbox) = &self.inbox {
            let updated: Vec<Notification> = inbox
                .iter()
                .cloned()
                .map(|mut notification| {
                    if notification.id == id {
                        notification.unread = false;
                    }
                    notification
                })
                .collect();
            self.inbox = Some(updated.into());
            cx.emit(AccountChanged);
            cx.notify();
        }
        let Some(forge) = self.forge.clone() else {
            return;
        };
        let id = id.to_owned();
        cx.background_spawn(async move {
            // The next inbox read shows the truth if this fails.
            forge.mark_read(&id).ok();
        })
        .detach();
    }

    /// Takes remote changes from `source` (the relay): each invalidation it
    /// delivers goes to every repo's store, and while it is live polling
    /// slows down. Attaching another replaces it.
    pub fn attach_source(
        &mut self,
        mut source: Box<dyn RemoteEventSource>,
        cx: &mut Context<Self>,
    ) {
        let (sender, mut receiver) = futures::channel::mpsc::unbounded::<Invalidation>();
        source.start(Box::new(move |invalidation| {
            // Gone receiver: the account replaced the source.
            sender.unbounded_send(invalidation).ok();
        }));
        self.source = Some(source);
        self._source_task = Some(cx.spawn(async move |this, cx| {
            while let Some(invalidation) = receiver.next().await {
                let delivered = this.update(cx, |this, cx| this.invalidate(invalidation, cx));
                if delivered.is_err() {
                    return;
                }
            }
        }));
    }

    /// Passes `invalidation` on to every store, reading the inbox first if
    /// it is the inbox's.
    pub fn invalidate(&mut self, invalidation: Invalidation, cx: &mut Context<Self>) {
        if matches!(
            invalidation,
            Invalidation::Notifications | Invalidation::Everything
        ) {
            self.read_inbox(cx);
        }
        cx.emit(RemoteInvalidated(invalidation));
    }
}
