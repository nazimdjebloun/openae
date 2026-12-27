//! Live smoke test for the Grok ACP adapter. Talks to the user's signed-in
//! `grok` CLI, so it is ignored by default:
//! `cargo test -p agent --test grok_live -- --ignored --nocapture`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use agent::events::FormValue;
use agent::{
    AgentEvent, GrokHarness, Harness, PermissionDecision, QuestionField, SessionSetup, TurnOutcome,
};

fn temp_folder(tag: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("openae-grok-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temp dir");
    folder
}

fn always_approve_setup() -> SessionSetup {
    SessionSetup {
        mode: Some("default".to_owned()),
        permission: Some("always-approve".to_owned()),
        ..SessionSetup::default()
    }
}

fn answer_question(
    harness: &GrokHarness,
    session: &agent::SessionRef,
    question: &agent::Question,
) -> String {
    let mut answers = BTreeMap::new();
    let mut chosen = "Blue".to_string();
    for field in &question.fields {
        match field {
            QuestionField::MultiChoice { key, options, .. } => {
                let pick = options
                    .iter()
                    .find(|option| option.eq_ignore_ascii_case("blue"))
                    .or_else(|| options.first())
                    .cloned()
                    .unwrap_or_else(|| chosen.clone());
                chosen = pick.clone();
                answers.insert(key.clone(), FormValue::Choices(vec![pick]));
            }
            QuestionField::Text { key, .. } => {
                answers.insert(key.clone(), FormValue::Text(chosen.clone()));
            }
            _ => {}
        }
    }
    harness
        .answer(session, &question.id, answers)
        .expect("answer question");
    chosen
}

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

#[test]
#[ignore = "talks to Grok on the user's account"]
fn grok_effort_follows_advertised_config_options() {
    let folder = temp_folder("effort");
    let harness = GrokHarness::start().expect("grok");
    let setup = SessionSetup {
        mode: Some("default".to_owned()),
        permission: Some("ask".to_owned()),
        ..SessionSetup::default()
    };
    let session = harness.create_session(&folder, &setup).expect("session");
    let catalog = harness.catalog(Some(&folder)).expect("catalog");
    let model = catalog.default_model.clone().expect("default model");
    println!("catalog efforts: {:?}", catalog.efforts_for(&model));
    match catalog.efforts_for(&model) {
        Some(efforts) => {
            assert!(!efforts.levels.is_empty());
            let level = efforts.levels.last().expect("level").to_string();
            harness
                .set_effort(&session, Some(&level))
                .expect("set advertised effort");
            println!("set advertised effort: {level}");
        }
        None => {
            println!("provider advertises no reasoning effort; keeping its default");
            assert!(
                harness.set_effort(&session, Some("high")).is_err(),
                "an unadvertised level must not be sent"
            );
        }
    }
    harness.end_all(&session, &[]);
}

#[test]
#[ignore = "talks to Grok on the user's account"]
fn grok_titles_are_named_and_marked() {
    let folder = temp_folder("titles");
    let harness = GrokHarness::start().expect("grok");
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
            "Explain in one short sentence why the sky looks blue during the day.",
        )
        .expect("sent");
    let mut live_title = None;
    let mut finished = false;
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        let update = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("quiet");
        if update.session.provider_session_id != session.provider_session_id {
            continue;
        }
        match update.event {
            AgentEvent::TitleChanged { title } => {
                println!("live title: {title:?}");
                live_title = Some(title);
            }
            AgentEvent::TurnCompleted(outcome) => {
                println!("outcome: {outcome:?}");
                assert_eq!(outcome, TurnOutcome::Completed);
                finished = true;
                break;
            }
            _ => {}
        }
    }
    assert!(finished, "turn did not finish");
    if live_title.is_none() {
        let wait = Duration::from_secs(20);
        while let Ok(update) = events.recv_timeout(wait) {
            if update.session.provider_session_id != session.provider_session_id {
                continue;
            }
            if let AgentEvent::TitleChanged { title } = update.event {
                println!("late live title: {title:?}");
                live_title = Some(title);
                break;
            }
        }
    }
    if let Some(title) = &live_title {
        assert!(!title.trim().is_empty());
    }
    let summaries = harness.list_sessions(&folder).expect("list");
    let summary = summaries
        .iter()
        .find(|summary| summary.session == session)
        .expect("session in list");
    println!("session summary: {summary:?}");
    assert!(
        summary.named,
        "Grok names its sessions; the list summary must say so"
    );
    let title = summary.title.clone();
    let marked = agent::titles::marked(&title);
    harness.set_title(&session, &marked).expect("mark title");
    let marked_summaries = harness.list_sessions(&folder).expect("marked list");
    let marked_summary = marked_summaries
        .iter()
        .find(|summary| summary.session == session)
        .expect("session in marked list");
    println!("marked summary: {marked_summary:?}");
    assert_eq!(marked_summary.title, marked);
}

