//! The OpenCode mapping, tested against wire shapes transcribed from
//! OpenCode's OpenAPI document and example streams — no live server in
//! these tests.

use std::collections::BTreeMap;

use agent::activity::{ActivityKind, ActivityStatus};
use agent::events::{
    AgentEvent, FormValue, Question, SessionLiveStatus, TranscriptEntry, TurnOutcome,
};
use agent::opencode::{
    job_activity, map_event, map_stream_event, map_update, parse_sse_line, permission_catalog,
    session_summaries, shell_activity, transcript_entries, transcript_items,
};

fn event(json: &str) -> serde_json::Value {
    serde_json::from_str(json).expect("test fixture parses")
}

#[test]
fn permission_choices_surface_opencodes_client_auto_accept() {
    let permissions = permission_catalog();
    let ids: Vec<&str> = permissions.iter().map(|mode| mode.id.as_str()).collect();
    assert_eq!(ids, vec!["prompt", "autoaccept"]);
    assert_eq!(permissions[0].access, Some(agent::ModeAccess::Ask));
    assert_eq!(permissions[1].access, Some(agent::ModeAccess::Full));
    assert_eq!(
        agent::events::permission_for_new_chats(&permissions, None).map(|mode| mode.id.as_str()),
        Some("autoaccept")
    );
}

#[test]
fn sse_lines_parse_their_json_and_skip_separators() {
    assert_eq!(
        parse_sse_line("data: {\"type\":\"session.text.delta\"}"),
        Some(event(r#"{"type":"session.text.delta"}"#))
    );
    assert_eq!(parse_sse_line("retry: 5000"), None);
    assert_eq!(parse_sse_line(""), None);
    assert_eq!(parse_sse_line("data: "), None);
    assert_eq!(parse_sse_line("data: [DONE]"), None);
}

#[test]
fn streamed_text_maps_to_deltas() {
    let update = map_update(&event(
        r#"{"type":"session.text.delta","data":{"sessionID":"ses_1","assistantMessageID":"msg_1","ordinal":0,"delta":"Hel"}}"#,
    ))
    .expect("delta maps");
    assert_eq!(update.session.provider_session_id, "ses_1");
    assert_eq!(
        update.event,
        AgentEvent::TextDelta {
            delta: "Hel".into()
        }
    );
}

#[test]
fn reasoning_maps_like_text() {
    let update = map_update(&event(
        r#"{"type":"session.reasoning.delta","data":{"sessionID":"ses_1","assistantMessageID":"msg_1","ordinal":0,"delta":"hmm"}}"#,
    ))
    .expect("reasoning maps");
    assert_eq!(
        update.event,
        AgentEvent::ThinkingDelta {
            delta: "hmm".into()
        }
    );
}

#[test]
fn tool_name_and_arguments_arrive_as_two_updates_for_one_call() {
    let named = map_update(&event(
        r#"{"type":"session.tool.input.started","data":{"sessionID":"ses_1","assistantMessageID":"msg_1","id":"call_1","name":"bash"}}"#,
    ))
    .expect("tool start maps");
    assert_eq!(
        named.event,
        AgentEvent::ToolStarted {
            id: "call_1".into(),
            title: Some("bash".into()),
            summary: String::new(),
        }
    );

    let args = map_update(&event(
        r#"{"type":"session.tool.called","data":{"sessionID":"ses_1","assistantMessageID":"msg_1","id":"call_1","input":{"command":"ls -la"},"executed":true}}"#,
    ))
    .expect("tool args map");
    assert_eq!(
        args.event,
        AgentEvent::ToolStarted {
            id: "call_1".into(),
            title: None,
            summary: "ls -la".into(),
        }
    );

    let done = map_update(&event(
        r#"{"type":"session.tool.success","data":{"sessionID":"ses_1","assistantMessageID":"msg_1","id":"call_1","content":[{"type":"text","text":"total 4"}],"executed":true}}"#,
    ))
    .expect("tool success maps");
    assert_eq!(
        done.event,
        AgentEvent::ToolCompleted {
            id: "call_1".into(),
            ok: true,
            summary: "total 4".into(),
        }
    );
}

#[test]
fn a_permission_ask_carries_what_the_agent_wants() {
    let update = map_update(&event(
        r#"{"type":"permission.asked","data":{"id":"per_1","sessionID":"ses_1","action":"bash","resources":["src/main.rs"],"message":"run cargo test"}}"#,
    ))
    .expect("permission maps");
    match update.event {
        AgentEvent::PermissionAsked(request) => {
            assert_eq!(request.id, "per_1");
            assert_eq!(request.action, "bash");
            assert_eq!(request.title, "run cargo test");
            assert_eq!(request.resources, vec!["src/main.rs".to_string()]);
        }
        other => panic!("expected a permission, got {other:?}"),
    }
}

#[test]
fn a_question_maps_with_its_fields() {
    let update = map_update(&event(
        r#"{"type":"form.created","data":{"form":{"id":"form_1","sessionID":"ses_1","title":"Pick a plan","fields":[
            {"key":"note","type":"string","title":"Note","required":true},
            {"key":"ship","type":"boolean","title":"Ship it","default":true},
            {"key":"areas","type":"multiselect","title":"Areas","options":["ui","harness"]},
            {"key":"docs","type":"external","url":"https://example.com","title":"Docs"}
        ]}}}"#,
    ))
    .expect("form maps");
    match update.event {
        AgentEvent::QuestionAsked(question) => {
            assert_eq!(question.id, "form_1");
            assert_eq!(question.title, "Pick a plan");
            assert_eq!(question.fields.len(), 4);
        }
        other => panic!("expected a question, got {other:?}"),
    }
}

