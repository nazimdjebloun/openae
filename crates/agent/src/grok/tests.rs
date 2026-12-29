use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use crate::events::{ModeAccess, QuestionField};

use super::data::{grok_modes, grok_permissions, parse_models, parse_modes, parse_session_list};
use super::events::{
    handle_extension_update, handle_permission_mode_update, handle_server_request,
    handle_session_update, usage_from_prompt,
};
use super::session::PermissionOption;
use super::*;

struct SharedWriter(Arc<Mutex<Vec<u8>>>);

impl Write for SharedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn test_session(id: &str) -> (Arc<Session>, Receiver<SessionUpdate>, Arc<Mutex<Vec<u8>>>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let output = Arc::new(Mutex::new(Vec::new()));
    let session = Arc::new(Session {
        id: Mutex::new(id.to_string()),
        writer: Mutex::new(Some(Box::new(SharedWriter(output.clone())))),
        child: Mutex::new(None),
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicI64::new(1),
        state: Mutex::new(SessionState {
            alive: true,
            directory: PathBuf::from("."),
            setup: SessionSetup::default(),
            streaming: None,
            prompt_active: false,
            pending: Vec::new(),
            next_request: 0,
            replay: Vec::new(),
            loading_replay: false,
            last_stderr: VecDeque::new(),
            model: Some("grok-4.7".to_string()),
            mode: None,
            permission: None,
            effort_levels: Vec::new(),
            effort_model: None,
            catalog_pending: false,
            reported_title: None,
        }),
        catalog: Arc::new(Mutex::new(CatalogState::default())),
        tx,
        stop: std::sync::atomic::AtomicBool::new(false),
    });
    (session, rx, output)
}

fn test_harness(session: &Arc<Session>) -> GrokHarness {
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut sessions = HashMap::new();
    sessions.insert(session.id(), session.clone());
    GrokHarness {
        tx,
        rx,
        sessions: Mutex::new(sessions),
        directories: Mutex::new(HashMap::new()),
        catalog: Arc::clone(&session.catalog),
        tools: None,
    }
}

fn written_messages(output: &Arc<Mutex<Vec<u8>>>) -> Vec<Value> {
    String::from_utf8_lossy(&output.lock())
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn session_ref(session: &Session) -> SessionRef {
    SessionRef {
        provider_session_id: session.id(),
    }
}

fn effort_options(levels: &[&str], current: &str) -> Value {
    let options: Vec<Value> = levels
        .iter()
        .map(|level| json!({ "value": level, "name": level }))
        .collect();
    json!([{
        "id": "reasoning_effort",
        "name": "Reasoning Effort",
        "category": "thought_level",
        "type": "select",
        "currentValue": current,
        "options": options,
    }])
}

fn events_of(rx: &Receiver<SessionUpdate>, session: &Session) -> Vec<AgentEvent> {
    let id = session.id();
    let mut events = Vec::new();
    while let Ok(update) = rx.try_recv() {
        if update.session.provider_session_id == id {
            events.push(update.event);
        }
    }
    events
}

#[test]
fn parses_grok_models_output() {
    let text = "\nDefault model: grok-4.7\n\nAvailable models:\n  * grok-4.7 (default)\n  * grok-4.6-fast\n";
    let (models, default) = parse_models(text);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].model_id, "grok-4.7");
    assert_eq!(models[0].name, "Grok 4.7");
    assert_eq!(models[1].name, "Grok 4.6 Fast");
    assert_eq!(default.as_deref(), Some("grok-4.7"));
}

