//! The unified activity monitor's shared pieces: counts and wording for
//! the blocks in the transcript and the panel, the marks, the running-duration
//! clock, the progress bar and the provider identity every activity row
//! and detail shares. The panel itself lives with the chat panel; this
//! module only knows the universal activity shapes, never a provider's
//! wire format.
//!
//! Honesty rules live here too: an inferred dev-server classification
//! is labelled inferred next to the raw command, a model the provider
//! did not report for the activity reads as inherited or unavailable,
//! and progress bars render only fractions the provider reported.

use agent::activity::{ActivityInfo, ActivityKind, ActivityStatus};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, Pixels, SharedString, div, relative};

use crate::chat::ui::activity::one_line;
use crate::chat::ui::brand::Harness;
use crate::chat::ui::steps::MARK;
use crate::chat::ui::transcript::AgentStep;
use crate::ui::glyph::{Glyph, glyph, resting};
use crate::ui::radius;
use crate::ui::tokens;
use crate::ui::tokens::{color, size, space, text};
use crate::when;

/// Counts of one conversation's activities by kind and liveness, for
/// the counter above the composer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActivitySummary {
    /// Subagents still going.
    pub subagents_active: usize,
    /// Background tasks still going.
    pub background_active: usize,
    /// Dev servers still going.
    pub servers_active: usize,
    /// Other processes still going.
    pub processes_active: usize,
    /// Activities that ended (kept for history in the panel).
    pub terminal: usize,
    /// Ended activities that failed.
    pub failed: usize,
    /// Ended activities that were cut off, by openAE closing for example.
    /// They neither finished nor failed.
    pub interrupted: usize,
    /// Ended activities that somebody or something stopped. They didn't
    /// finish either.
    pub stopped: usize,
}

impl ActivitySummary {
    fn count(&mut self, kind: ActivityKind, status: ActivityStatus) {
        if status.is_active() {
            match kind {
                ActivityKind::Subagent => self.subagents_active += 1,
                ActivityKind::BackgroundTask => self.background_active += 1,
                ActivityKind::DevServer => self.servers_active += 1,
                ActivityKind::Process => self.processes_active += 1,
            }
        } else {
            self.terminal += 1;
            match status {
                ActivityStatus::Failed => self.failed += 1,
                ActivityStatus::Interrupted => self.interrupted += 1,
                ActivityStatus::Cancelled | ActivityStatus::Stopped => self.stopped += 1,
                _ => {}
            }
        }
    }

    /// Every activity still going, across kinds.
    pub fn active_total(self) -> usize {
        self.subagents_active + self.background_active + self.servers_active + self.processes_active
    }

    /// The counter's words: subagents lead ("3 agents running"), other
    /// active kinds append, and a finished-only history reads as such.
    pub fn counter_label(self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.subagents_active > 0 {
            parts.push(format!(
                "{} agent{} running",
                self.subagents_active,
                plural(self.subagents_active)
            ));
        }
        if self.background_active > 0 {
            parts.push(format!(
                "{} background task{} running",
                self.background_active,
                plural(self.background_active)
            ));
        }
        if self.servers_active > 0 {
            parts.push(format!(
                "{} dev server{} running",
                self.servers_active,
                plural(self.servers_active)
            ));
        }
        if self.processes_active > 0 {
            parts.push(if self.processes_active == 1 {
                "1 process running".to_string()
            } else {
                format!("{} processes running", self.processes_active)
            });
        }
        if parts.is_empty() {
            return self.ended_label(|count| count.to_string());
        }
        parts.join(" · ")
    }

    /// Ended activities that did what they were started for.
    fn finished(self) -> usize {
        self.terminal - self.failed - self.interrupted - self.stopped
    }

    /// How everything ended: "2 finished · 1 failed", "2 stopped".
    /// `counted` puts the first count into words.
    fn ended_label(self, counted: impl Fn(usize) -> String) -> String {
        let ways = [
            (self.finished(), "finished"),
            (self.failed, "failed"),
            (self.interrupted, "interrupted"),
            (self.stopped, "stopped"),
        ];
        let mut label = String::new();
        for (count, how) in ways.into_iter().filter(|(count, _)| *count > 0) {
            if label.is_empty() {
                label = format!("{} {how}", counted(count));
            } else {
                label.push_str(&format!(" · {count} {how}"));
            }
        }
        label
    }

