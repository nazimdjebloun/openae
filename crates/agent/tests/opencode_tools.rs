//! openAE's own tools over OpenCode's socket, against a local stub server.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use agent::events::SessionUpdate;
use agent::opencode::OpenCodeHarness;
use agent::{
    AgentEvent, Consent, Harness, PermissionDecision, SessionSetup, ToolAnswer, ToolSpec, Toolbox,
};
use crossbeam_channel::{Receiver, Sender, unbounded};
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

const SOON: Duration = Duration::from_secs(10);

/// Asks before `write`, and says what it was called with.
struct Tools;

impl Toolbox for Tools {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "write",
            title: "Write",
            description: "Writes.",
            input: json!({ "type": "object" }),
        }]
    }

    fn consent(&self, _: &str, tool: &str, _: &Value) -> Consent {
        match tool {
            "write" => Consent::Ask {
                title: "Write?".to_owned(),
                detail: vec!["it".to_owned()],
            },
            _ => Consent::Free,
        }
    }

    fn remember(&self, _: &str, _: &str, _: &Value) {}

    fn call(&self, session: &str, tool: &str, arguments: &Value) -> ToolAnswer {
        ToolAnswer::text(format!("{session} {tool} {arguments}"))
    }
}

/// Answers the few routes the harness needs, and hands over the socket the
/// tools come on, with the address it was opened at.
fn serve(listener: TcpListener, sockets: Sender<(String, WebSocket<TcpStream>)>) {
    let mut kept = Vec::new();
    for stream in listener.incoming() {
        let mut stream = stream.expect("a connection");
        let mut buffer = [0; 4096];
        let head = loop {
            let read = stream.peek(&mut buffer).expect("a request");
            let head = String::from_utf8_lossy(&buffer[..read]).into_owned();
            if head.contains("\r\n\r\n") {
                break head;
            }
        };
        let path = head.split_whitespace().nth(1).unwrap_or("").to_owned();
        if path.starts_with("/api/experimental/client-mcp") {
            assert!(head.contains("Basic "), "the password is missing: {head}");
            let socket = tungstenite::accept(stream).expect("a socket");
            sockets.send((path, socket)).expect("the test is there");
            continue;
        }
        // All of it: hanging up on the rest would cut the answer short.
        let body = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        });
        let end = head.find("\r\n\r\n").expect("a whole head") + 4;
        let mut request = vec![0; end + body.unwrap_or(0)];
        stream.read_exact(&mut request).expect("the request");
        let body = match path.as_str() {
            "/api/event" => {
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                    .expect("written");
                kept.push(stream);
                continue;
            }
            "/api/info" => r#"{"version":"stub"}"#,
            _ => r#"{"data":{"id":"ses_1"}}"#,
        };
        let length = body.len();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
        )
        .expect("written");
    }
}

fn say(socket: &mut WebSocket<TcpStream>, message: &Value) {
    let text = Message::text(message.to_string());
    socket.send(text).expect("sent");
}

fn hear(socket: &mut WebSocket<TcpStream>) -> Value {
    let message = socket.read().expect("an answer");
    serde_json::from_str(message.to_text().expect("text")).expect("json")
}

fn call(id: u64, tool: &str, session: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": { "a": 1 },
            "_meta": { "ai.opencode/sessionID": session }
        }
    })
}

fn next(events: &Receiver<SessionUpdate>, wanted: impl Fn(&AgentEvent) -> bool) -> SessionUpdate {
    loop {
        let update = events.recv_timeout(SOON).expect("an event");
        if wanted(&update.event) {
            return update;
        }
    }
}

#[test]
fn a_chat_uses_the_tools_and_other_sessions_do_not() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let base = format!("http://{}", listener.local_addr().expect("an address"));
    let (tx, sockets) = unbounded();
    std::thread::spawn(move || serve(listener, tx));
    // OpenCode's side of the socket: greets, and takes the tools.
    let (greeted, socket) = unbounded();
    std::thread::spawn(move || {
        let (path, mut socket) = sockets.recv_timeout(SOON).expect("a socket");
        socket
            .get_mut()
            .set_read_timeout(Some(SOON))
            .expect("a limit");
        say(
            &mut socket,
            &json!({
                "jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": { "protocolVersion": "2025-11-25" }
            }),
        );
        assert_eq!(hear(&mut socket)["result"]["serverInfo"]["name"], "openae");
        say(
            &mut socket,
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        );
        say(
            &mut socket,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        );
        let listed = hear(&mut socket);
        assert_eq!(listed["id"], 1, "a notification was answered");
        assert_eq!(listed["result"]["tools"][0]["name"], "write");
        greeted.send((path, socket)).expect("the test is there");
    });

    let harness = OpenCodeHarness::connect_with_password(base, Some("secret".to_owned()))
        .expect("connected")
        .with_tools(Arc::new(Tools));
    let folder = Path::new("some folder");
    let session = harness
        .create_session(folder, &SessionSetup::default())
        .expect("a session");
    let (path, mut socket) = socket.recv_timeout(SOON).expect("greeted");
    assert!(path.contains("name=openae"), "{path}");
    assert!(path.contains("directory%5D=some%20folder"), "{path}");
    let events = harness.events();

    // Nothing said for longer than connecting may take (2 s): a chat whose
    // agent thinks, or works on something else, keeps its tools.
    std::thread::sleep(Duration::from_millis(2500));

    // Somebody else's session.
    say(&mut socket, &call(2, "write", "ses_other"));
    let refused = hear(&mut socket);
    assert_eq!(refused["id"], 2);
    assert_eq!(refused["result"]["isError"], true);

    // Asked first, then done.
    say(&mut socket, &call(3, "write", "ses_1"));
    let update = next(&events, |event| {
        matches!(event, AgentEvent::PermissionAsked(_))
    });
    assert_eq!(update.session, session);
    let AgentEvent::PermissionAsked(request) = update.event else {
        unreachable!("filtered above");
    };
    assert_eq!(request.action, "mcp__openae__write");
    harness
        .decide(&session, &request.id, PermissionDecision::AllowOnce)
        .expect("decided");
    let done = hear(&mut socket);
    assert_eq!(done["id"], 3);
    assert_eq!(
        done["result"]["content"][0]["text"],
        r#"ses_1 write {"a":1}"#
    );
    next(&events, |event| {
        matches!(event, AgentEvent::PermissionSettled { .. })
    });

    // Given up while it waits for the user: its card goes, and nothing is
    // done.
    say(&mut socket, &call(4, "write", "ses_1"));
    next(&events, |event| {
        matches!(event, AgentEvent::PermissionAsked(_))
    });
    say(
        &mut socket,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": 4 }
        }),
    );
    next(&events, |event| {
        matches!(event, AgentEvent::PermissionSettled { .. })
    });
    assert_eq!(hear(&mut socket)["result"]["isError"], true);

    // The tools go with the harness.
    drop(harness);
    assert!(socket.read().is_err());
}