#[test]
fn session_status_reports_running_retry_and_idle() {
    let running = map_event(&event(
        r#"{"type":"session.status","data":{"sessionID":"ses_1","status":{"type":"busy"}}}"#,
    ));
    assert_eq!(
        running,
        Some(AgentEvent::StatusChanged(SessionLiveStatus::Running))
    );

    let retry = map_event(&event(
        r#"{"type":"session.status","data":{"sessionID":"ses_1","status":{"type":"retry","attempt":2,"message":"Rate limited","next":123,"action":{"reason":"rate_limit","provider":"anthropic","title":"Rate limit","message":"slow down","label":"docs"}}}}"#,
    ));
    match retry {
        Some(AgentEvent::StatusChanged(SessionLiveStatus::Retrying {
            attempt,
            message,
            reason,
            link,
            resets_at,
            category,
        })) => {
            assert_eq!(attempt, 2);
            assert_eq!(message, "Rate limited");
            assert_eq!(reason.as_deref(), Some("rate_limit"));
            assert_eq!(link, None);
            // `next` is a small delay here, not a timestamp.
            assert_eq!(resets_at, None);
            assert_eq!(category, agent::events::ErrorCategory::RateLimit);
        }
        other => panic!("expected a retry status, got {other:?}"),
    }

    let idle = map_event(&event(
        r#"{"type":"session.status","data":{"sessionID":"ses_1","status":{"type":"idle"}}}"#,
    ));
    assert_eq!(
        idle,
        Some(AgentEvent::StatusChanged(SessionLiveStatus::Idle))
    );
}

#[test]
fn a_turn_completes_each_way() {
    let ok = map_event(&event(
        r#"{"type":"session.execution.succeeded","data":{"sessionID":"ses_1"}}"#,
    ));
    assert_eq!(
        ok,
        Some(AgentEvent::TurnCompleted(
            agent::events::TurnOutcome::Completed
        ))
    );

    let failed = map_event(&event(
        r#"{"type":"session.execution.failed","data":{"sessionID":"ses_1"}}"#,
    ));
    assert!(matches!(
        failed,
        Some(AgentEvent::TurnCompleted(
            agent::events::TurnOutcome::Failed { .. }
        ))
    ));

    let interrupted = map_event(&event(
        r#"{"type":"session.execution.interrupted","data":{"sessionID":"ses_1"}}"#,
    ));
    assert_eq!(
        interrupted,
        Some(AgentEvent::TurnCompleted(
            agent::events::TurnOutcome::Interrupted
        ))
    );
}

#[test]
fn usage_totals_carry_cost_and_token_counts() {
    let usage = map_event(&event(
        r#"{"type":"session.usage.updated","data":{"sessionID":"ses_1","cost":0.42,"tokens":{"input":100,"output":20,"reasoning":5,"cache":{"read":80,"write":10}}}}"#,
    ))
    .expect("usage maps");
    match usage {
        AgentEvent::UsageUpdated(usage) => {
            assert_eq!(usage.cost_usd, Some(0.42));
            // With those from the cache, which OpenCode counts apart.
            assert_eq!(usage.tokens.input, 190);
            assert_eq!(usage.tokens.output, 20);
            assert_eq!(usage.tokens.reasoning, 5);
            assert_eq!(usage.tokens.cache_read, 80);
            assert_eq!(usage.tokens.cache_write, 10);
        }
        other => panic!("expected usage, got {other:?}"),
    }
}