    /// The mark of how everything ended: a tick only when all of it finished.
    pub fn ending_mark(self) -> Glyph {
        if self.failed > 0 {
            Glyph::Error
        } else if self.interrupted + self.stopped > 0 {
            Glyph::Stopped
        } else {
            Glyph::Done
        }
    }

    /// How everything ended, where there is no need to say how much there
    /// was: "All finished", "Stopped", "2 finished · 1 stopped".
    pub fn ending(self) -> String {
        let all = |count: usize| count == self.terminal;
        if self.terminal == 0 {
            String::new()
        } else if all(self.finished()) {
            "All finished".to_owned()
        } else if all(self.failed) {
            "Failed".to_owned()
        } else if all(self.interrupted) {
            "Interrupted".to_owned()
        } else if all(self.stopped) {
            "Stopped".to_owned()
        } else {
            self.ended_label(|count| count.to_string())
        }
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// Counts a conversation's activities.
pub fn summarize<'a>(activities: impl IntoIterator<Item = &'a ActivityInfo>) -> ActivitySummary {
    let mut summary = ActivitySummary::default();
    for activity in activities {
        summary.count(activity.kind, activity.status);
    }
    summary
}

/// Counts the activities of a block in the transcript.
pub fn summarize_steps(agents: &[AgentStep]) -> ActivitySummary {
    let mut summary = ActivitySummary::default();
    for agent in agents {
        summary.count(agent.kind, agent.status);
    }
    summary
}

/// The words for a block of activities in the transcript.
pub fn agents_label(agents: &[AgentStep]) -> String {
    let summary = summarize_steps(agents);
    let only_agents = agents
        .iter()
        .all(|agent| agent.kind == ActivityKind::Subagent);
    if summary.active_total() > 0 || !only_agents {
        return summary.counter_label();
    }
    summary.ended_label(|count| format!("{count} agent{}", plural(count)))
}

/// The provider mark for an activity: the real brand logo when the
/// provider is one openAE knows, otherwise the kind's quiet icon.
pub fn provider_mark(activity: &ActivityInfo, mark_size: Pixels) -> AnyElement {
    match activity.provider.as_str() {
        "claude" => Harness::Claude.logo(mark_size).into_any_element(),
        "codex" => Harness::Codex.logo(mark_size).into_any_element(),
        "opencode" => Harness::OpenCode.logo(mark_size).into_any_element(),
        "grok" => Harness::Grok.logo(mark_size).into_any_element(),
        "antigravity" => Harness::Antigravity.logo(mark_size).into_any_element(),
        _ => Icon::new(kind_icon(activity.kind))
            .size(mark_size)
            .text_color(color::text_secondary())
            .into_any_element(),
    }
}

/// The provider's display name for an activity.
pub fn provider_name(provider: &str) -> String {
    match provider {
        "claude" => "Claude".to_owned(),
        "codex" => "Codex".to_owned(),
        "opencode" => "OpenCode".to_owned(),
        "grok" => "Grok".to_owned(),
        "antigravity" => "Antigravity".to_owned(),
        other => other.to_string(),
    }
}

/// What one activity of a kind is called.
pub fn kind_name(kind: ActivityKind) -> &'static str {
    match kind {
        ActivityKind::Subagent => "Sub-agent",
        ActivityKind::BackgroundTask => "Background task",
        ActivityKind::DevServer => "Dev server",
        ActivityKind::Process => "Process",
    }
}

/// The quiet icon for an activity kind, for when no brand mark fits.
fn kind_icon(kind: ActivityKind) -> IconName {
    match kind {
        ActivityKind::Subagent => IconName::Bot,
        ActivityKind::BackgroundTask => IconName::Layers,
        ActivityKind::DevServer => IconName::Server,
        ActivityKind::Process => IconName::Terminal,
    }
}

