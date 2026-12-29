//! Live connections and what each watches, for routing. Every connection has
//! a bounded queue: a slow one loses messages rather than holding anyone
//! up, and is told to read its lagged repos again ([`ServerMessage::Resync`]).
//! Locks here are held for map updates only, never across an `.await`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use parking_lot::Mutex;
use relay_protocol::{CloseCode, Event, RepoRef, ServerMessage};
use tokio::sync::{Notify, mpsc};

use crate::metrics::Metrics;
use crate::storage::User;

/// A connection's id in the hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnId(u64);

impl std::fmt::Display for ConnId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "c{}", self.0)
    }
}

struct Conn {
    user: User,
    session: String,
    sender: mpsc::Sender<ServerMessage>,
    wake: Arc<Notify>,
    watching: HashSet<u64>,
    /// Repos whose messages were dropped since the last resync.
    lagged: HashSet<u64>,
    /// Set when the connection must end.
    kicked: Option<CloseCode>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    conns: HashMap<ConnId, Conn>,
    by_repo: HashMap<u64, HashSet<ConnId>>,
    by_user: HashMap<u64, HashSet<ConnId>>,
}

/// Every live connection.
pub struct Hub {
    inner: Mutex<Inner>,
    host: String,
    max_connections: usize,
    max_per_user: usize,
    queue: usize,
    metrics: Arc<Metrics>,
}

/// One connection's end of the hub. Dropping it leaves the hub.
pub struct ConnHandle {
    hub: Arc<Hub>,
    /// The connection's id.
    pub id: ConnId,
    /// Messages routed to it.
    pub receiver: mpsc::Receiver<ServerMessage>,
    /// Woken when it lagged or was kicked.
    pub wake: Arc<Notify>,
}

impl Drop for ConnHandle {
    fn drop(&mut self) {
        self.hub.remove(self.id);
    }
}

