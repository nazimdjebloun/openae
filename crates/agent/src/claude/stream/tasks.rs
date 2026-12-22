//! Claude's background tasks and subagents, as universal activities.

use serde_json::Value;

use super::StreamMapper;
use super::limits::map_system;
use crate::activity::{
    ActivityInfo, ActivityKind, ActivityProgress, ActivityStatus, infer_dev_server,
};
use crate::claude::wire::text_of;
use crate::events::AgentEvent;

/// What Claude calls a background task kind, as a universal activity.
fn task_kind(task_type: &str) -> ActivityKind {
    match task_type {
        "local_agent" => ActivityKind::Subagent,
        _ => ActivityKind::BackgroundTask,
    }
}

/// The stable universal id of a Claude task.
fn task_activity_id(task_id: &str) -> String {
    format!("claude:{task_id}")
}

/// Reads the tail of a task output file (bounded), for the activity's
/// real output/logs. Returns empty when the file cannot be read.
fn read_output_tail(path: &str, max_bytes: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map_or(0, |meta| meta.len());
    let start = len.saturating_sub(max_bytes);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    // A task may print binary or non-UTF8 output; lossy decoding keeps
    // the readable tail instead of silently returning empty.
    String::from_utf8_lossy(&bytes).into_owned()
}

impl StreamMapper {
    pub(super) fn map_system(&mut self, message: &Value) -> Vec<AgentEvent> {
        match text_of(message.get("subtype")).unwrap_or_default() {
            "task_started" => self.map_task_started(message),
            "task_updated" => self.map_task_updated(message),
            "task_notification" => self.map_task_notification(message),
            "task_progress" => self.map_task_progress(message),
            "background_tasks_changed" => self.map_background_tasks(message),
            _ => map_system(message),
        }
    }

    fn map_task_started(&mut self, message: &Value) -> Vec<AgentEvent> {
        let Some(task_id) = text_of(message.get("task_id")) else {
            return Vec::new();
        };
        if let Some(tool_use_id) = text_of(message.get("tool_use_id")) {
            self.task_by_tool_use
                .insert(tool_use_id.to_string(), task_id.to_string());
        }
        let task_type = text_of(message.get("task_type")).unwrap_or_default();
        let kind = task_kind(task_type);
        self.task_kinds.insert(task_id.to_string(), kind);
        let description = text_of(message.get("description")).map(str::to_string);
        let mut activity = ActivityInfo::new(
            task_activity_id(task_id),
            "claude",
            kind,
            description
                .clone()
                .or_else(|| text_of(message.get("subagent_type")).map(str::to_string))
                .unwrap_or_else(|| task_id.to_string()),
        );
        activity.native_id = Some(task_id.to_string());
        activity.parent_id = text_of(message.get("tool_use_id")).map(str::to_string);
        activity.description = description;
        activity.prompt = text_of(message.get("prompt")).map(str::to_string);
        activity.agent_type = text_of(message.get("subagent_type")).map(str::to_string);
        activity.started_at_ms = message.get("start_time").and_then(Value::as_i64);
        if message.get("is_backgrounded").and_then(Value::as_bool) == Some(true) {
            activity.scope = Some("background".to_string());
        }
        infer_dev_server(&mut activity);
        vec![AgentEvent::ActivityUpdated(activity)]
    }

    fn map_task_updated(&mut self, message: &Value) -> Vec<AgentEvent> {
        let Some(task_id) = text_of(message.get("task_id")) else {
            return Vec::new();
        };
        let patch = message.get("patch").unwrap_or(&Value::Null);
        let status_word = text_of(patch.get("status")).unwrap_or_default();
        let mut activity = ActivityInfo::new(
            task_activity_id(task_id),
            "claude",
            self.known_task_kind(task_id),
            task_id,
        );
        activity.native_id = Some(task_id.to_string());
        activity.status = ActivityStatus::from_provider(status_word, ActivityStatus::Running);
        activity.completed_at_ms = patch.get("end_time").and_then(Value::as_i64);
        activity.error = text_of(patch.get("error")).map(str::to_string);
        vec![AgentEvent::ActivityUpdated(activity)]
    }