/// The status tint: running work in the accent, failure red, work that ended
/// well green, everything that asks for nothing neutral.
pub fn status_tint(status: ActivityStatus) -> gpui_kit::Rgba {
    match status {
        ActivityStatus::Running | ActivityStatus::Starting => color::accent(),
        ActivityStatus::Completed => color::success(),
        ActivityStatus::Waiting | ActivityStatus::Queued => color::text_secondary(),
        ActivityStatus::Interrupted => color::warning(),
        ActivityStatus::Failed => color::danger(),
        ActivityStatus::Cancelled | ActivityStatus::Stopped => color::text_tertiary(),
    }
}

/// The glyph of a state, for a chip that names it.
pub fn state_glyph(status: ActivityStatus) -> Glyph {
    match status {
        ActivityStatus::Running | ActivityStatus::Starting => Glyph::Spin,
        ActivityStatus::Waiting => Glyph::Waiting,
        ActivityStatus::Queued => Glyph::Queued,
        ActivityStatus::Completed => Glyph::Done,
        ActivityStatus::Failed => Glyph::Error,
        ActivityStatus::Interrupted | ActivityStatus::Cancelled | ActivityStatus::Stopped => {
            Glyph::Stopped
        }
    }
}

/// The mark in front of an activity wherever it is listed: what it does now
/// while it runs, how it ended after. `place` tells the lists apart.
pub fn step_mark(place: &str, step: &AgentStep) -> AnyElement {
    let kind = match step.status {
        ActivityStatus::Running | ActivityStatus::Starting => step.glyph,
        status => state_glyph(status),
    };
    let tint = match step.status {
        ActivityStatus::Completed
        | ActivityStatus::Cancelled
        | ActivityStatus::Stopped
        | ActivityStatus::Interrupted => color::text_tertiary(),
        status => status_tint(status),
    };
    if step.status.is_active() {
        let id = format!("{place}-mark-{}-{}", step.id, kind.key());
        return glyph(SharedString::from(id), kind, MARK, tint);
    }
    resting(kind, MARK, tint).into_any_element()
}

/// The live running duration as a compact clock (`1:23`), frozen at the
/// end time for finished activities. Empty when no start is known.
pub fn duration_text(activity: &ActivityInfo, now_ms: i64) -> String {
    activity
        .elapsed_seconds(now_ms)
        .map(when::elapsed)
        .unwrap_or_default()
}

/// Now in Unix milliseconds, for duration clocks.
pub fn now_ms() -> i64 {
    when::unix_now() * 1000
}

/// A thin progress bar, drawn only when the provider reported a
/// fraction. Returns `None` when it did not.
pub fn progress_bar(activity: &ActivityInfo) -> Option<AnyElement> {
    let fraction = activity
        .progress
        .as_ref()
        .and_then(|progress| progress.fraction())?;
    Some(
        div()
            .w_full()
            .h(size::progress_height())
            .rounded(radius::XS)
            .bg(color::sunken())
            .child(
                div()
                    .w(relative(fraction as f32))
                    .h_full()
                    .rounded(radius::XS)
                    .bg(status_tint(activity.status)),
            )
            .into_any_element(),
    )
}