#[test]
#[ignore = "talks to Grok on the user's account"]
fn grok_asks_user_question_and_continues() {
    let folder = temp_folder("question");
    let harness = GrokHarness::start().expect("grok");
    let session = harness
        .create_session(&folder, &always_approve_setup())
        .expect("session");
    let events = harness.events();
    harness
        .send(
            &session,
            "Call the ask_user_question tool now to ask me \"Which color do you prefer?\" with options \"Red\" and \"Blue\". Do not guess. After I answer, reply with only the chosen color.",
        )
        .expect("sent");
    let mut asked = false;
    let mut chosen = String::new();
    let mut reply = String::new();
    loop {
        let update = events
            .recv_timeout(Duration::from_secs(180))
            .expect("quiet");
        if update.session.provider_session_id != session.provider_session_id {
            continue;
        }
        match update.event {
            AgentEvent::QuestionAsked(question) => {
                println!("question: {question:?}");
                asked = true;
                chosen = answer_question(&harness, &session, &question);
            }
            AgentEvent::PermissionAsked(request) => {
                println!("permission: {} {:?}", request.action, request.title);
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
    println!("chosen: {chosen:?} reply: {reply:?}");
    assert!(asked, "Grok did not ask through ask_user_question");
    assert!(
        reply.to_lowercase().contains(&chosen.to_lowercase()),
        "reply did not carry the answer: {reply:?}"
    );
    harness.end_all(&session, &[]);
}

#[test]
#[ignore = "talks to Grok on the user's account"]
fn grok_plan_approval_round_trip() {
    for approve in [true, false] {
        let folder = temp_folder(if approve { "plan-ok" } else { "plan-no" });
        let harness = GrokHarness::start().expect("grok");
        let setup = SessionSetup {
            mode: Some("plan".to_owned()),
            permission: Some("always-approve".to_owned()),
            ..SessionSetup::default()
        };
        let session = harness.create_session(&folder, &setup).expect("session");
        let events = harness.events();
        harness
            .send(
                &session,
                "Plan the smallest change to README.md: add one line saying \"Hello from openAE\". Do not edit README.md yet. Write the plan, then call exit_plan_mode so I can approve it.",
            )
            .expect("sent");
        let mut asked = false;
        let mut reply = String::new();
        let mut switched_to_agent = false;
        let deadline = Instant::now() + Duration::from_secs(180);
        loop {
            let update = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("quiet");
            if update.session.provider_session_id != session.provider_session_id {
                continue;
            }
            match update.event {
                AgentEvent::PermissionAsked(request) if request.action == "exit_plan_mode" => {
                    println!("plan approval asked: {}", request.title);
                    asked = true;
                    harness
                        .decide(
                            &session,
                            &request.id,
                            if approve {
                                PermissionDecision::AllowOnce
                            } else {
                                PermissionDecision::Deny
                            },
                        )
                        .expect("decided");
                }
                AgentEvent::PermissionAsked(request) => {
                    println!("other permission: {} {:?}", request.action, request.title);
                    harness
                        .decide(&session, &request.id, PermissionDecision::AllowOnce)
                        .expect("decided");
                }
                AgentEvent::QuestionAsked(question) => {
                    println!("question while planning: {question:?}");
                    answer_question(&harness, &session, &question);
                }
                AgentEvent::ModeChanged { mode } => {
                    println!("mode changed: {mode}");
                    if mode == "default" {
                        switched_to_agent = true;
                    }
                }
                AgentEvent::TextDelta { delta } => reply.push_str(&delta),
                AgentEvent::TurnCompleted(outcome) => {
                    println!("outcome: {outcome:?} reply: {reply:?}");
                    assert_eq!(outcome, TurnOutcome::Completed);
                    break;
                }
                _ => {}
            }
        }
        assert!(asked, "Grok did not present a plan for approval");
        if approve {
            assert!(switched_to_agent, "approving the plan leaves plan mode");
        }
        harness.end_all(&session, &[]);
    }
}

/// A live test on a Free account can run out of quota partway through. A
/// quota refusal is reported and skips the test rather than looking like an
/// adapter bug; other failures still fail.
fn completed_or_rate_limited(outcome: &TurnOutcome) -> bool {
    if let TurnOutcome::Failed { error } = outcome
        && error.category == agent::ErrorCategory::RateLimit
    {
        println!("skipped live verification: account usage limit: {error:?}");
        return false;
    }
    assert_eq!(outcome, &TurnOutcome::Completed);
    true
}

#[test]
#[ignore = "talks to Grok on the user's account"]
fn grok_background_task_activity() {
    let folder = temp_folder("background");
    let harness = GrokHarness::start().expect("grok");
    let session = harness
        .create_session(&folder, &always_approve_setup())
        .expect("session");
    let events = harness.events();
    harness
        .send(
            &session,
            "Use the run_terminal_command tool with block_until_ms set to 0 to start `ping -n 40 127.0.0.1` in the background. Do not wait for it to finish. Reply with only STARTED after the tool returns a task id.",
        )
        .expect("sent");
    let mut background = None;
    loop {
        let update = events
            .recv_timeout(Duration::from_secs(180))
            .expect("quiet");
        if update.session.provider_session_id != session.provider_session_id {
            continue;
        }
        match update.event {
            AgentEvent::PermissionAsked(request) => {
                println!("permission: {} {:?}", request.action, request.title);
                harness
                    .decide(&session, &request.id, PermissionDecision::AllowOnce)
                    .expect("decided");
            }
            AgentEvent::ActivityUpdated(activity)
                if activity.kind == agent::activity::ActivityKind::BackgroundTask =>
            {
                println!(
                    "background activity: {} {:?} stop={:?}",
                    activity.id, activity.status, activity.stop_handle
                );
                if activity.stop_handle.is_some() {
                    background = Some(activity);
                }
            }
            AgentEvent::ToolStarted { title, summary, .. } => {
                println!("tool: {title:?} {summary:?}");
            }
            AgentEvent::TurnCompleted(outcome) => {
                println!("background outcome: {outcome:?}");
                if !completed_or_rate_limited(&outcome) {
                    harness.end_all(&session, &[]);
                    return;
                }
                break;
            }
            _ => {}
        }
    }
    let activity = background.expect("background task activity");
    harness
        .stop_activity(&session, &activity.id, activity.stop_handle.as_deref())
        .expect("stop background task");
    harness.end_all(&session, &[]);
}

#[test]
#[ignore = "talks to Grok on the user's account"]
fn grok_subagent_activity() {
    let folder = temp_folder("subagent");
    let harness = GrokHarness::start().expect("grok");
    let session = harness
        .create_session(&folder, &always_approve_setup())
        .expect("session");
    let events = harness.events();
    harness
        .send(
            &session,
            "Use the spawn_subagent tool with description \"Summarize AGENTS\" and prompt \"Read AGENTS.md in the current directory and reply with one short sentence summarizing it. Do not edit any files.\" Wait for the subagent's result using get_command_or_subagent_output, then reply with that one-sentence summary.",
        )
        .expect("sent");
    let mut spawned = false;
    let mut finished = false;
    let mut reply = String::new();
    let deadline = Instant::now() + Duration::from_secs(240);
    loop {
        let update = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("quiet");
        if update.session.provider_session_id != session.provider_session_id {
            continue;
        }
        match update.event {
            AgentEvent::PermissionAsked(request) => {
                println!(
                    "subagent permission: {} {:?}",
                    request.action, request.title
                );
                harness
                    .decide(&session, &request.id, PermissionDecision::AllowOnce)
                    .expect("decided");
            }
            AgentEvent::ActivityUpdated(activity)
                if activity.kind == agent::activity::ActivityKind::Subagent =>
            {
                println!(
                    "subagent activity: {} {:?} output={:?} stop={:?}",
                    activity.id, activity.status, activity.output, activity.stop_handle
                );
                if activity.stop_handle.is_some() {
                    spawned = true;
                }
                if spawned && activity.status == agent::activity::ActivityStatus::Completed {
                    finished = true;
                }
            }
            AgentEvent::TextDelta { delta } => reply.push_str(&delta),
            AgentEvent::TurnCompleted(outcome) => {
                println!("subagent outcome: {outcome:?} reply: {reply:?}");
                if !completed_or_rate_limited(&outcome) {
                    harness.end_all(&session, &[]);
                    return;
                }
                break;
            }
            _ => {}
        }
    }
    assert!(spawned, "subagent activity was not reported");
    assert!(finished, "subagent finish was not reported");
    assert!(
        !reply.trim().is_empty(),
        "subagent summary reached the reply"
    );
    harness.end_all(&session, &[]);
}
