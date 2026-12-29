use std::io::Write;
use std::path::PathBuf;

use super::data::{
    antigravity_modes, parse_models, parse_modes, parse_session_list, parse_time, split_effort,
};
use super::events::{
    choose_option, handle_server_request, handle_session_update, usage_from_prompt,
};
use super::session::PermissionOption;
use super::*;
use crate::events::{
    AgentEvent, ModeAccess, PermissionDecision, QuestionField, mode_for_new_chats_with_default,
};
use serde_json::json;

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
            model: Some("gemini-helium".to_string()),
            mode: Some("default".to_string()),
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

fn test_harness(session: &Arc<Session>) -> AntigravityHarness {
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut sessions = HashMap::new();
    sessions.insert(session.id(), session.clone());
    AntigravityHarness {
        tx,
        rx,
        sessions: Mutex::new(sessions),
        directories: Mutex::new(HashMap::new()),
        catalog: Arc::clone(&session.catalog),
        tools: None,
        disable_telemetry: std::sync::atomic::AtomicBool::new(false),
        skip_permissions: std::sync::atomic::AtomicBool::new(false),
    }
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
fn parses_antigravity_models_with_efforts() {
    let text = "Fetching available models...\n\
gemini-helium-high\tGemini Helium (High)\n\
gemini-helium-xhigh\tGemini Helium (XHigh)\n\
gemini-helium-medium\tGemini Helium (Medium)\n\
gemini-helium-low\tGemini Helium (Low)\n\
gemini-4-hydrogen-high\tGemini Hydrogen (High)\n";
    let (models, efforts, default) = parse_models(text);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].model_id, "gemini-helium");
    assert_eq!(models[0].name, "Gemini Helium");
    assert_eq!(models[0].provider_id, "google");
    assert_eq!(models[1].model_id, "gemini-4-hydrogen");
    assert_eq!(efforts[0].levels, vec!["low", "medium", "high", "xhigh"]);
    assert_eq!(efforts[1].levels, vec!["high"]);
    assert_eq!(default.as_deref(), Some("gemini-helium"));
}

#[test]
fn splits_flat_model_ids_at_effort_suffix() {
    assert_eq!(
        split_effort("gemini-helium-xhigh"),
        ("gemini-helium", Some("xhigh"))
    );
    assert_eq!(split_effort("gemini-helium"), ("gemini-helium", None));
}

#[test]
fn antigravity_exposes_only_its_own_modes() {
    let modes = antigravity_modes();
    let ids: Vec<&str> = modes.iter().map(|mode| mode.id.as_str()).collect();
    assert_eq!(ids, vec!["default", "accept-edits", "auto", "plan"]);
    assert_eq!(modes[0].access, Some(ModeAccess::Ask));
    assert_eq!(modes[3].access, Some(ModeAccess::ReadOnly));
    assert!(modes.iter().all(|mode| mode.id != "full"));
}

#[test]
fn reads_official_modes_and_keeps_default_non_full() {
    let modes = json!({
        "currentModeId": "auto",
        "availableModes": [
            { "id": "default", "name": "Default", "description": "Ask" },
            { "id": "accept-edits", "name": "Accept edits", "description": "Edits" },
            { "id": "auto", "name": "Auto", "description": "Safe" },
            { "id": "plan", "name": "Plan", "description": "Plan" }
        ]
    });
    let (parsed, current) = parse_modes(&modes).expect("modes");
    assert_eq!(current, "auto");
    assert_eq!(parsed.len(), 4);
    assert_eq!(parsed[3].id, "plan");
    assert!(parsed.iter().all(|mode| mode.id != "full"));
    let picked = mode_for_new_chats_with_default(&parsed, Some(&current), None).unwrap();
    assert_eq!(picked.id, "auto");
    let fallback_modes = antigravity_modes();
    let fallback = mode_for_new_chats_with_default(&fallback_modes, Some("default"), None).unwrap();
    assert_eq!(fallback.id, "default");
    let missing =
        mode_for_new_chats_with_default(&fallback_modes, Some("not-a-mode"), None).unwrap();
    assert_ne!(missing.access, Some(ModeAccess::Full));
}

#[test]
fn loading_session_mode_and_mode_updates_do_not_change_provider_default() {
    let (session, _rx, _output) = test_session("s1");
    {
        let mut catalog = session.catalog.lock();
        catalog.catalog = Some(Catalog {
            agents: antigravity_modes(),
            default_agent: Some("default".to_string()),
            ..Catalog::default()
        });
        catalog.modes = Some(antigravity_modes());
        catalog.default_agent = Some("default".to_string());
    }
    let response = json!({
        "modes": {
            "currentModeId": "accept-edits",
            "availableModes": [
                { "id": "default", "name": "Default" },
                { "id": "accept-edits", "name": "Accept edits" },
                { "id": "plan", "name": "Plan" }
            ]
        }
    });
    {
        let mut state = session.state.lock();
        session.apply_modes(&mut state, &response, false);
        assert_eq!(state.mode.as_deref(), Some("accept-edits"));
    }
    assert_eq!(
        session.catalog.lock().default_agent.as_deref(),
        Some("default")
    );
    handle_session_update(
        &json!({
            "sessionId": "s1",
            "update": { "sessionUpdate": "current_mode_update", "currentModeId": "plan" }
        }),
        &session,
    );
    assert_eq!(session.state.lock().mode.as_deref(), Some("plan"));
    assert_eq!(
        session.catalog.lock().default_agent.as_deref(),
        Some("default")
    );
}

#[test]
fn deny_never_selects_an_allow_option() {
    let options = vec![
        PermissionOption {
            id: "allow1".to_string(),
            kind: "allow_always".to_string(),
        },
        PermissionOption {
            id: "other".to_string(),
            kind: "something_else".to_string(),
        },
    ];
    assert_eq!(choose_option(&options, PermissionDecision::Deny), None);
}