/// The provider-reported progress line, when there is one to show.
pub fn progress_line(activity: &ActivityInfo) -> Option<String> {
    let progress = activity.progress.as_ref()?;
    let mut parts: Vec<String> = Vec::new();
    if let (Some(current), Some(total)) = (progress.current, progress.total) {
        parts.push(format!("{current:.0} of {total:.0}"));
    } else if let Some(fraction) = progress.fraction() {
        parts.push(format!("{:.0}%", fraction * 100.0));
    }
    if let Some(phase) = progress.phase.as_deref().filter(|phase| !phase.is_empty()) {
        parts.push(phase.to_string());
    }
    if let Some(message) = progress
        .message
        .as_deref()
        .filter(|message| !message.is_empty())
    {
        parts.push(message.to_string());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The compact second line for a strip/overview row, composed only
/// from real fields: subagents lead with their model and progress,
/// dev servers with the URL or port they announced, background tasks
/// and processes with their command. What the title already says is left
/// out. Joined with " · ", on one line, and truncated by the row itself.
pub fn strip_meta(activity: &ActivityInfo) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    match activity.kind {
        ActivityKind::Subagent => {
            if let Some(model) = model_line(activity) {
                parts.push(model);
            }
            if let Some(agent_type) = activity
                .agent_type
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                parts.push(agent_type.to_string());
            }
        }
        ActivityKind::DevServer => {
            if let Some(url) = activity.url.as_deref().filter(|url| !url.is_empty()) {
                parts.push(url.to_string());
            } else if let Some(port) = activity.port {
                parts.push(format!("port {port}"));
            }
            if let Some(project) = activity
                .cwd
                .as_deref()
                .filter(|cwd| !cwd.is_empty())
                .and_then(|cwd| {
                    std::path::Path::new(cwd)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
            {
                parts.push(project);
            }
            if let Some(pid) = activity.pid {
                parts.push(format!("PID {pid}"));
            }
        }
        ActivityKind::BackgroundTask => {
            if let Some(command) = activity
                .command
                .as_deref()
                .filter(|command| !command.is_empty())
            {
                parts.push(provider_name(&activity.provider));
                parts.push(command.to_string());
            } else if let Some(description) = activity
                .description
                .as_deref()
                .filter(|description| !description.is_empty())
            {
                parts.push(description.to_string());
            }
        }
        ActivityKind::Process => {
            if let Some(command) = activity
                .command
                .as_deref()
                .filter(|command| !command.is_empty())
            {
                parts.push(command.to_string());
            }
            if let Some(pid) = activity.pid {
                parts.push(format!("PID {pid}"));
            }
        }
    }
    if matches!(
        activity.kind,
        ActivityKind::Subagent | ActivityKind::BackgroundTask
    ) && let Some(progress) = progress_line(activity)
    {
        parts.push(progress);
    }
    // De-duplicate while keeping order (a command repeated as title
    // and description should not print twice).
    let title = one_line(&activity.title);
    let mut seen: Vec<String> = Vec::new();
    for part in parts {
        let part = one_line(&part);
        if part != title && !seen.contains(&part) {
            seen.push(part);
        }
    }
    if seen.is_empty() {
        return activity
            .description
            .as_deref()
            .map(one_line)
            .filter(|description| !description.is_empty() && *description != title);
    }
    Some(seen.join(" · "))
}

/// How the activity's model should be described, honestly: reported for
/// this activity, inherited from the session, or unavailable.
pub fn model_line(activity: &ActivityInfo) -> Option<String> {
    match activity.model.as_deref().filter(|model| !model.is_empty()) {
        Some(model) if activity.model_reported => Some(model.to_string()),
        Some(model) => Some(format!("{model} (session model)")),
        None => None,
    }
}

/// A compact label/value row for the detail view's metadata.
pub fn meta_row(label: &str, value: &str) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s3())
        .items_start()
        .child(
            div()
                .w(tokens::chat::META_LABEL)
                .flex_shrink_0()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(text::xs())
                .line_height(gpui_kit::relative(1.5))
                .text_color(color::text_secondary())
                .child(value.to_owned()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent::activity::{ActivityConfidence, ActivityInfo};

    fn activity(kind: ActivityKind, status: ActivityStatus) -> ActivityInfo {
        let mut info = ActivityInfo::new("id-1", "claude", kind, "Work");
        info.status = status;
        info
    }

    #[test]
    fn counter_label_leads_with_agents_and_appends_other_kinds() {
        let summary = ActivitySummary {
            subagents_active: 3,
            background_active: 1,
            servers_active: 0,
            processes_active: 2,
            terminal: 4,
            failed: 1,
            interrupted: 0,
            stopped: 0,
        };
        assert_eq!(
            summary.counter_label(),
            "3 agents running · 1 background task running · 2 processes running"
        );
        let single = ActivitySummary {
            subagents_active: 1,
            ..ActivitySummary::default()
        };
        assert_eq!(single.counter_label(), "1 agent running");
        let done = ActivitySummary {
            terminal: 3,
            failed: 1,
            ..ActivitySummary::default()
        };
        assert_eq!(done.counter_label(), "2 finished · 1 failed");
    }

    #[test]
    fn summarize_counts_active_and_terminal_by_kind() {
        let activities = vec![
            activity(ActivityKind::Subagent, ActivityStatus::Running),
            activity(ActivityKind::Subagent, ActivityStatus::Completed),
            activity(ActivityKind::DevServer, ActivityStatus::Running),
            activity(ActivityKind::Process, ActivityStatus::Failed),
        ];
        let summary = summarize(&activities);
        assert_eq!(summary.active_total(), 2);
        assert_eq!(summary.subagents_active, 1);
        assert_eq!(summary.servers_active, 1);
        assert_eq!(summary.terminal, 2);
        assert_eq!(summary.failed, 1);
        assert!(summary.active_total() + summary.terminal > 0);
        assert!(summarize(&[]).active_total() == 0);
    }

    #[test]
    fn strip_meta_uses_only_real_fields_by_kind() {
        // Subagent: reported model, no invented progress line parts.
        let mut sub = activity(ActivityKind::Subagent, ActivityStatus::Running);
        sub.model = Some("gpt-5.6-luna".to_string());
        sub.model_reported = true;
        sub.agent_type = Some("explorer".to_string());
        assert_eq!(strip_meta(&sub).as_deref(), Some("gpt-5.6-luna · explorer"));

        // Subagent without a model says nothing about one on the card.
        let bare = activity(ActivityKind::Subagent, ActivityStatus::Running);
        assert_eq!(strip_meta(&bare), None);

        // Dev server with a port but no URL shows the port, never a URL.
        let mut server = activity(ActivityKind::DevServer, ActivityStatus::Running);
        server.port = Some(5173);
        server.pid = Some(4242);
        server.cwd = Some("D:\\work\\my-app".to_string());
        assert_eq!(
            strip_meta(&server).as_deref(),
            Some("port 5173 · my-app · PID 4242")
        );
        server.url = Some("http://localhost:5173/".to_string());
        assert_eq!(
            strip_meta(&server).as_deref(),
            Some("http://localhost:5173/ · my-app · PID 4242")
        );

        // Process: command and pid.
        let mut proc = activity(ActivityKind::Process, ActivityStatus::Running);
        proc.command = Some("cargo test".to_string());
        proc.pid = Some(99);
        assert_eq!(strip_meta(&proc).as_deref(), Some("cargo test · PID 99"));

        // Background task: provider plus command, description fallback.
        let mut bg = activity(ActivityKind::BackgroundTask, ActivityStatus::Running);
        bg.command = Some("sleep 4".to_string());
        assert_eq!(strip_meta(&bg).as_deref(), Some("Claude · sleep 4"));
        let mut bg2 = activity(ActivityKind::BackgroundTask, ActivityStatus::Running);
        bg2.description = Some("Sleep then print".to_string());
        assert_eq!(strip_meta(&bg2).as_deref(), Some("Sleep then print"));
    }

    #[test]
    fn durations_freeze_at_completion_and_progress_stays_honest() {
        let mut info = activity(ActivityKind::Subagent, ActivityStatus::Completed);
        info.started_at_ms = Some(1_000_000);
        info.completed_at_ms = Some(1_065_000);
        assert_eq!(duration_text(&info, 9_999_999), "1:05");
        // No reported progress means no bar and no line.
        assert!(progress_bar(&info).is_none());
        let mut inferred = activity(ActivityKind::DevServer, ActivityStatus::Running);
        inferred.confidence = ActivityConfidence::Inferred;
        assert_eq!(inferred.confidence, ActivityConfidence::Inferred);
        assert!(model_line(&inferred).is_none());
        inferred.model = Some("claude-opus-5-5".to_string());
        assert_eq!(
            model_line(&inferred).as_deref(),
            Some("claude-opus-5-5 (session model)")
        );
        inferred.model_reported = true;
        assert_eq!(model_line(&inferred).as_deref(), Some("claude-opus-5-5"));
    }
}
