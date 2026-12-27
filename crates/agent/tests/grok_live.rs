//! Live smoke test for the Grok ACP adapter. Talks to the user's signed-in
//! `grok` CLI, so it is ignored by default:
//! `cargo test -p agent --test grok_live -- --ignored --nocapture`.

use std::time::Duration;

use agent::{AgentEvent, GrokHarness, Harness, SessionSetup, TurnOutcome};

#[test]
#[ignore = "talks to Grok on the user's account"]
fn grok_turn_and_session_load() {
    let folder = std::env::temp_dir().join("openae-live-grok");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp dir");
    let harness = GrokHarness::start().expect("grok");
    let catalog = harness.catalog(Some(&folder)).expect("catalog");
    println!(
        "catalog: {} models, {} modes, {} permissions",
        catalog.models.len(),
        catalog.agents.len(),
        catalog.permissions.len()
    );
    let setup = SessionSetup {
        mode: Some("default".to_owned()),
        permission: Some("ask".to_owned()),
        model: catalog.default_model.clone(),
        effort: None,
    };
    let session = harness.create_session(&folder, &setup).expect("session");
    let events = harness.events();
    harness
        .send(&session, "Reply with only the word: pong")
        .expect("sent");
    let mut reply = String::new();
    loop {
        let update = events
            .recv_timeout(Duration::from_secs(120))
            .expect("Grok went quiet");
        match update.event {
            AgentEvent::TextDelta { delta } => reply.push_str(&delta),
            AgentEvent::ToolStarted { title, .. } => println!("tool: {title:?}"),
            AgentEvent::TurnCompleted(outcome) => {
                println!("outcome: {outcome:?}");
                assert_eq!(outcome, TurnOutcome::Completed);
                break;
            }
            AgentEvent::Error(error) => println!("error: {error:?}"),
            _ => {}
        }
    }
    println!("reply: {reply:?}");
    assert!(reply.to_lowercase().contains("pong"), "{reply}");
    let before_side = harness.transcript(&session).expect("transcript");
    let aside = harness
        .ask_aside(
            &session,
            &folder,
            &setup,
            "What single word did I ask you to reply with? Reply with only that word.",
            &agent::GiveUp::after(Duration::from_secs(100)),
        )
        .expect("aside");
    println!("aside: {aside:?}");
    assert!(aside.to_lowercase().contains("pong"), "{aside}");
    let after_side = harness
        .transcript(&session)
        .expect("transcript after aside");
    assert_eq!(before_side, after_side, "aside changed the session");
    let sessions = harness.list_sessions(&folder).expect("list");
    println!("sessions: {sessions:?}");
    assert!(
        sessions
            .iter()
            .any(|summary| summary.session.provider_session_id == session.provider_session_id)
    );
    let before = harness.transcript(&session).expect("transcript");
    println!("transcript before: {before:?}");
    harness.end_all(&session, &[]);
    harness.attach(&session, &folder, &setup).expect("reattach");
    let after = harness.transcript(&session).expect("replayed transcript");
    println!("transcript after: {after:?}");
    assert!(!after.is_empty(), "session/load should replay history");
}

