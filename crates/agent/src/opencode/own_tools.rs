//! openAE's own tools in OpenCode: a server of the Model Context Protocol
//! that openAE hosts itself, over a WebSocket it opens to the OpenCode
//! service. No port is opened, and the tools are gone when the socket is.
//!
//! OpenCode offers them to every session in a folder, also those openAE has
//! nothing to do with. Each call says which session made it (OpenCode puts
//! it there, not the agent), and only openAE's chats and their subagents
//! get an answer. OpenCode applies its own permission rules to the tools;
//! what openAE asks comes on top.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tungstenite::client::ClientRequestBuilder;
use tungstenite::protocol::Role;
use tungstenite::{Message, WebSocket};

use super::events::{Lineage, RECONNECT_DELAYS};
use super::wire::{encode_query, text_of};
use crate::events::{
    AgentEvent, HeldRequest, PermissionDecision, PermissionRequest, SessionLiveStatus, SessionRef,
    SessionUpdate,
};
use crate::tools::{self, Consent, ToolAnswer, Toolbox, mcp_answer, mcp_reply, mcp_result};

/// Where a call says which session made it.
const SESSION: &str = "ai.opencode/sessionID";

/// How long a chat waits for its tools before it starts without them.
const PATIENCE: Duration = Duration::from_secs(2);

/// How long the local service may take to answer when a socket is opened.
/// Kept short because retries continue in the background and the chat can
/// start without tools for a moment.
const HANDSHAKE: Duration = Duration::from_secs(2);

/// A socket that was open this long counts as one that worked.
const SETTLED: Duration = Duration::from_secs(30);

/// The tools and the sockets they are offered on.
pub(super) struct OwnTools {
    pub(super) toolbox: Arc<dyn Toolbox>,
    pub(super) base: String,
    pub(super) auth: Option<String>,
    pub(super) tx: Sender<SessionUpdate>,
    pub(super) subscribed: Arc<Mutex<BTreeSet<String>>>,
    pub(super) lineage: Arc<Mutex<Lineage>>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) state: Mutex<State>,
}

#[derive(Default)]
pub(super) struct State {
    /// The folders whose sessions get the tools.
    folders: HashSet<String>,
    /// The open socket of each.
    sockets: HashMap<String, TcpStream>,
    /// The calls that wait for the user.
    held: Vec<Held>,
    /// How many were asked about, for their ids.
    asked: u64,
}

/// A call that waits for the user.
struct Held {
    request: PermissionRequest,
    /// The chat it is shown in.
    session: String,
    call: Call,
    answer: Sender<PermissionDecision>,
}

/// Which call of which folder's socket.
#[derive(Clone, PartialEq)]
struct Call {
    folder: String,
    id: Value,
}

type Writer = Arc<Mutex<WebSocket<Wire>>>;

/// Why a socket could not be opened.
enum Failure {
    /// Trying again won't help.
    Final(String),
    Passing(String),
}

impl OwnTools {
    /// Offers the tools to the sessions of `folder`, and waits a moment for
    /// OpenCode to take them.
    pub(super) fn offer(self: &Arc<Self>, folder: &str) {
        if !self.state.lock().folders.insert(folder.to_owned()) {
            return;
        }
        let (ready, taken) = bounded(1);
        let (own, place) = (self.clone(), folder.to_owned());
        let started = std::thread::Builder::new()
            .name("openae-agent-opencode-tools".into())
            .spawn(move || own.keep(&place, &ready));
        match started {
            Ok(_) => {
                let _ = taken.recv_timeout(PATIENCE);
            }
            Err(error) => {
                self.state.lock().folders.remove(folder);
                host::log::error("tools", format_args!("couldn't start a thread: {error}"));
            }
        }
    }

    /// Takes the tools back, and leaves every waiting call unanswered.
    pub(super) fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let mut state = self.state.lock();
        state.held.clear();
        for (_, socket) in state.sockets.drain() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    /// The calls of `session` the user has to decide on.
    pub(super) fn held(&self, session: &str) -> Vec<HeldRequest> {
        let state = self.state.lock();
        let held = state.held.iter().filter(|held| held.session == session);
        held.map(|held| HeldRequest::Permission(held.request.clone()))
            .collect()
    }

    /// Passes the user's answer on. False when the request isn't one of
    /// these.
    pub(super) fn decide(&self, request: &str, decision: PermissionDecision) -> bool {
        let Some(held) = self.settle(|held| held.request.id == request) else {
            return false;
        };
        let _ = held.answer.send(decision);
        true
    }