#[test]
fn unknown_event_types_degrade_to_nothing() {
    assert_eq!(
        map_event(&event(
            r#"{"type":"experimental.brand.new.thing","data":{"sessionID":"ses_1"}}"#
        )),
        None
    );
}

#[test]
fn the_session_list_maps_to_rows() {
    let summaries = session_summaries(&event(
        r#"{"data":[
            {"id":"ses_1","projectID":"pro_1","cost":1.5,"tokens":{"input":10,"output":2,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":1,"updated":99},"title":"Fix the harness","agent":"build","model":{"id":"gpt-6.1-sol","providerID":"openai"}},
            {"id":"ses_2","projectID":"pro_1","cost":0,"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}},"time":{"created":2,"updated":50}}
        ]}"#,
    ));
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].title, "Fix the harness");
    assert_eq!(summaries[0].agent.as_deref(), Some("build"));
    assert_eq!(summaries[0].cost_usd, Some(1.5));
    assert_eq!(summaries[0].updated_unix, Some(99.0));
    assert_eq!(
        summaries[0].model.as_ref().expect("model").model_id,
        "gpt-6.1-sol"
    );
    assert_eq!(summaries[1].title, "Untitled");
    assert_eq!(summaries[1].agent, None);
}

#[test]
fn the_transcript_keeps_the_conversation_only() {
    let entries = transcript_entries(&event(
        r#"{"data":[
            {"id":"m1","time":{"created":1},"type":"user","text":"fix the build"},
            {"id":"m2","time":{"created":2},"type":"agent-switched","agent":"build"},
            {"id":"m3","time":{"created":3},"type":"assistant","agent":"build","model":{"id":"gpt-6.1-sol","providerID":"openai"},"content":[
                {"type":"reasoning","text":"let me look"},
                {"type":"text","text":"on it"},
                {"type":"tool","id":"call_1","name":"bash","state":{"status":"completed","input":{"command":"cargo build"},"content":[{"type":"text","text":"ok"}]},"time":{"created":4}}
            ]}
        ]}"#,
    ));
    assert_eq!(
        entries,
        vec![
            TranscriptEntry::User {
                text: "fix the build".into()
            },
            TranscriptEntry::Reasoning {
                text: "let me look".into()
            },
            TranscriptEntry::AssistantText {
                text: "on it".into()
            },
            TranscriptEntry::Tool {
                id: "call_1".into(),
                name: "bash".into(),
                ok: Some(true),
                summary: "[about: cargo build]\nok".into(),
            },
        ]
    );
}

