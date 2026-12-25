use serde_json::json;

use super::limits::{map_rate_limit, outcome_from_result, retry_event};
use crate::events::{AgentError, AgentEvent, ErrorCategory, SessionLiveStatus, TurnOutcome};

#[test]
fn api_retry_carries_the_limit_window_status_and_reset() {
    let event = retry_event(&json!({
        "type": "system",
        "subtype": "api_retry",
        "attempt": 2,
        "max_retries": 5,
        "error_status": 429,
        "error": "rate_limit",
        "usage_limit": { "resets_at": 4_000_000_000.0, "rate_limit_type": "seven_day" }
    }));
    let AgentEvent::StatusChanged(SessionLiveStatus::Retrying {
        attempt,
        message,
        reason,
        resets_at,
        category,
        ..
    }) = event
    else {
        panic!("expected a retry status, got {event:?}");
    };
    assert_eq!(attempt, 2);
    assert!(message.contains("rate-limited"), "{message}");
    assert!(message.contains("weekly limit"), "{message}");
    assert!(message.contains("HTTP 429"), "{message}");
    assert!(message.contains("resets in"), "{message}");
    assert_eq!(reason.as_deref(), Some("rate_limit:seven_day"));
    assert_eq!(resets_at, Some(4_000_000_000.0));
    assert_eq!(category, ErrorCategory::RateLimit);

    // No server answered at all.
    let event = retry_event(&json!({ "attempt": 5, "error_status": null, "error": "unknown" }));
    assert!(matches!(
        event,
        AgentEvent::StatusChanged(SessionLiveStatus::Retrying {
            category: ErrorCategory::Connection,
            ..
        })
    ));
}

#[test]
fn a_rejected_rate_limit_is_an_error_with_its_window() {
    let events = map_rate_limit(&json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "status": "rejected",
            "rateLimitType": "five_hour",
            "resetsAt": 4_000_000_000.0,
            "utilization": 0.95
        }
    }));
    assert_eq!(events.len(), 1);
    let AgentEvent::Error(error) = &events[0] else {
        panic!("expected an error, got {:?}", events[0]);
    };
    assert_eq!(error.category, ErrorCategory::RateLimit);
    assert!(error.detail.contains("5-hour limit"), "{}", error.detail);
    assert!(error.detail.contains("95% used"), "{}", error.detail);
}

#[test]
fn task_started_and_notification_become_a_subagent_activity() {
    use super::StreamMapper;
    use crate::activity::{ActivityKind, ActivityStatus};
    let mut mapper = StreamMapper::new();
    let started = mapper.map(&json!({
        "type": "system", "subtype": "task_started",
        "task_id": "a04b2613972e83cd7", "run_id": "r1",
        "tool_use_id": "toolu_agent", "description": "Run sleep command",
        "subagent_type": "general-purpose", "is_backgrounded": true,
        "task_type": "local_agent", "prompt": "Run it then reply done",
        "session_id": "s1"
    }));
    assert_eq!(started.len(), 1);
    let AgentEvent::ActivityUpdated(activity) = &started[0] else {
        panic!("expected activity, got {:?}", started[0]);
    };
    assert_eq!(activity.id, "claude:a04b2613972e83cd7");
    assert_eq!(activity.kind, ActivityKind::Subagent);
    assert_eq!(activity.agent_type.as_deref(), Some("general-purpose"));
    assert_eq!(activity.prompt.as_deref(), Some("Run it then reply done"));
    assert_eq!(activity.scope.as_deref(), Some("background"));

    // A subagent assistant frame routes to the activity, not the
    // main transcript, and its thinking is dropped.
    let frames = mapper.map(&json!({
        "type": "assistant", "parent_tool_use_id": "toolu_agent",
        "agent_id": "a04b2613972e83cd7", "subagent_type": "general-purpose",
        "task_description": "Run sleep command",
        "message": { "role": "assistant", "model": "claude-opus-5-5", "content": [
            { "type": "thinking", "thinking": "secret reasoning" },
            { "type": "tool_use", "id": "toolu_bash", "name": "Bash",
              "input": { "command": "sleep 2" } },
            { "type": "text", "text": "working on it" }
        ] }
    }));
    assert!(frames.iter().any(|event| matches!(
        event,
        AgentEvent::ActivityUpdated(activity) if activity.id == "claude:a04b2613972e83cd7"
    )));
    assert!(frames.iter().any(|event| matches!(
        event,
        AgentEvent::ActivityOutput { id, text }
            if id == "claude:a04b2613972e83cd7" && text == "working on it"
    )));
    assert!(!frames.iter().any(|event| matches!(
        event,
        AgentEvent::TextDelta { .. } | AgentEvent::ThinkingDelta { .. }
    )));

    let done = mapper.map(&json!({
        "type": "system", "subtype": "task_notification",
        "task_id": "a04b2613972e83cd7", "status": "failed",
        "tool_use_id": "toolu_agent",
        "summary": "Agent terminated early",
        "failure": { "message": "hit the limit", "details": "429" },
        "session_id": "s1"
    }));
    let AgentEvent::ActivityUpdated(activity) = &done[0] else {
        panic!("expected activity, got {:?}", done[0]);
    };
    assert_eq!(activity.status, ActivityStatus::Failed);
    assert_eq!(activity.error.as_deref(), Some("hit the limit"));
}