    /// Takes a waiting call off the list and its card out of the chat.
    fn settle(&self, which: impl Fn(&Held) -> bool) -> Option<Held> {
        let (held, waiting) = {
            let mut state = self.state.lock();
            let index = state.held.iter().position(which)?;
            let held = state.held.remove(index);
            let waiting = state.held.iter().any(|it| it.session == held.session);
            (held, waiting)
        };
        let id = held.request.id.clone();
        self.tell(&held.session, AgentEvent::PermissionSettled { id });
        if !waiting {
            let running = AgentEvent::StatusChanged(SessionLiveStatus::Running);
            self.tell(&held.session, running);
        }
        Some(held)
    }

    fn tell(&self, session: &str, event: AgentEvent) {
        let session = SessionRef {
            provider_session_id: session.to_owned(),
        };
        let _ = self.tx.send(SessionUpdate { session, event });
    }

    /// Keeps `folder`'s socket open until the harness goes away or OpenCode
    /// stops answering.
    fn keep(self: &Arc<Self>, folder: &str, ready: &Sender<()>) {
        let mut failures = 0;
        let lost = loop {
            let since = Instant::now();
            let why = match self.serve(folder, ready) {
                Ok(()) => {
                    if since.elapsed() > SETTLED {
                        failures = 0;
                    }
                    "the socket closed".to_owned()
                }
                Err(Failure::Passing(why)) => why,
                Err(Failure::Final(why)) => break why,
            };
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            // Nobody hears the answers of the old socket's calls any more.
            while self.settle(|held| held.call.folder == folder).is_some() {}
            let Some(delay) = RECONNECT_DELAYS.get(failures) else {
                break why;
            };
            failures += 1;
            std::thread::sleep(*delay);
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
        };
        host::log::warn(
            "tools",
            format_args!("OpenCode doesn't take openAE's tools: {lost}"),
        );
        // The next chat in the folder tries again.
        self.state.lock().folders.remove(folder);
    }

    /// Answers what comes in on one socket until it closes.
    fn serve(self: &Arc<Self>, folder: &str, ready: &Sender<()>) -> Result<(), Failure> {
        let (mut reader, writer) = self.open(folder)?;
        let served = loop {
            let message = match reader.read() {
                Ok(Message::Text(text)) => serde_json::from_str::<Value>(&text),
                Ok(Message::Close(_)) | Err(_) => break Ok(()),
                Ok(_) => continue,
            };
            let Ok(message) = message else {
                continue;
            };
            let method = text_of(message.get("method")).unwrap_or_default();
            let Some(id) = message.get("id").cloned() else {
                if method == "notifications/cancelled"
                    && let Some(id) = message.pointer("/params/requestId")
                {
                    let call = Call {
                        folder: folder.to_owned(),
                        id: id.clone(),
                    };
                    self.settle(|held| held.call == call);
                }
                continue;
            };
            if method == "tools/call" {
                let call = Call {
                    folder: folder.to_owned(),
                    id,
                };
                self.called(call, message, writer.clone());
                continue;
            }
            let listed = method == "tools/list";
            send(&writer, &mcp_reply(&*self.toolbox, "", &message));
            if listed {
                let _ = ready.try_send(());
            }
        };
        self.state.lock().sockets.remove(folder);
        served
    }