    fn map_task_notification(&mut self, message: &Value) -> Vec<AgentEvent> {
        let Some(task_id) = text_of(message.get("task_id")) else {
            return Vec::new();
        };
        if let Some(tool_use_id) = text_of(message.get("tool_use_id")) {
            self.task_by_tool_use
                .insert(tool_use_id.to_string(), task_id.to_string());
        }
        let status_word = text_of(message.get("status")).unwrap_or_default();
        let mut activity = ActivityInfo::new(
            task_activity_id(task_id),
            "claude",
            self.known_task_kind(task_id),
            task_id,
        );
        activity.native_id = Some(task_id.to_string());
        activity.parent_id = text_of(message.get("tool_use_id")).map(str::to_string);
        activity.status = ActivityStatus::from_provider(status_word, ActivityStatus::Running);
        if let Some(failure) = message.get("failure") {
            activity.error = text_of(failure.get("message"))
                .map(str::to_string)
                .or_else(|| text_of(message.get("summary")).map(str::to_string));
        }
        if let Some(summary) = text_of(message.get("summary")) {
            activity.description = Some(summary.to_string());
        }
        if let Some(output_file) = text_of(message.get("output_file")) {
            activity.resources = vec![output_file.to_string()];
            // The output file is the task's real stdout/stderr tail.
            activity.output = read_output_tail(output_file, 16 * 1024);
        }
        vec![AgentEvent::ActivityUpdated(activity)]
    }

    fn map_task_progress(&mut self, message: &Value) -> Vec<AgentEvent> {
        let Some(task_id) = text_of(message.get("task_id")) else {
            return Vec::new();
        };
        // Parse progress generically: only fields the provider actually
        // sent become progress; nothing is fabricated.
        let source = message.get("progress").unwrap_or(message);
        let progress = ActivityProgress {
            current: source.get("current").and_then(Value::as_f64),
            total: source.get("total").and_then(Value::as_f64),
            fraction: source.get("fraction").and_then(Value::as_f64),
            message: text_of(source.get("message"))
                .or_else(|| text_of(source.get("summary")))
                .or_else(|| text_of(message.get("description")))
                .map(str::to_string),
            phase: text_of(source.get("phase")).map(str::to_string),
        };
        let mut activity = ActivityInfo::new(
            task_activity_id(task_id),
            "claude",
            self.known_task_kind(task_id),
            task_id,
        );
        activity.native_id = Some(task_id.to_string());
        activity.status = ActivityStatus::Running;
        if !progress.is_empty() {
            activity.progress = Some(progress);
        }
        if let Some(tool) = text_of(source.get("last_tool_name")) {
            activity.description = Some(format!("Running {tool}"));
        }
        vec![AgentEvent::ActivityUpdated(activity)]
    }

    fn map_background_tasks(&mut self, message: &Value) -> Vec<AgentEvent> {
        let tasks = message
            .get("tasks")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |items| items.clone());
        let mut activities = Vec::with_capacity(tasks.len());
        for task in &tasks {
            let Some(task_id) = text_of(task.get("task_id")) else {
                continue;
            };
            let task_type = text_of(task.get("task_type")).unwrap_or_default();
            self.task_kinds
                .insert(task_id.to_string(), task_kind(task_type));
            let description = text_of(task.get("description")).map(str::to_string);
            let mut activity = ActivityInfo::new(
                task_activity_id(task_id),
                "claude",
                task_kind(task_type),
                description.clone().unwrap_or_else(|| task_id.to_string()),
            );
            activity.native_id = Some(task_id.to_string());
            activity.description = description;
            activity.agent_type = text_of(task.get("subagent_type")).map(str::to_string);
            activity.started_at_ms = task.get("start_time").and_then(Value::as_i64);
            activity.scope = Some("background".to_string());
            activity.status = ActivityStatus::Running;
            infer_dev_server(&mut activity);
            activities.push(activity);
        }
        vec![AgentEvent::ActivitiesReconciled {
            provider: "claude".to_string(),
            scope: "background".to_string(),
            activities,
        }]
    }
}
