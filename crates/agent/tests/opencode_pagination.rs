//! OpenCode transcript pagination and ordering against a local stub server.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use agent::Harness;
use agent::events::{SessionRef, TranscriptEntry, TranscriptItem};
use agent::opencode::OpenCodeHarness;

fn response(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

#[test]
fn transcript_pages_follow_the_cursor_in_oldest_first_order() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub server");
    let address = listener.local_addr().expect("stub address");
    let requested = Arc::new(Mutex::new(Vec::<String>::new()));
    let requested_by_server = requested.clone();

    let server = std::thread::spawn(move || {
        for _ in 0..4 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("request line");
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
            requested_by_server.lock().unwrap().push(path.clone());
            // Drain headers so the client can finish writing its request.
            let mut header = String::new();
            loop {
                header.clear();
                reader.read_line(&mut header).expect("header");
                if header == "\r\n" || header == "\n" || header.is_empty() {
                    break;
                }
            }
            let body = if path.starts_with("/api/info") {
                response(r#"{"version":"test-stub"}"#)
            } else if path.starts_with("/api/event") {
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_owned()
            } else if path.contains("cursor=c1") {
                response(
                    r#"{"data":[{"id":"m2","time":{"created":2,"completed":3},"type":"assistant","content":[{"type":"reasoning","text":"secret"},{"type":"text","text":"world"}]}]}"#,
                )
            } else {
                response(
                    r#"{"data":[{"id":"m1","time":{"created":1},"type":"user","text":"hello"}],"cursor":{"next":"c1"}}"#,
                )
            };
            stream.write_all(body.as_bytes()).expect("write response");
        }
    });

    let harness =
        OpenCodeHarness::connect_with_password(format!("http://{address}"), None).expect("connect");
    let items: Vec<TranscriptItem> = harness
        .transcript_items(&SessionRef {
            provider_session_id: "ses_test".to_owned(),
        })
        .expect("transcript");

    let keys: Vec<Option<&str>> = items.iter().map(|item| item.key.as_deref()).collect();
    assert_eq!(
        keys,
        vec![Some("m1:user"), Some("m2:part:0"), Some("m2:part:1"),]
    );
    assert_eq!(
        items
            .iter()
            .map(|item| item.entry.clone())
            .collect::<Vec<_>>(),
        vec![
            TranscriptEntry::User {
                text: "hello".into(),
            },
            TranscriptEntry::Reasoning {
                text: "secret".into(),
            },
            TranscriptEntry::AssistantText {
                text: "world".into(),
            },
        ]
    );
    assert!(items.iter().all(|item| item.complete));

    let paths = requested.lock().unwrap().clone();
    let first_page = paths
        .iter()
        .find(|path| path.contains("/api/session/ses_test/message") && !path.contains("cursor="))
        .expect("first transcript page requested");
    assert!(first_page.contains("order=asc"), "got {first_page}");
    assert!(first_page.contains("limit=200"), "got {first_page}");
    let next_page = paths
        .iter()
        .find(|path| path.contains("cursor=c1"))
        .expect("cursor page requested");
    assert!(!next_page.contains("order="), "got {next_page}");
    drop(harness);
    server.join().expect("stub server");
}