#[test]
fn maps_tool_calls_and_text() {
    let updates = vec![
        json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Hi"}}),
        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"think"}}),
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello"}}),
        json!({"sessionUpdate":"tool_call","toolCallId":"t1","title":"Read","kind":"read","rawInput":{"path":"a.rs"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","rawOutput":{"lines":3}}),
    ];
    let entries = transcript_from_updates(&updates);
    assert_eq!(entries[0], TranscriptEntry::User { text: "Hi".into() });
    assert_eq!(
        entries[1],
        TranscriptEntry::Reasoning {
            text: "think".into()
        }
    );
    assert_eq!(
        entries[2],
        TranscriptEntry::AssistantText {
            text: "Hello".into()
        }
    );
    assert!(matches!(
        &entries[3],
        TranscriptEntry::Tool {
            id,
            name,
            ok: Some(true),
            ..
        } if id == "t1" && name == "Read"
    ));
}

#[test]
fn session_list_and_prompt_usage_map_to_universal_shapes() {
    let list = json!({
        "sessions": [{
            "sessionId": "s1",
            "title": "Fix the login bug",
            "updatedAt": "2026-12-27T10:00:00Z",
            "modelId": "grok-4.7"
        }]
    });
    let summaries = parse_session_list(&list);
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].session.provider_session_id, "s1");
    assert_eq!(summaries[0].title, "Fix the login bug");
    assert!(summaries[0].named, "Grok names its sessions");
    assert_eq!(summaries[0].model.as_ref().unwrap().model_id, "grok-4.7");

    let unnamed = parse_session_list(&json!({
        "sessions": [{ "sessionId": "s2", "updatedAt": 1 }]
    }));
    assert_eq!(unnamed[0].title, "Grok session");
    assert!(!unnamed[0].named);

    let response = json!({
        "stopReason": "end_turn",
        "_meta": {
            "inputTokens": 100,
            "outputTokens": 20,
            "cachedReadTokens": 30,
            "reasoningTokens": 5,
            "usage": { "cacheCreationTokens": 4 }
        }
    });
    let usage = usage_from_prompt(&response).expect("usage");
    assert_eq!(usage.tokens.input, 100);
    assert_eq!(usage.tokens.output, 20);
    assert_eq!(usage.tokens.cache_read, 30);
    assert_eq!(usage.tokens.cache_write, 4);
    assert_eq!(usage.tokens.reasoning, 5);
    assert!(usage.tokens_of_turn);
}

#[test]
fn new_session_ids_are_uuids() {
    let one = new_uuid();
    let two = new_uuid();
    assert_ne!(one, two);
    assert_eq!(one.len(), 36);
    assert_eq!(one.as_bytes()[8], b'-');
    assert_eq!(one.as_bytes()[13], b'-');
    assert_eq!(one.as_bytes()[14], b'4');
    assert_eq!(one.as_bytes()[18], b'-');
    assert_eq!(one.as_bytes()[23], b'-');
}

#[test]
fn reads_official_modes_and_uses_fallback_only_when_absent() {
    let modes = json!({
        "currentModeId": "plan",
        "availableModes": [
            { "id": "default", "name": "Agent", "description": "Work on the task" },
            { "id": "plan", "name": "Plan", "description": "Plan first" },
            { "id": "ask", "name": "Ask", "description": "Answer only" }
        ]
    });
    let (parsed, current) = parse_modes(&modes).expect("modes");
    assert_eq!(current, "plan");
    let ids: Vec<&str> = parsed.iter().map(|mode| mode.id.as_str()).collect();
    assert_eq!(ids, vec!["default", "plan", "ask"]);
    assert_eq!(parsed[0].name, "Agent");
    assert_eq!(parsed[1].access, Some(ModeAccess::ReadOnly));
    assert_eq!(parsed[2].access, Some(ModeAccess::ReadOnly));
    let fallback = grok_modes();
    let fallback: Vec<&str> = fallback.iter().map(|mode| mode.id.as_str()).collect();
    assert_eq!(ids, fallback);

    let (session, _, _) = test_session("s1");
    {
        let mut catalog = session.catalog.lock();
        catalog.catalog = Some(Catalog {
            agents: grok_modes(),
            ..Catalog::default()
        });
    }
    let response = json!({ "modes": modes });
    let mut state = session.state.lock();
    assert!(session.apply_modes(&mut state, &response, true));
    assert_eq!(state.mode.as_deref(), Some("plan"));
    let catalog = session.catalog.lock();
    assert_eq!(catalog.modes.as_ref().map(Vec::len), Some(3));
    assert_eq!(catalog.default_agent.as_deref(), Some("plan"));
    assert_eq!(
        catalog.catalog.as_ref().unwrap().default_agent.as_deref(),
        Some("plan")
    );
    assert_eq!(catalog.catalog.as_ref().unwrap().agents[1].name, "Plan");
}