#[test]
fn permission_requests_are_held_and_settled_when_the_turn_ends() {
    let (session, rx, _output) = test_session("s1");
    let params = json!({
        "sessionId": "s1",
        "toolCall": { "title": "Run command", "kind": "execute" },
        "options": [
            { "optionId": "allow1", "kind": "allow_once" },
            { "optionId": "deny1", "kind": "reject_once" }
        ]
    });
    handle_server_request(&json!(7), "session/request_permission", &params, &session);
    assert_eq!(session.state.lock().pending.len(), 1);
    assert!(
        events_of(&rx, &session)
            .iter()
            .any(|event| matches!(event, AgentEvent::PermissionAsked(_)))
    );
    super::events::finish_prompt(&session, Ok(json!({ "stopReason": "end_turn" })));
    assert!(session.state.lock().pending.is_empty());
    assert!(
        events_of(&rx, &session)
            .iter()
            .any(|event| matches!(event, AgentEvent::PermissionSettled { .. }))
    );
}

#[test]
fn reads_title_and_time_from_session_list() {
    let response = json!({
        "sessions": [
            {
                "sessionId": "s1",
                "title": "Named",
                "updatedAt": "2026-12-29T12:00:00+02:00"
            },
            { "sessionId": "s2" }
        ]
    });
    let list = parse_session_list(&response);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].title, "Named");
    assert!(list[0].named);
    assert_eq!(
        list[0].updated_unix,
        parse_time("2026-12-29T10:00:00Z"),
        "12:00+02:00 equals 10:00 UTC"
    );
    assert_eq!(list[1].title, "New session");
    assert!(!list[1].named);
}

#[test]
fn reads_turn_usage_from_prompt_meta() {
    let response = json!({
        "_meta": {
            "antigravity": {
                "turnUsage": {
                    "inputTokens": 100,
                    "outputTokens": 20,
                    "thinkingTokens": 5,
                    "cacheReadTokens": 30
                }
            }
        }
    });
    let usage = usage_from_prompt(&response).expect("usage");
    assert_eq!(usage.tokens.input, 100);
    assert_eq!(usage.tokens.output, 20);
    assert_eq!(usage.tokens.reasoning, 5);
    assert_eq!(usage.tokens.cache_read, 30);
    assert!(usage.tokens_of_turn);
    assert!(usage_from_prompt(&json!({})).is_none());
}

#[test]
fn maps_single_choice_and_array_enum_elicitations() {
    let (session, rx, _output) = test_session("s1");
    handle_server_request(
        &json!(10),
        "elicitation/create",
        &json!({
            "sessionId": "s1",
            "message": "Pick values",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "one": { "type": "string", "title": "One", "enum": ["a", "b"] },
                    "many": {
                        "type": "array",
                        "title": "Many",
                        "items": { "type": "string", "enum": ["x", "y"] }
                    }
                }
            }
        }),
        &session,
    );
    let question = events_of(&rx, &session)
        .into_iter()
        .find_map(|event| match event {
            AgentEvent::QuestionAsked(question) => Some(question),
            _ => None,
        })
        .expect("question");
    let one = question.fields.iter().find_map(|field| match field {
        QuestionField::SingleChoice { key, options, .. } if key == "one" => Some(options.clone()),
        _ => None,
    });
    assert_eq!(one, Some(vec!["a".to_string(), "b".to_string()]));
    let many = question.fields.iter().find_map(|field| match field {
        QuestionField::MultiChoice { key, options, .. } if key == "many" => Some(options.clone()),
        _ => None,
    });
    assert_eq!(many, Some(vec!["x".to_string(), "y".to_string()]));
}

#[test]
fn invalid_single_choice_answer_keeps_the_pending_question() {
    let (session, rx, _output) = test_session("s1");
    handle_server_request(
        &json!(11),
        "elicitation/create",
        &json!({
            "sessionId": "s1",
            "message": "Pick one",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "one": { "type": "string", "title": "One", "enum": ["a", "b"] }
                }
            }
        }),
        &session,
    );
    let question = events_of(&rx, &session)
        .into_iter()
        .find_map(|event| match event {
            AgentEvent::QuestionAsked(question) => Some(question),
            _ => None,
        })
        .expect("question");
    let harness = test_harness(&session);
    let mut answers = std::collections::BTreeMap::new();
    answers.insert(
        "one".to_string(),
        FormValue::Choices(vec!["a".to_string(), "b".to_string()]),
    );
    let session_ref = SessionRef {
        provider_session_id: session.id(),
    };
    assert!(harness.answer(&session_ref, &question.id, answers).is_err());
    assert_eq!(session.state.lock().pending.len(), 1);

    let mut empty = std::collections::BTreeMap::new();
    empty.insert("one".to_string(), FormValue::Choices(Vec::new()));
    assert!(harness.answer(&session_ref, &question.id, empty).is_ok());
    assert!(session.state.lock().pending.is_empty());
}

#[test]
fn skip_permissions_flag_is_only_added_for_enabled_interactive_acp_sessions() {
    let enabled = AntigravityHarness::acp_args(false, true, true);
    assert!(enabled.contains(&"--dangerously-skip-permissions"));
    let disabled = AntigravityHarness::acp_args(false, false, true);
    assert!(!disabled.contains(&"--dangerously-skip-permissions"));
    let metadata = AntigravityHarness::acp_args(false, true, false);
    assert!(!metadata.contains(&"--dangerously-skip-permissions"));
    assert!(!AntigravityHarness::models_args().contains(&"--dangerously-skip-permissions"));
}