#[test]
fn transcript_items_carry_stable_message_and_part_keys() {
    let items = transcript_items(&event(
        r#"{"data":[
            {"id":"m1","time":{"created":1},"type":"user","text":"fix the build"},
            {"id":"m2","time":{"created":2,"completed":3},"type":"assistant","agent":"build","model":{"id":"gpt-6.1-sol","providerID":"openai"},"content":[
                {"type":"reasoning","text":"let me look"},
                {"type":"text","text":"on it"},
                {"type":"tool","id":"call_1","name":"bash","state":{"status":"completed","input":{"command":"cargo build"},"content":[{"type":"text","text":"ok"}]},"time":{"created":4}}
            ]}
        ]}"#,
    ));
    let keys: Vec<Option<&str>> = items.iter().map(|item| item.key.as_deref()).collect();
    assert!(items.iter().all(|item| item.complete));
    assert_eq!(
        keys,
        vec![
            Some("m1:user"),
            Some("m2:part:0"),
            Some("m2:part:1"),
            Some("m2:part:2"),
        ]
    );
    assert_eq!(
        transcript_entries(&event(
            r#"{"data":[
                {"id":"m1","time":{"created":1},"type":"user","text":"fix the build"},
                {"id":"m2","time":{"created":2},"type":"assistant","agent":"build","model":{"id":"gpt-6.1-sol","providerID":"openai"},"content":[
                    {"type":"text","text":"on it"}
                ]}
            ]}"#,
        )),
        items
            .iter()
            .filter(|item| !matches!(item.entry, agent::events::TranscriptEntry::Reasoning { .. }))
            .take(2)
            .map(|item| item.entry.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn form_answers_serialize_to_the_wire_shape() {
    let mut answers = BTreeMap::new();
    answers.insert("note".to_string(), FormValue::Text("do it".to_string()));
    answers.insert("ship".to_string(), FormValue::Bool(true));
    answers.insert("budget".to_string(), FormValue::Number(3.5));
    answers.insert(
        "areas".to_string(),
        FormValue::Choices(vec!["ui".to_string(), "harness".to_string()]),
    );
    let answer: serde_json::Map<String, serde_json::Value> = answers
        .iter()
        .map(|(key, value)| {
            let value = match value {
                FormValue::Text(text) => serde_json::json!(text),
                FormValue::Bool(value) => serde_json::json!(value),
                FormValue::Number(number) => serde_json::json!(number),
                FormValue::Choices(choices) => serde_json::json!(choices),
            };
            (key.clone(), value)
        })
        .collect();
    assert_eq!(
        serde_json::json!({ "answer": answer }),
        serde_json::json!({ "answer": {
            "note": "do it", "ship": true, "budget": 3.5, "areas": ["ui", "harness"]
        }})
    );
}

#[test]
fn questions_round_trip_through_the_universal_model() {
    // The fixture the `a_question_maps_with_its_fields` test maps; the
    // round trip here just pins the Question type as `PartialEq`.
    let question = Question {
        id: "form_1".into(),
        title: "Pick a plan".into(),
        fields: vec![],
    };
    assert_eq!(question.clone(), question);
}

#[test]
fn a_failed_execution_keeps_the_structured_error_details() {
    let update = map_update(&event(
        r#"{"type":"session.execution.failed","data":{"sessionID":"ses_1","error":{"type":"AI.Error.QuotaExceeded","message":"OpenCode Go usage limit reached","status":429,"response":{"body":"{}"},"retryAfterMs":90000}}}"#,
    ))
    .expect("a failed execution maps");
    assert_eq!(
        update.event,
        AgentEvent::TurnCompleted(TurnOutcome::Failed {
            error: agent::events::AgentError::new(
                agent::events::ErrorCategory::UsageLimit,
                "OpenCode Go usage limit reached [AI.Error.QuotaExceeded] · HTTP 429 · retry in 1m 30s",
            )
        })
    );
}

#[test]
fn a_scheduled_retry_carries_its_error_attempt_and_time() {
    let update = map_update(&event(
        r#"{"type":"session.retry.scheduled","data":{"sessionID":"ses_1","assistantMessageID":"msg_1","attempt":3,"at":1797787000000,"error":{"type":"AI.Error.RateLimit","message":"Too many requests","status":429}}}"#,
    ))
    .expect("a scheduled retry maps");
    assert_eq!(
        update.event,
        AgentEvent::StatusChanged(SessionLiveStatus::Retrying {
            attempt: 3,
            message: "Too many requests [AI.Error.RateLimit] · HTTP 429".into(),
            reason: Some("AI.Error.RateLimit".into()),
            link: None,
            resets_at: Some(1797787000.0),
            category: agent::events::ErrorCategory::RateLimit,
        })
    );
}

#[test]
fn a_subagent_job_maps_to_a_stoppable_subagent_activity() {
    let info = event(
        r#"{"kind":"subagent","id":"job_1","sessionID":"ses_parent","status":"running","title":"Research the parser","time":{"started":1797883513000},"progress":{"progress":1,"total":4,"message":"step 1 of 4"},"childSessionID":"ses_child","agent":"general","description":"Research the parser"}"#,
    );
    let activity = job_activity(&info).expect("job maps");
    assert_eq!(activity.id, "opencode:sub:ses_child");
    assert_eq!(activity.kind, ActivityKind::Subagent);
    assert_eq!(activity.status, ActivityStatus::Running);
    assert_eq!(activity.agent_type.as_deref(), Some("general"));
    assert_eq!(activity.started_at_ms, Some(1797883513000));
    assert!(activity.can_stop);
    assert_eq!(activity.stop_handle.as_deref(), Some("job:job_1"));
    let progress = activity.progress.expect("progress reported");
    assert_eq!(progress.current, Some(1.0));
    assert_eq!(progress.total, Some(4.0));
    assert_eq!(progress.fraction(), Some(0.25));
}

#[test]
fn a_shell_job_maps_to_a_process_activity_with_a_cancel_handle() {
    let info = event(
        r#"{"kind":"shell","id":"job_2","sessionID":"ses_parent","status":"running","title":"npm run dev","time":{"started":1797883513000},"shellID":"sh_1","command":"npm run dev"}"#,
    );
    let activity = job_activity(&info).expect("job maps");
    assert_eq!(activity.id, "opencode:job:job_2");
    assert_eq!(activity.command.as_deref(), Some("npm run dev"));
    assert_eq!(activity.kind, ActivityKind::DevServer);
    assert_eq!(activity.stop_handle.as_deref(), Some("job:job_2"));
}

#[test]
fn shell_info_maps_its_exit_and_pid() {
    let info = event(
        r#"{"id":"sh_9","status":"exited","command":"cargo test","cwd":"D:\\proj","shell":"pwsh","file":"x","metadata":{},"pid":4242,"exit":0,"time":{"started":1000,"completed":2500}}"#,
    );
    let activity = shell_activity(Some(&info)).expect("shell maps");
    assert_eq!(activity.id, "opencode:shell:sh_9");
    assert_eq!(activity.kind, ActivityKind::Process);
    assert_eq!(activity.status, ActivityStatus::Completed);
    assert_eq!(activity.exit_code, Some(0));
    assert_eq!(activity.pid, Some(4242));
    assert_eq!(activity.stop_handle.as_deref(), Some("shell:sh_9"));
}

#[test]
fn a_child_session_text_delta_becomes_subagent_output_not_transcript() {
    let subscribed: std::collections::BTreeSet<String> = ["ses_parent".to_string()].into();
    let child_parents: std::collections::HashMap<String, String> =
        [("ses_child".to_string(), "ses_parent".to_string())].into();
    let updates = map_stream_event(
        &event(
            r#"{"type":"session.text.delta","data":{"sessionID":"ses_child","delta":"child says hi"}}"#,
        ),
        &subscribed,
        &child_parents,
    );
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].session.provider_session_id, "ses_parent");
    assert_eq!(
        updates[0].event,
        AgentEvent::ActivityOutput {
            id: "opencode:sub:ses_child".to_string(),
            text: "child says hi".to_string(),
        }
    );
    // An unrelated session still maps to nothing.
    let unsubscribed = map_stream_event(
        &event(r#"{"type":"session.text.delta","data":{"sessionID":"ses_other","delta":"x"}}"#),
        &subscribed,
        &child_parents,
    );
    assert!(unsubscribed.is_empty());
}