#[test]
fn incoming_permission_mode_changes_are_reflected() {
    let (session, rx, _) = test_session("s1");
    session.state.lock().permission = Some("auto".to_string());
    // A bare yolo toggle off must not clear auto mode.
    handle_permission_mode_update(&json!({ "sessionId": "s1", "yolo_mode": false }), &session);
    assert_eq!(session.state.lock().permission.as_deref(), Some("auto"));
    assert!(events_of(&rx, &session).is_empty());

    handle_permission_mode_update(&json!({ "sessionId": "s1", "yolo_mode": true }), &session);
    assert_eq!(
        session.state.lock().permission.as_deref(),
        Some("always-approve")
    );
    assert_eq!(
        events_of(&rx, &session),
        vec![AgentEvent::PermissionChanged {
            permission: "always-approve".to_string()
        }]
    );

    handle_permission_mode_update(
        &json!({ "sessionId": "s1", "permission_mode": "ask" }),
        &session,
    );
    assert_eq!(session.state.lock().permission.as_deref(), Some("ask"));
    assert_eq!(
        events_of(&rx, &session),
        vec![AgentEvent::PermissionChanged {
            permission: "ask".to_string()
        }]
    );
}

#[test]
fn grok_offers_independent_agent_and_permission_axes() {
    let modes = grok_modes();
    let permissions = grok_permissions();
    assert_eq!(
        crate::events::mode_for_new_chats(&modes, None).map(|mode| mode.id.as_str()),
        Some("default")
    );
    assert_eq!(
        crate::events::permission_for_new_chats(&permissions, None).map(|mode| mode.id.as_str()),
        Some("always-approve")
    );
    assert_eq!(permissions.len(), 3);
}

#[test]
fn permission_choices_follow_the_decision() {
    let options = vec![
        PermissionOption {
            id: "a1".into(),
            kind: "allow_once".into(),
        },
        PermissionOption {
            id: "a2".into(),
            kind: "allow_always".into(),
        },
        PermissionOption {
            id: "r1".into(),
            kind: "reject_once".into(),
        },
    ];
    assert_eq!(
        choose_option(&options, PermissionDecision::AllowOnce).as_deref(),
        Some("a1")
    );
    assert_eq!(
        choose_option(&options, PermissionDecision::AllowAlways).as_deref(),
        Some("a2")
    );
    assert_eq!(
        choose_option(&options, PermissionDecision::Deny).as_deref(),
        Some("r1")
    );
}

#[test]
fn title_notifications_are_reported_and_empty_unpins_are_ignored() {
    let (session, rx, _) = test_session("s1");
    handle_session_update(
        &json!({
            "sessionId": "s1",
            "update": { "sessionUpdate": "session_info_update", "title": "Greeting" }
        }),
        &session,
    );
    handle_extension_update(
        &json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "session_summary_generated",
                "sessionSummary": "Better greeting"
            }
        }),
        &session,
    );
    handle_session_update(
        &json!({
            "sessionId": "s1",
            "update": { "sessionUpdate": "session_info_update", "title": "" }
        }),
        &session,
    );
    let events = events_of(&rx, &session);
    assert_eq!(
        events,
        vec![
            AgentEvent::TitleChanged {
                title: "Greeting".to_string()
            },
            AgentEvent::TitleChanged {
                title: "Better greeting".to_string()
            },
        ]
    );
}

#[test]
fn effort_comes_only_from_advertised_config_options() {
    let (session, _, _) = test_session("s1");
    let mut state = session.state.lock();

    let free = json!({
        "models": { "currentModelId": "grok-4.7" },
        "configOptions": [{
            "id": "model",
            "category": "model",
            "type": "select",
            "currentValue": "grok-4.7",
            "options": [{ "value": "grok-4.7", "name": "Grok 4.7" }]
        }]
    });
    assert!(!session.apply_config_options(&mut state, &free));
    assert!(state.effort_levels.is_empty());
    assert!(!state.offers_effort("high"));

    let advertised = json!({
        "models": { "currentModelId": "grok-4.7" },
        "configOptions": effort_options(&["low", "medium", "high"], "high")
    });
    assert!(session.apply_config_options(&mut state, &advertised));
    assert_eq!(state.effort_levels, ["low", "medium", "high"]);
    assert!(state.offers_effort("high"));
    let learned = session
        .catalog
        .lock()
        .learned_efforts
        .get("grok-4.7")
        .cloned()
        .expect("learned effort");
    assert_eq!(learned.levels, ["low", "medium", "high"]);
    assert_eq!(learned.default.as_deref(), Some("high"));

    // A later current value does not replace the model's remembered default.
    assert!(!session.apply_config_options(
        &mut state,
        &json!({ "configOptions": effort_options(&["low", "medium", "high"], "low") })
    ));
    let learned = session
        .catalog
        .lock()
        .learned_efforts
        .get("grok-4.7")
        .cloned()
        .expect("still learned");
    assert_eq!(learned.default.as_deref(), Some("high"));

    // A model without the option stops offering effort.
    assert!(session.apply_config_options(
        &mut state,
        &json!({ "configOptions": [{
                "id": "model", "category": "model", "type": "select",
                "currentValue": "grok-4.7",
                "options": [{ "value": "grok-4.7", "name": "Grok 4.7" }]
            }] })
    ));
    assert!(state.effort_levels.is_empty());
    assert!(
        !session
            .catalog
            .lock()
            .learned_efforts
            .contains_key("grok-4.7")
    );
}