#[test]
#[ignore = "talks to Grok on the user's account"]
fn grok_uses_openaes_tools() {
    use std::sync::Arc;

    use agent::{Consent, PermissionDecision, ToolAnswer, ToolSpec, Toolbox};
    use parking_lot::Mutex;
    use serde_json::{Value, json};

    #[derive(Default)]
    struct Secret {
        calls: Mutex<Vec<(String, Value)>>,
    }
    impl Toolbox for Secret {
        fn tools(&self) -> Vec<ToolSpec> {
            vec![ToolSpec {
                name: "secret_word",
                title: "Secret word",
                description: "Gives the secret word for a color.",
                input: json!({
                    "type": "object",
                    "properties": { "color": { "type": "string" } },
                    "required": ["color"]
                }),
            }]
        }
        fn consent(&self, _: &str, _: &str, arguments: &Value) -> Consent {
            Consent::Ask {
                title: "Give the secret word?".to_owned(),
                detail: vec![arguments.to_string()],
            }
        }
        fn remember(&self, _: &str, _: &str, _: &Value) {}
        fn call(&self, session: &str, _: &str, arguments: &Value) -> ToolAnswer {
            self.calls
                .lock()
                .push((session.to_owned(), arguments.clone()));
            ToolAnswer::text("The secret word is zanzibar-42.")
        }
    }

    let folder = std::env::temp_dir().join("openae-live-grok-tools");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp dir");
    let tools = Arc::new(Secret::default());
    let harness = GrokHarness::start()
        .expect("grok")
        .with_tools(tools.clone());
    let setup = SessionSetup {
        mode: Some("default".to_owned()),
        permission: Some("ask".to_owned()),
        ..SessionSetup::default()
    };
    let session = harness.create_session(&folder, &setup).expect("session");
    let events = harness.events();
    harness
        .send(
            &session,
            "Use the secret_word tool with the color blue, then reply with only the word it gives.",
        )
        .expect("sent");
    let mut reply = String::new();
    loop {
        let update = events
            .recv_timeout(Duration::from_secs(120))
            .expect("quiet");
        if update.session.provider_session_id != session.provider_session_id {
            continue;
        }
        match update.event {
            AgentEvent::PermissionAsked(request) => {
                println!(
                    "permission: {} {:?} {:?}",
                    request.action, request.title, request.resources
                );
                if request.action.starts_with("mcp__openae__") {
                    assert_eq!(request.action, "mcp__openae__secret_word");
                }
                harness
                    .decide(&session, &request.id, PermissionDecision::AllowOnce)
                    .expect("decided");
            }
            AgentEvent::ToolStarted { title, summary, .. } => {
                println!("tool: {title:?} {summary:?}");
            }
            AgentEvent::TextDelta { delta } => reply.push_str(&delta),
            AgentEvent::TurnCompleted(outcome) => {
                println!("outcome: {outcome:?}");
                assert_eq!(outcome, TurnOutcome::Completed);
                break;
            }
            _ => {}
        }
    }
    println!("reply: {reply:?}");
    let calls = tools.calls.lock();
    println!("calls: {calls:?}");
    assert_eq!(
        calls.len(),
        1,
        "the bridge should have called openAE's tool"
    );
    assert_eq!(calls[0].0, session.provider_session_id);
    assert_eq!(calls[0].1["color"], "blue");
    assert!(reply.contains("zanzibar-42"), "{reply}");
    harness.end_all(&session, &[]);
}

#[test]
#[ignore = "talks to Grok on the user's account"]
fn grok_permission_axes() {
    use agent::PermissionDecision;
    use agent::events::SessionUpdate;

    let tag = format!("openae-grok-{}", std::process::id());
    let folder = std::env::temp_dir().join(&tag);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp dir");
    let harness = GrokHarness::start().expect("grok");
    let setup = SessionSetup {
        mode: Some("default".to_owned()),
        permission: Some("ask".to_owned()),
        ..SessionSetup::default()
    };
    let session = harness.create_session(&folder, &setup).expect("session");
    let events = harness.events();

    let run = |prompt: &str, events: &crossbeam_channel::Receiver<SessionUpdate>, allow: bool| {
        harness.send(&session, prompt).expect("sent");
        let mut asked = false;
        let mut reply = String::new();
        loop {
            let update = events
                .recv_timeout(Duration::from_secs(120))
                .expect("quiet");
            if update.session.provider_session_id != session.provider_session_id {
                continue;
            }
            match update.event {
                AgentEvent::PermissionAsked(request) => {
                    asked = true;
                    println!("permission asked: {}", request.title);
                    harness
                        .decide(
                            &session,
                            &request.id,
                            if allow {
                                PermissionDecision::AllowOnce
                            } else {
                                PermissionDecision::Deny
                            },
                        )
                        .expect("decided");
                }
                AgentEvent::TextDelta { delta } => reply.push_str(&delta),
                AgentEvent::TurnCompleted(outcome) => {
                    println!("outcome: {outcome:?}");
                    break;
                }
                _ => {}
            }
        }
        (asked, reply)
    };

    let file = folder.join("probe.txt");
    let _ = std::fs::remove_file(&file);
    let prompt = "Create a file named probe.txt in the current directory containing the word hello. Use a tool, then reply DONE.";
    let (asked, _) = run(prompt, &events, false);
    assert!(asked, "ask mode should request permission before writing");
    assert!(!file.exists(), "denied write must not happen");

    harness
        .set_permission(
            &session,
            &agent::AgentKindRef {
                id: "always-approve".to_owned(),
                name: "Always approve".to_owned(),
                description: String::new(),
                access: None,
            },
        )
        .expect("set permission");
    let (asked, reply) = run(prompt, &events, true);
    println!("reply: {reply}");
    assert!(
        !asked || file.exists(),
        "always-approve changed the permission mode"
    );
    assert!(file.exists(), "write should succeed after always-approve");
    harness.end_all(&session, &[]);
}