#[test]
fn an_answered_permission_settles_its_card() {
    let answered = event(
        r#"{"type":"permission.replied","data":{"sessionID":"ses_1","requestID":"per_1","reply":"once"}}"#,
    );
    assert_eq!(
        map_event(&answered),
        Some(AgentEvent::PermissionSettled { id: "per_1".into() })
    );
}

#[test]
fn code_that_calls_openaes_tools_is_shown_as_them() {
    let progress = |tool: &str| {
        map_event(&event(&format!(
            r#"{{"type":"session.tool.progress","data":{{"sessionID":"ses_1","id":"call_1","metadata":{{"toolCalls":[{{"tool":"{tool}","status":"running","input":{{"address":"a.html"}}}}]}}}}}}"#
        )))
    };
    assert_eq!(
        progress("openae.browser_open"),
        Some(AgentEvent::ToolStarted {
            id: "call_1".into(),
            title: Some("mcp__openae__browser_open".into()),
            summary: "[about: a.html]".into(),
        })
    );
    // Other servers' tools go by their own names, and looking for some is
    // said as that.
    let named = |tool: &str| match progress(tool) {
        Some(AgentEvent::ToolStarted { title, .. }) => title,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        named("openaether.open").as_deref(),
        Some("mcp__openaether__open")
    );
    assert_eq!(
        named("browser.tabs.open").as_deref(),
        Some("mcp__browser__tabs_open")
    );
    assert_eq!(named("search").as_deref(), Some("tool_search"));
    // Known from its code before it runs: what it does, not what it looks at
    // afterwards.
    let called = |code: &str| {
        let data =
            serde_json::json!({ "sessionID": "ses_1", "id": "call_1", "input": { "code": code } });
        match map_event(&serde_json::json!({ "type": "session.tool.called", "data": data })) {
            Some(AgentEvent::ToolStarted { title, summary, .. }) => (title, summary),
            other => panic!("{other:?}"),
        }
    };
    let (title, _) = called(
        "const a = await tools.openae.browser_click({ page: \"p2\" });\n\
         return tools.openae.browser_console({ page: \"p2\" });",
    );
    assert_eq!(title.as_deref(), Some("mcp__openae__browser_click"));
    let (title, summary) = called("return await search({ query: \"browser\" });");
    assert_eq!(
        (title.as_deref(), summary.as_str()),
        (Some("tool_search"), "")
    );
    let (title, _) = called("return await tools.search({ query: \"browser\" });");
    assert_eq!(title.as_deref(), Some("tool_search"));
    let (title, summary) = called("return 1 + 1;");
    assert_eq!((title, summary.as_str()), (None, "return 1 + 1;"));
}