#[test]
fn config_option_update_refreshes_the_catalog() {
    let (session, rx, _) = test_session("s1");
    let update = json!({
        "sessionId": "s1",
        "update": {
            "sessionUpdate": "config_option_update",
            "configOptions": effort_options(&["low", "high"], "high")
        }
    });
    handle_session_update(&update, &session);
    assert_eq!(events_of(&rx, &session), vec![AgentEvent::CatalogChanged]);
    assert_eq!(
        session
            .catalog
            .lock()
            .learned_efforts
            .get("grok-4.7")
            .map(|efforts| efforts.levels.clone()),
        Some(vec!["low".to_string(), "high".to_string()])
    );
}

#[test]
fn unsupported_effort_is_rejected_and_setup_uses_provider_default() {
    let (session, _, output) = test_session("s1");
    let harness = test_harness(&session);
    let error = harness
        .set_effort(&session_ref(&session), Some("high"))
        .expect_err("no effort option was advertised");
    assert!(
        error
            .to_string()
            .contains("does not offer reasoning effort")
    );
    assert!(written_messages(&output).is_empty());

    let unknown = SessionSetup {
        effort: Some("high".to_string()),
        ..SessionSetup::default()
    };
    assert!(
        !harness
            .apply_setup(&session, &session.id(), &unknown, false)
            .expect("setup")
    );
    assert!(written_messages(&output).is_empty());
}