#[test]
fn a_subagent_stays_a_subagent_through_update_progress_and_notification() {
    use super::StreamMapper;
    use crate::activity::{ActivityKind, ActivityStatus};
    let mut mapper = StreamMapper::new();
    mapper.map(&json!({
        "type": "system", "subtype": "task_started",
        "task_id": "agent-1", "tool_use_id": "toolu_agent",
        "description": "Research", "subagent_type": "general-purpose",
        "is_backgrounded": true, "task_type": "local_agent",
        "prompt": "look into it", "session_id": "s1"
    }));
    for message in [
        json!({
            "type": "system", "subtype": "task_progress",
            "task_id": "agent-1", "session_id": "s1",
            "progress": null, "description": "Reading files",
            "last_tool_name": "Read"
        }),
        json!({
            "type": "system", "subtype": "task_updated",
            "task_id": "agent-1", "session_id": "s1",
            "patch": { "status": "running" }
        }),
        json!({
            "type": "system", "subtype": "task_notification",
            "task_id": "agent-1", "tool_use_id": "toolu_agent",
            "status": "completed", "summary": "done", "session_id": "s1"
        }),
    ] {
        let events = mapper.map(&message);
        let AgentEvent::ActivityUpdated(activity) = &events[0] else {
            panic!("expected activity, got {:?}", events[0]);
        };
        assert_eq!(
            activity.kind,
            ActivityKind::Subagent,
            "kind after {message}"
        );
        let _ = ActivityStatus::Running;
    }
}

#[test]
fn work_the_agent_waits_for_can_be_stopped() {
    use super::StreamMapper;
    let mut mapper = StreamMapper::new();
    for (task, task_type) in [("b1", "local_bash"), ("a1", "local_agent")] {
        let events = mapper.map(&json!({
            "type": "system", "subtype": "task_started",
            "task_id": task, "tool_use_id": format!("toolu_{task}"),
            "description": "Check the builds", "is_backgrounded": false,
            "task_type": task_type, "session_id": "s1"
        }));
        let AgentEvent::ActivityUpdated(activity) = &events[0] else {
            panic!("expected activity, got {:?}", events[0]);
        };
        assert!(activity.can_stop, "{task_type}");
        assert_eq!(activity.stop_handle.as_deref(), Some(task));
    }
}

#[test]
fn background_tasks_changed_reconciles_the_background_scope() {
    use super::StreamMapper;
    let mut mapper = StreamMapper::new();
    let events = mapper.map(&json!({
        "type": "system", "subtype": "background_tasks_changed",
        "tasks": [
            { "task_id": "b1", "task_type": "local_bash",
              "description": "npm run dev", "start_time": 1750000000000_i64 },
            { "task_id": "a1", "task_type": "local_agent",
              "subagent_type": "general-purpose", "description": "Research",
              "start_time": 1750000001000_i64 }
        ],
        "session_id": "s1"
    }));
    assert_eq!(events.len(), 1);
    let AgentEvent::ActivitiesReconciled {
        provider,
        scope,
        activities,
    } = &events[0]
    else {
        panic!("expected reconcile, got {:?}", events[0]);
    };
    assert_eq!(provider, "claude");
    assert_eq!(scope, "background");
    assert_eq!(activities.len(), 2);
    assert_eq!(activities[0].started_at_ms, Some(1750000000000));
    use crate::activity::ActivityKind;
    assert_eq!(activities[1].kind, ActivityKind::Subagent);
    // The dev-looking background command is classified, inferred.
    assert_eq!(activities[0].kind, ActivityKind::DevServer);
    assert_eq!(
        activities[0].confidence,
        crate::activity::ActivityConfidence::Inferred
    );
}

#[test]
fn an_error_result_reports_the_subtype_and_status() {
    let outcome = outcome_from_result(&json!({
        "type": "result",
        "subtype": "error_max_turns",
        "is_error": true,
        "api_error_status": 400
    }));
    assert_eq!(
        outcome,
        TurnOutcome::Failed {
            error: AgentError::new(
                ErrorCategory::RunLimit,
                "Reached the maximum number of turns · HTTP 400",
            )
        }
    );
}
