//! openAE's own tools in Antigravity: a stdio MCP bridge launched by Antigravity, connected
//! back to openAE over a local socket (a named pipe on Windows, a Unix-domain
//! socket elsewhere). Nothing listens on a network port.
//!
//! The bridge is this same program, run with `--mcp-bridge <endpoint> <token>`.
//! The token names the Antigravity session whose tools are being called; only
//! sessions openAE opened are registered.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericFilePath, GenericNamespaced, ListenerOptions};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::Session;
use crate::tools::{SERVER, Toolbox};

/// What openAE remembers to offer and serve its tools in Antigravity sessions.
pub(super) struct OwnTools {
    toolbox: Arc<dyn Toolbox>,
    endpoint: String,
    tokens: Mutex<HashMap<String, Weak<Session>>>,
}

impl OwnTools {
    /// Starts the local socket listener. `None` when the OS refuses a local
    /// socket; Antigravity chats then run without openAE's own tools.
    pub(super) fn new(toolbox: Arc<dyn Toolbox>) -> Option<Arc<Self>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let endpoint = format!(
            "openae-antigravity-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let listener = listen(&endpoint).ok()?;
        let own = Arc::new(Self {
            toolbox,
            endpoint,
            tokens: Mutex::new(HashMap::new()),
        });
        let weak = Arc::downgrade(&own);
        std::thread::Builder::new()
            .name("openae-agent-antigravity-tools".to_string())
            .spawn(move || accept_loop(listener, weak))
            .ok()?;
        Some(own)
    }

    /// Registers one Antigravity session's bridge token and returns the ACP
    /// `mcpServers` entry that starts its bridge.
    pub(super) fn offer(&self, session: &Arc<Session>) -> (String, Value) {
        static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
        let mut bytes = [0u8; 16];
        if getrandom::fill(&mut bytes).is_err() {
            use std::hash::{BuildHasher, Hasher};
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u64(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed));
            hasher.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |duration| duration.as_nanos()),
            );
            hasher.write_u32(std::process::id());
            bytes[..8].copy_from_slice(&hasher.finish().to_le_bytes());
        }
        let token = bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        self.tokens
            .lock()
            .insert(token.clone(), Arc::downgrade(session));
        let exe = std::env::var("OPENAE_ANTIGRAVITY_MCP_BRIDGE")
            .ok()
            .filter(|path| !path.trim().is_empty())
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .map(|path| path.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "openae".to_string());
        let server = json!({
            "name": SERVER,
            "command": exe,
            "args": ["--mcp-bridge", self.endpoint, token],
            "env": [],
        });
        (token, server)
    }

    fn session_for(&self, token: &str) -> Option<Arc<Session>> {
        self.tokens.lock().get(token)?.upgrade()
    }
}

impl Drop for OwnTools {
    fn drop(&mut self) {
        // Wake the accept loop so it sees no owner is left and closes its
        // listener (and removes a Unix socket file).
        let _ = connect(&self.endpoint);
    }
}

fn socket_name(endpoint: &str) -> std::io::Result<interprocess::local_socket::Name<'static>> {
    if GenericNamespaced::is_supported() {
        Ok(endpoint.to_owned().to_ns_name::<GenericNamespaced>()?)
    } else {
        let path = std::env::temp_dir().join(endpoint);
        Ok(path.to_fs_name::<GenericFilePath>()?)
    }
}

fn listen(endpoint: &str) -> std::io::Result<LocalSocketListener> {
    let name = socket_name(endpoint)?;
    ListenerOptions::new().name(name).create_sync()
}

fn connect(endpoint: &str) -> std::io::Result<LocalSocketStream> {
    let name = socket_name(endpoint)?;
    LocalSocketStream::connect(name)
}

fn accept_loop(listener: LocalSocketListener, own: Weak<OwnTools>) {
    for connection in listener.incoming() {
        let Some(own) = own.upgrade() else {
            return;
        };
        let Ok(connection) = connection else {
            continue;
        };
        let _ = std::thread::Builder::new()
            .name("openae-agent-antigravity-tools-conn".to_string())
            .spawn(move || serve_connection(connection, own));
    }
}

fn serve_connection(connection: LocalSocketStream, own: Arc<OwnTools>) {
    let mut reader = BufReader::new(connection);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let Ok(header) = serde_json::from_str::<Value>(&line) else {
        return;
    };
    let Some(token) = header.get("token").and_then(Value::as_str) else {
        return;
    };
    let Some(session) = own.session_for(token) else {
        return;
    };
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Some(message) = serde_json::from_str::<Value>(line.trim()).ok() else {
            continue;
        };
        if message.get("id").is_none() {
            // MCP notifications need no answer.
            continue;
        }
        let session_id = session.id();
        if session_id.is_empty() {
            continue;
        }
        let reply = crate::tools::mcp_reply(&*own.toolbox, &session_id, &message);
        let mut encoded = match serde_json::to_vec(&reply) {
            Ok(encoded) => encoded,
            Err(_) => continue,
        };
        encoded.push(b'\n');
        if reader.get_mut().write_all(&encoded).is_err() {
            break;
        }
        let _ = reader.get_mut().flush();
    }
}
