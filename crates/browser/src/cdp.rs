//! The Chrome DevTools Protocol over a pipe: JSON messages, each ending in a
//! zero byte. Commands get answers, and pages send events in between.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, PipeReader, PipeWriter, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::channel::oneshot;
use parking_lot::Mutex;
use serde_json::{Value, json};

/// How long a command may take. Loading a page is an event, not an answer.
const PATIENCE: Duration = Duration::from_secs(20);

/// Hears the events of one page: the event's name and what it carries. Runs
/// on the thread that reads the pipe, so it must be quick.
pub(crate) type Listener = Arc<dyn Fn(&str, &Value) + Send + Sync>;

/// Why a command came to nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// The browser is no longer running.
    Gone,
    /// It did not answer.
    Silent,
    /// It said no.
    Refused(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gone => write!(f, "the browser stopped"),
            Self::Silent => write!(f, "the page did not answer"),
            Self::Refused(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Trouble {}

pub(crate) struct Connection {
    /// `None` once the browser is gone.
    commands: Mutex<Option<PipeWriter>>,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Result<Value, Trouble>>>>,
    /// By session. The browser's own events have an empty one.
    listeners: Mutex<HashMap<String, Listener>>,
}

impl Connection {
    /// Talks over the two pipes. `ended` runs once Chromium has closed its
    /// end.
    pub(crate) fn open(
        commands: PipeWriter,
        events: PipeReader,
        ended: impl FnOnce() + Send + 'static,
    ) -> Arc<Self> {
        let connection = Arc::new(Self {
            commands: Mutex::new(Some(commands)),
            next: AtomicU64::new(1),
            waiting: Mutex::default(),
            listeners: Mutex::default(),
        });
        let reading = connection.clone();
        let started = std::thread::Builder::new()
            .name("openae-browser".to_owned())
            .spawn(move || {
                reading.read(events);
                reading.close();
                ended();
            });
        if started.is_err() {
            connection.close();
        }
        connection
    }

    fn read(&self, events: PipeReader) {
        let mut events = BufReader::with_capacity(1 << 20, events);
        let mut message = Vec::new();
        loop {
            message.clear();
            match events.read_until(0, &mut message) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            if message.last() == Some(&0) {
                message.pop();
            }
            if let Ok(message) = serde_json::from_slice::<Value>(&message) {
                self.hear(message);
            }
        }
    }

    fn hear(&self, mut message: Value) {
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            let Some(asked) = self.waiting.lock().remove(&id) else {
                return;
            };
            let answer = match message.pointer("/error/message").and_then(Value::as_str) {
                Some(why) => Err(Trouble::Refused(why.to_owned())),
                None => Ok(message["result"].take()),
            };
            let _ = asked.send(answer);
            return;
        }
        let session = message["sessionId"].as_str().unwrap_or_default();
        let listener = self.listeners.lock().get(session).cloned();
        if let (Some(listener), Some(method)) = (listener, message["method"].as_str()) {
            listener(method, &message["params"]);
        }
    }

    /// Has `listener` hear what `session` says from now on.
    pub(crate) fn listen(&self, session: &str, listener: Listener) {
        self.listeners.lock().insert(session.to_owned(), listener);
    }

    pub(crate) fn forget(&self, session: &str) {
        self.listeners.lock().remove(session);
    }

    /// Sends a command without waiting for anything.
    pub(crate) fn tell(&self, session: &str, method: &str, params: Value) {
        drop(self.send(session, method, params));
    }

    /// Sends a command and gives its answer.
    pub(crate) async fn ask(
        &self,
        session: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, Trouble> {
        let answer = self.send(session, method, params);
        let answer = async { answer.await.unwrap_or(Err(Trouble::Gone)) };
        smol::future::or(answer, async {
            smol::Timer::after(PATIENCE).await;
            Err(Trouble::Silent)
        })
        .await
    }

    /// Sends right away, so commands arrive in the order they are given.
    fn send(
        &self,
        session: &str,
        method: &str,
        params: Value,
    ) -> oneshot::Receiver<Result<Value, Trouble>> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        let mut message = json!({ "id": id, "method": method, "params": params });
        if !session.is_empty() {
            message["sessionId"] = session.into();
        }
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        self.waiting.lock().insert(id, tx);
        let mut commands = self.commands.lock();
        let sent = commands
            .as_mut()
            .is_some_and(|pipe| pipe.write_all(&bytes).is_ok());
        drop(commands);
        if !sent {
            // Dropping the other end tells whoever waits.
            self.waiting.lock().remove(&id);
        }
        rx
    }

    /// Closes openAE's end, which ends Chromium, and lets go of whoever
    /// waits.
    pub(crate) fn close(&self) {
        self.commands.lock().take();
        self.waiting.lock().clear();
    }
}