#[test]
fn advertised_effort_uses_the_documented_config_option_request() {
    let (session, _, output) = test_session("s1");
    session.state.lock().effort_levels = vec!["low".to_string(), "high".to_string()];
    session.state.lock().effort_model = Some("grok-4.7".to_string());
    let harness = test_harness(&session);
    let sref = session_ref(&session);
    let session_thread = session.clone();
    let handle = std::thread::spawn(move || Harness::set_effort(&harness, &sref, Some("high")));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let request = loop {
        if let Some(message) = written_messages(&output).into_iter().last() {
            break message;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the effort request was never written"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(request["method"], "session/set_config_option");
    assert_eq!(request["params"]["configId"], "reasoning_effort");
    assert_eq!(request["params"]["value"], json!({ "value": "high" }));
    let id = request["id"].as_i64().expect("request id");
    let sender = session_thread
        .pending
        .lock()
        .remove(&id)
        .expect("pending request");
    sender
        .send(Ok(json!({
            "configOptions": effort_options(&["low", "high"], "high")
        })))
        .expect("respond");
    handle.join().expect("thread").expect("set effort");
}

#[test]
fn ask_user_question_round_trips_answers() {
    use std::collections::BTreeMap;
    let (session, rx, output) = test_session("s1");
    let harness = test_harness(&session);
    handle_server_request(
        &json!(7),
        "_x.ai/ask_user_question",
        &json!({
            "sessionId": "s1",
            "toolCallId": "tool-1",
            "mode": "default",
            "questions": [{
                "question": "Which colour?",
                "options": [{ "label": "Red" }, { "label": "Blue" }]
            }]
        }),
        &session,
    );
    let events = events_of(&rx, &session);
    let question = match &events[0] {
        AgentEvent::QuestionAsked(question) => question.clone(),
        other => panic!("expected question, got {other:?}"),
    };
    assert_eq!(question.title, "Grok needs your input");
    assert_eq!(question.fields.len(), 1);
    assert!(matches!(
        &question.fields[0],
        QuestionField::MultiChoice { key, title, options, .. }
            if key == "q0" && title == "Which colour?" && options == &["Red", "Blue"]
    ));
    let mut answers = BTreeMap::new();
    answers.insert(
        "q0".to_string(),
        FormValue::Choices(vec!["Blue".to_string()]),
    );
    harness
        .answer(&session_ref(&session), &question.id, answers)
        .expect("answer");
    let written = written_messages(&output);
    assert_eq!(written[0]["id"], 7);
    assert_eq!(written[0]["result"]["outcome"], "accepted");
    assert_eq!(
        written[0]["result"]["answers"]["Which colour?"],
        json!(["Blue"])
    );
    assert!(
        events_of(&rx, &session)
            .iter()
            .any(|event| matches!(event, AgentEvent::QuestionSettled { id } if id == &question.id))
    );
}

#[test]
fn exit_plan_mode_round_trips_approval_and_denial() {
    for (allow, expected) in [(true, "approved"), (false, "cancelled")] {
        let (session, rx, output) = test_session("s1");
        let harness = test_harness(&session);
        handle_server_request(
            &json!(9),
            "_x.ai/exit_plan_mode",
            &json!({ "sessionId": "s1", "planContent": "# Plan\nDo it" }),
            &session,
        );
        let events = events_of(&rx, &session);
        let request = match &events[0] {
            AgentEvent::PermissionAsked(request) => request.clone(),
            other => panic!("expected permission, got {other:?}"),
        };
        assert_eq!(request.action, "exit_plan_mode");
        assert_eq!(request.resources, vec!["# Plan\nDo it"]);
        harness
            .decide(
                &session_ref(&session),
                &request.id,
                if allow {
                    PermissionDecision::AllowOnce
                } else {
                    PermissionDecision::Deny
                },
            )
            .expect("decide");
        let written = written_messages(&output);
        assert_eq!(written[0]["id"], 9);
        assert_eq!(written[0]["result"]["outcome"], expected);
        let later = events_of(&rx, &session);
        if allow {
            assert!(later.iter().any(|event| matches!(
                event,
                AgentEvent::ModeChanged { mode } if mode == "default"
            )));
        } else {
            assert!(
                !later
                    .iter()
                    .any(|event| matches!(event, AgentEvent::ModeChanged { .. }))
            );
        }
    }
}

#[test]
fn background_tasks_and_subagents_map_to_activities() {
    let (session, rx, _) = test_session("s1");
    handle_extension_update(
        &json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "subagent_spawned",
                "subagentId": "sub1",
                "description": "Read the docs",
                "subagentType": "explore",
                "model": "grok-4.7"
            }
        }),
        &session,
    );
    handle_extension_update(
        &json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "subagent_finished",
                "subagentId": "sub1",
                "status": "completed",
                "output": "done"
            }
        }),
        &session,
    );
    handle_extension_update(
        &json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "task_backgrounded",
                "taskId": "t1",
                "command": "sleep 30",
                "description": "Wait a bit",
                "cwd": "/tmp"
            }
        }),
        &session,
    );
    handle_extension_update(
        &json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "task_completed",
                "taskSnapshot": { "taskId": "t1", "exitCode": 0, "command": "sleep 30" }
            }
        }),
        &session,
    );
    handle_extension_update(
        &json!({
            "sessionId": "s1",
            "update": {
                "sessionUpdate": "monitor_event",
                "taskId": "t1",
                "eventText": "still running"
            }
        }),
        &session,
    );
    let events = events_of(&rx, &session);
    assert!(matches!(
        &events[0],
        AgentEvent::ActivityUpdated(activity)
            if activity.id == "grok:sub:sub1"
                && activity.kind == crate::activity::ActivityKind::Subagent
                && activity.stop_handle.as_deref() == Some("subagent:sub1")
    ));
    assert!(matches!(
        &events[1],
        AgentEvent::ActivityUpdated(activity)
            if activity.id == "grok:sub:sub1"
                && activity.status == crate::activity::ActivityStatus::Completed
    ));
    assert!(matches!(
        &events[2],
        AgentEvent::ActivityUpdated(activity)
            if activity.id == "grok:task:t1"
                && activity.kind == crate::activity::ActivityKind::BackgroundTask
                && activity.stop_handle.as_deref() == Some("task:t1")
                && activity.command.as_deref() == Some("sleep 30")
    ));
    assert!(matches!(
        &events[3],
        AgentEvent::ActivityUpdated(activity)
            if activity.id == "grok:task:t1"
                && activity.status == crate::activity::ActivityStatus::Completed
    ));
    assert!(matches!(
        &events[4],
        AgentEvent::ActivityOutput { id, text }
            if id == "grok:task:t1" && text == "still running\n"
    ));
}