impl Hub {
    /// An empty hub for `host`.
    pub fn new(
        host: String,
        max_connections: usize,
        max_per_user: usize,
        queue: usize,
        metrics: Arc<Metrics>,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            host,
            max_connections,
            max_per_user,
            queue: queue.max(8),
            metrics,
        })
    }

    /// Adds a connection for `user`'s session `session`.
    ///
    /// # Errors
    ///
    /// [`CloseCode::Overloaded`] when the relay or the account is at its
    /// connection limit.
    pub fn join(self: &Arc<Self>, user: User, session: String) -> Result<ConnHandle, CloseCode> {
        let (sender, receiver) = mpsc::channel(self.queue);
        let wake = Arc::new(Notify::new());
        let mut inner = self.inner.lock();
        let held = inner.by_user.get(&user.id).map_or(0, HashSet::len);
        if inner.conns.len() >= self.max_connections || held >= self.max_per_user {
            return Err(CloseCode::Overloaded);
        }
        inner.next += 1;
        let id = ConnId(inner.next);
        inner.by_user.entry(user.id).or_default().insert(id);
        inner.conns.insert(
            id,
            Conn {
                user,
                session,
                sender,
                wake: wake.clone(),
                watching: HashSet::new(),
                lagged: HashSet::new(),
                kicked: None,
            },
        );
        self.metrics.set_connections(inner.conns.len());
        drop(inner);
        Ok(ConnHandle {
            hub: self.clone(),
            id,
            receiver,
            wake,
        })
    }

    fn remove(&self, id: ConnId) {
        let mut inner = self.inner.lock();
        let Some(conn) = inner.conns.remove(&id) else {
            return;
        };
        for repo in &conn.watching {
            if let Some(watchers) = inner.by_repo.get_mut(repo) {
                watchers.remove(&id);
                if watchers.is_empty() {
                    inner.by_repo.remove(repo);
                }
            }
        }
        if let Some(conns) = inner.by_user.get_mut(&conn.user.id) {
            conns.remove(&id);
            if conns.is_empty() {
                inner.by_user.remove(&conn.user.id);
            }
        }
        self.metrics.set_connections(inner.conns.len());
        self.metrics
            .set_watches(inner.by_repo.values().map(HashSet::len).sum());
    }

    /// Connection `id` now watches exactly `repos`.
    pub fn watch(&self, id: ConnId, repos: HashSet<u64>) {
        let mut inner = self.inner.lock();
        let Some(conn) = inner.conns.get_mut(&id) else {
            return;
        };
        let old = std::mem::replace(&mut conn.watching, repos.clone());
        for repo in old.difference(&repos) {
            if let Some(watchers) = inner.by_repo.get_mut(repo) {
                watchers.remove(&id);
                if watchers.is_empty() {
                    inner.by_repo.remove(repo);
                }
            }
        }
        for repo in repos {
            inner.by_repo.entry(repo).or_default().insert(id);
        }
        self.metrics
            .set_watches(inner.by_repo.values().map(HashSet::len).sum());
    }

    /// Stops connection `id` watching `repo` and tells it so.
    pub fn revoke(&self, id: ConnId, repo: u64) {
        let mut inner = self.inner.lock();
        let Some(conn) = inner.conns.get_mut(&id) else {
            return;
        };
        if !conn.watching.remove(&repo) {
            return;
        }
        let message = ServerMessage::Revoked {
            repo: RepoRef {
                host: self.host.clone(),
                id: repo,
            },
        };
        if conn.sender.try_send(message).is_err() {
            // The queue is full: it will hear on its resync instead, and
            // it no longer gets events either way.
            conn.lagged.insert(repo);
            conn.wake.notify_one();
        }
        if let Some(watchers) = inner.by_repo.get_mut(&repo) {
            watchers.remove(&id);
        }
    }

    /// Sends `event` to every connection watching its repo.
    pub fn route(&self, event: &Event) -> usize {
        let mut inner = self.inner.lock();
        let Some(watchers) = inner.by_repo.get(&event.repo.id).cloned() else {
            return 0;
        };
        let mut sent = 0;
        for id in watchers {
            let Some(conn) = inner.conns.get_mut(&id) else {
                continue;
            };
            match conn.sender.try_send(ServerMessage::Event(event.clone())) {
                Ok(()) => sent += 1,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    self.metrics.dropped();
                    conn.lagged.insert(event.repo.id);
                    conn.wake.notify_one();
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {}
            }
        }
        sent
    }

    /// The connections watching `repo`, with their accounts.
    pub fn watchers(&self, repo: u64) -> Vec<(ConnId, User)> {
        let inner = self.inner.lock();
        inner
            .by_repo
            .get(&repo)
            .into_iter()
            .flatten()
            .filter_map(|id| inner.conns.get(id).map(|conn| (*id, conn.user.clone())))
            .collect()
    }

    /// Every connection with what it watches, for checking access again.
    pub fn all_watches(&self) -> Vec<(ConnId, User, Vec<u64>)> {
        let inner = self.inner.lock();
        inner
            .conns
            .iter()
            .map(|(id, conn)| {
                (
                    *id,
                    conn.user.clone(),
                    conn.watching.iter().copied().collect(),
                )
            })
            .collect()
    }

    /// The repos connection `id` lagged on since last asked.
    pub fn take_lagged(&self, id: ConnId) -> Vec<RepoRef> {
        let mut inner = self.inner.lock();
        let Some(conn) = inner.conns.get_mut(&id) else {
            return Vec::new();
        };
        conn.lagged
            .drain()
            .map(|repo| RepoRef {
                host: self.host.clone(),
                id: repo,
            })
            .collect()
    }

    /// Why connection `id` must end, if it must.
    pub fn kicked(&self, id: ConnId) -> Option<CloseCode> {
        self.inner
            .lock()
            .conns
            .get(&id)
            .and_then(|conn| conn.kicked)
    }

    fn kick_where(&self, code: CloseCode, which: impl Fn(&Conn) -> bool) -> usize {
        let mut inner = self.inner.lock();
        let mut kicked = 0;
        for conn in inner.conns.values_mut().filter(|conn| which(conn)) {
            conn.kicked = Some(code);
            conn.wake.notify_one();
            kicked += 1;
        }
        kicked
    }

    /// Ends every connection of account `user_id`.
    pub fn kick_user(&self, user_id: u64, code: CloseCode) -> usize {
        self.kick_where(code, |conn| conn.user.id == user_id)
    }

    /// Ends every connection of session `session`.
    pub fn kick_session(&self, session: &str, code: CloseCode) -> usize {
        self.kick_where(code, |conn| conn.session == session)
    }

    /// Ends every connection: the relay is stopping.
    pub fn kick_all(&self, code: CloseCode) -> usize {
        self.kick_where(code, |_| true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn user(id: u64) -> User {
        User {
            id,
            login: format!("user{id}"),
        }
    }

    fn event(repo: u64) -> Event {
        Event {
            message_id: "m1".to_owned(),
            event_id: "e1".to_owned(),
            event_type: "push".to_owned(),
            action: None,
            repo: RepoRef {
                host: "github.com".to_owned(),
                id: repo,
            },
            resources: Vec::new(),
            occurred_at: 0,
        }
    }

    fn hub(max: usize, per_user: usize, queue: usize) -> Arc<Hub> {
        Hub::new(
            "github.com".to_owned(),
            max,
            per_user,
            queue,
            Arc::new(Metrics::default()),
        )
    }

    #[test]
    fn connections_receive_events_only_for_watched_repos() {
        let hub = hub(10, 4, 8);
        let mut conn = hub.join(user(1), "s1".to_owned()).expect("join");
        assert_eq!(hub.route(&event(7)), 0);
        hub.watch(conn.id, HashSet::from([7]));
        assert_eq!(hub.watchers(7).len(), 1);
        assert_eq!(hub.route(&event(7)), 1);
        match conn.receiver.try_recv().expect("event") {
            ServerMessage::Event(event) => assert_eq!(event.repo.id, 7),
            other => panic!("unexpected message: {other:?}"),
        }
        assert_eq!(hub.route(&event(8)), 0);
        hub.revoke(conn.id, 7);
        match conn.receiver.try_recv().expect("revoked") {
            ServerMessage::Revoked { repo } => assert_eq!(repo.id, 7),
            other => panic!("unexpected message: {other:?}"),
        }
        assert!(hub.watchers(7).is_empty());
        drop(conn);
        assert!(hub.all_watches().is_empty());
    }

    #[test]
    fn global_and_per_user_connection_limits_are_enforced() {
        let hub = hub(2, 1, 8);
        let first = hub.join(user(1), "s1".to_owned()).expect("first");
        assert!(matches!(
            hub.join(user(1), "s2".to_owned()),
            Err(CloseCode::Overloaded)
        ));
        let second = hub.join(user(2), "s3".to_owned()).expect("second");
        assert!(matches!(
            hub.join(user(3), "s4".to_owned()),
            Err(CloseCode::Overloaded)
        ));
        drop(first);
        assert!(hub.join(user(1), "s5".to_owned()).is_ok());
        drop(second);
    }

    #[test]
    fn kicking_marks_the_connection_and_wakes_it() {
        let hub = hub(10, 4, 8);
        let a = hub.join(user(1), "s1".to_owned()).expect("a");
        let b = hub.join(user(1), "s2".to_owned()).expect("b");
        let c = hub.join(user(2), "s3".to_owned()).expect("c");
        assert_eq!(hub.kick_user(1, CloseCode::AuthRevoked), 2);
        assert_eq!(hub.kicked(a.id), Some(CloseCode::AuthRevoked));
        assert_eq!(hub.kicked(b.id), Some(CloseCode::AuthRevoked));
        assert_eq!(hub.kicked(c.id), None);
        assert_eq!(hub.kick_session("s3", CloseCode::Shutdown), 1);
        assert_eq!(hub.kicked(c.id), Some(CloseCode::Shutdown));
        drop((a, b, c));
    }

    #[test]
    fn a_full_queue_marks_the_repo_lagged_once() {
        let metrics = Arc::new(Metrics::default());
        let hub = Hub::new("github.com".to_owned(), 10, 4, 8, metrics);
        let conn = hub.join(user(1), "s1".to_owned()).expect("join");
        hub.watch(conn.id, HashSet::from([7]));
        for _ in 0..8 {
            assert_eq!(hub.route(&event(7)), 1);
        }
        assert_eq!(hub.route(&event(7)), 0);
        assert_eq!(hub.take_lagged(conn.id).len(), 1);
        assert!(hub.take_lagged(conn.id).is_empty());
        assert_eq!(conn.receiver.len(), 8);
    }
}