    /// Opens a socket, as a half to read from and a half to write to.
    fn open(&self, folder: &str) -> Result<(WebSocket<Wire>, Writer), Failure> {
        // The service is on this machine; one elsewhere, behind TLS, is not
        // given what works this computer.
        let host = self
            .base
            .strip_prefix("http://")
            .and_then(|rest| rest.split('/').next())
            .ok_or_else(|| Failure::Final(format!("{} is not local", self.base)))?;
        let passing = |error: io::Error| Failure::Passing(error.to_string());
        let address = host
            .to_socket_addrs()
            .map_err(passing)?
            .find(|address| address.ip().is_loopback())
            .ok_or_else(|| Failure::Final(format!("{host} is not this computer")))?;
        let stream = TcpStream::connect_timeout(&address, HANDSHAKE).map_err(passing)?;
        stream.set_nodelay(true).map_err(passing)?;
        stream.set_read_timeout(Some(HANDSHAKE)).map_err(passing)?;

        let uri = format!(
            "ws://{host}/api/experimental/client-mcp?name={}&location%5Bdirectory%5D={}",
            tools::SERVER,
            encode_query(folder)
        );
        let uri = uri
            .parse()
            .map_err(|error| Failure::Final(format!("bad address: {error}")))?;
        let mut request = ClientRequestBuilder::new(uri);
        if let Some(auth) = &self.auth {
            request = request.with_header("Authorization", auth);
        }
        let turn = Arc::new(Mutex::new(()));
        let wire = Wire::new(stream.try_clone().map_err(passing)?, turn.clone());
        let (reader, _) = tungstenite::client(request, wire).map_err(|error| match error {
            // An OpenCode from before it had this.
            tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)) => {
                Failure::Final(format!("HTTP {}", response.status()))
            }
            error => Failure::Passing(error.to_string()),
        })?;
        // On the reader's own handle: Windows keeps the limit for each copy of
        // a socket, and with it a quiet one would close.
        let reading = &reader.get_ref().stream;
        reading.set_read_timeout(None).map_err(passing)?;
        let wire = Wire::new(stream.try_clone().map_err(passing)?, turn);
        let writer = WebSocket::from_raw_socket(wire, Role::Client, None);

        let mut state = self.state.lock();
        // Closed meanwhile: `close` looks at the sockets after it says stop.
        if self.stop.load(Ordering::Relaxed) {
            return Err(Failure::Final("openAE let go of it".to_owned()));
        }
        state.sockets.insert(folder.to_owned(), stream);
        Ok((reader, Arc::new(Mutex::new(writer))))
    }

    /// Handles a call, away from the thread that reads the socket.
    fn called(self: &Arc<Self>, call: Call, message: Value, writer: Writer) {
        let own = self.clone();
        let started = std::thread::Builder::new()
            .name("openae-agent-tool".into())
            .spawn(move || {
                let id = call.id.clone();
                let answer = own.answer(call, &message);
                send(&writer, &mcp_result(&id, mcp_answer(answer)));
            });
        if let Err(error) = started {
            host::log::error("tools", format_args!("couldn't start a thread: {error}"));
        }
    }

    fn answer(&self, call: Call, message: &Value) -> ToolAnswer {
        let params = message.get("params").unwrap_or(&Value::Null);
        let tool = text_of(params.get("name")).unwrap_or_default();
        let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
        let asker = params.get("_meta").and_then(|meta| meta.get(SESSION));
        let session = self
            .lineage
            .lock()
            .root(text_of(asker).unwrap_or_default())
            .to_owned();
        if !self.subscribed.lock().contains(&session) {
            return ToolAnswer::failed(
                "openAE's tools work in the chats openAE has open, and this session isn't one.",
            );
        }
        match self.toolbox.consent(&session, tool, &arguments) {
            Consent::Refused(why) => return ToolAnswer::failed(why),
            Consent::Free => {}
            Consent::Ask { title, detail } => {
                let answer = self.ask(call, &session, tool, title, detail);
                match answer.recv() {
                    Ok(PermissionDecision::AllowOnce) => {}
                    Ok(PermissionDecision::AllowAlways) => {
                        self.toolbox.remember(&session, tool, &arguments);
                    }
                    Ok(PermissionDecision::Deny) => {
                        return ToolAnswer::failed("The user said no.");
                    }
                    Err(_) => return ToolAnswer::failed("The call was given up."),
                }
            }
        }
        self.toolbox.call(&session, tool, &arguments)
    }

    /// Shows the user what a call will do. What comes back gives their
    /// answer, or closes when the call is given up.
    fn ask(
        &self,
        call: Call,
        session: &str,
        tool: &str,
        title: String,
        detail: Vec<String>,
    ) -> Receiver<PermissionDecision> {
        let (answer, decided) = bounded(1);
        let request = {
            let mut state = self.state.lock();
            state.asked += 1;
            let request = PermissionRequest {
                id: format!("openae-{}", state.asked),
                action: tools::full_name(tool),
                title,
                resources: detail,
            };
            // Whoever closed it has cleared the list already.
            if !self.stop.load(Ordering::Relaxed) {
                state.held.push(Held {
                    request: request.clone(),
                    session: session.to_owned(),
                    call,
                    answer,
                });
            }
            request
        };
        self.tell(session, AgentEvent::PermissionAsked(request));
        decided
    }
}

fn send(writer: &Writer, message: &Value) {
    // A socket that closed has nobody left to tell.
    let _ = writer.lock().send(Message::text(message.to_string()));
}

/// One of the two halves of a socket. The reading half writes too, to answer
/// pings, so what each writes goes out whole, in turn.
struct Wire {
    stream: TcpStream,
    out: Vec<u8>,
    turn: Arc<Mutex<()>>,
}

impl Wire {
    fn new(stream: TcpStream, turn: Arc<Mutex<()>>) -> Self {
        Self {
            stream,
            out: Vec::new(),
            turn,
        }
    }
}

impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buffer)
    }
}

impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.out.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _turn = self.turn.lock();
        let sent = self.stream.write_all(&self.out);
        self.out.clear();
        sent
    }
}
