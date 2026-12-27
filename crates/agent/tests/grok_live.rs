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
