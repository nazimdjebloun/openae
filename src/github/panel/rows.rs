//! The GitHub panel's rows and words: one row per pull request, issue, run
//! and notification, and what a refusal means.

use std::time::{SystemTime, UNIX_EPOCH};

use forge::{
    CheckState, CheckSummary, Issue, IssueState, Label, Notification, NotificationSubject, PrState,
    PullRequest, RunConclusion, RunStatus, WorkflowRun,
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, Hsla, SharedString, div};

use crate::github::widgets::{Row, check_verdict, fact, label_tint, merged_tint, verdict};
use crate::ui::color;
use crate::ui::size;
use crate::ui::tight;
use crate::ui::tokens;

// Words -------------------------------------------------------------------

/// Seconds since `time`.
fn seconds(time: SystemTime) -> i64 {
    let then = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    (crate::when::unix_now() - then).max(0)
}

/// `time` as "3 days ago".
pub(crate) fn since(time: Option<SystemTime>) -> String {
    time.map_or_else(String::new, |time| crate::when::ago(seconds(time)))
}

/// `time` as "3d", for the edge of a row.
pub(crate) fn since_short(time: Option<SystemTime>) -> String {
    time.map_or_else(String::new, |time| crate::when::compact_ago(seconds(time)))
}

pub(crate) fn pr_icon(pull: &PullRequest) -> (Lucide, Hsla) {
    match (pull.state, pull.draft) {
        (PrState::Merged, _) => (Lucide::GitMerge, merged_tint().into()),
        (PrState::Closed, _) => (Lucide::GitPullRequestClosed, color::danger().into()),
        (PrState::Open, true) => (Lucide::GitPullRequestDraft, color::text_secondary().into()),
        (PrState::Open, false) => (Lucide::GitPullRequest, color::success().into()),
    }
}

pub(crate) fn issue_icon(issue: &Issue) -> (Lucide, Hsla) {
    match issue.state {
        IssueState::Open => (Lucide::CircleDot, color::success().into()),
        IssueState::Closed => (Lucide::CircleCheck, merged_tint().into()),
        IssueState::NotPlanned => (Lucide::CircleX, color::text_secondary().into()),
    }
}

pub(crate) fn checks_words(summary: &CheckSummary) -> String {
    let mut parts = Vec::new();
    if summary.failed > 0 {
        parts.push(format!("{} failing", summary.failed));
    }
    if summary.pending > 0 {
        parts.push(format!("{} running", summary.pending));
    }
    if summary.passed > 0 {
        parts.push(format!("{} passed", summary.passed));
    }
    if summary.skipped > 0 {
        parts.push(format!("{} skipped", summary.skipped));
    }
    if parts.is_empty() {
        "No checks".to_owned()
    } else {
        parts.join(", ")
    }
}

/// What the checks still ask for, for a line too short for every count: what
/// failed or is running, or the whole count when nothing is.
pub(crate) fn checks_short(summary: &CheckSummary) -> String {
    if summary.failed + summary.pending == 0 {
        return checks_words(summary);
    }
    checks_words(&CheckSummary {
        failed: summary.failed,
        pending: summary.pending,
        ..CheckSummary::default()
    })
}

// Rows --------------------------------------------------------------------

/// Words that give way to nothing else on their line.
fn kept(words: impl Into<SharedString>) -> Div {
    div().flex_shrink_0().child(words.into())
}

/// Words that shorten when the line runs out.
fn cut(words: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().child(words.into())
}

/// A thing's labels as dots in their colors, named on hover.
fn label_dots(id: &str, labels: &[Label]) -> Option<AnyElement> {
    if labels.is_empty() {
        return None;
    }
    let names: SharedString = labels
        .iter()
        .map(|label| label.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
        .into();
    Some(
        h_flex()
            .id(SharedString::from(format!("{id}-labels")))
            .flex_shrink_0()
            .gap(tight::XS)
            .items_center()
            .children(labels.iter().take(3).map(|label| {
                div()
                    .size(tokens::github::LABEL_DOT)
                    .rounded_full()
                    .bg(label_tint(&label.color))
            }))
            .tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx))
            .into_any_element(),
    )
}

fn comment_count(count: u64) -> Option<AnyElement> {
    (count > 0).then(|| {
        fact(Lucide::MessageSquare, count.to_string())
            .flex_shrink_0()
            .gap(tight::XS)
            .text_color(color::text_tertiary())
            .into_any_element()
    })
}

/// Where a pull request's checks stand, as a mark with the counts on hover.
fn checks_mark(id: &str, summary: CheckSummary) -> Option<AnyElement> {
    let state = summary.state();
    if state == CheckState::None {
        return None;
    }
    let words = checks_words(&summary);
    Some(
        div()
            .id(SharedString::from(format!("{id}-checks")))
            .flex_shrink_0()
            .child(check_verdict(state).mark(SharedString::from(format!("{id}-checks-mark")), 13.))
            .tooltip(move |window, cx| Tooltip::new(words.clone()).build(window, cx))
            .into_any_element(),
    )
}

pub(super) fn pull_row(id: &str, pull: &PullRequest, checks: Option<CheckSummary>) -> Row {
    let (icon, tint) = pr_icon(pull);
    let mut row = Row::new(
        id.to_owned(),
        Icon::new(icon)
            .size(size::icon_md())
            .text_color(tint)
            .into_any_element(),
        pull.title.clone(),
    )
    .time(since_short(pull.updated_at), since(pull.updated_at))
    .detail(kept(format!("#{}", pull.number)))
    .detail(cut(pull.author.clone()))
    .dimmed(pull.state != PrState::Open);
    if pull.draft && pull.state == PrState::Open {
        row = row.detail(kept("Draft"));
    }
    row.end(label_dots(id, &pull.labels))
        .end(comment_count(pull.comments.unwrap_or(0)))
        .end(checks.and_then(|summary| checks_mark(id, summary)))
}

pub(super) fn issue_row(id: &str, issue: &Issue) -> Row {
    let (icon, tint) = issue_icon(issue);
    Row::new(
        id.to_owned(),
        Icon::new(icon)
            .size(size::icon_md())
            .text_color(tint)
            .into_any_element(),
        issue.title.clone(),
    )
    .time(since_short(issue.updated_at), since(issue.updated_at))
    .detail(kept(format!("#{}", issue.number)))
    .detail(cut(issue.author.clone()))
    .dimmed(issue.state != IssueState::Open)
    .end(label_dots(id, &issue.labels))
    .end(comment_count(issue.comments))
}

/// A run, led by what it ran for: the commit's or pull request's title.
/// A run that passed says so with its mark alone; any other names how it
/// stands.
pub(super) fn run_row(id: &str, run: &WorkflowRun) -> Row {
    let face = verdict(run.status, run.conclusion);
    let title = if run.title.is_empty() {
        run.name.clone()
    } else {
        run.title.clone()
    };
    let mut row = Row::new(
        id.to_owned(),
        face.mark(SharedString::from(format!("{id}-mark")), 15.),
        title,
    )
    .time(since_short(run.updated_at), since(run.updated_at));
    if run.conclusion != Some(RunConclusion::Success) {
        row = row.detail(div().flex_shrink_0().child(face.line(id)));
    }
    let from = run.branch.clone().unwrap_or_else(|| run.event.clone());
    let took = (run.status == RunStatus::Completed)
        .then(|| crate::github::run_panel::took(run.started_at, run.updated_at))
        .flatten();
    row.detail(kept(format!("{} #{}", run.name, run.number)))
        .detail(cut(from))
        .end(took.map(|took| kept(took).into_any_element()))
        .dimmed(run.conclusion == Some(RunConclusion::Skipped))
}

pub(super) fn notification_row(id: &str, notification: &Notification) -> Row {
    let (icon, kind) = match &notification.subject {
        NotificationSubject::PullRequest(number) => (Lucide::GitPullRequest, format!("#{number}")),
        NotificationSubject::Issue(number) => (Lucide::CircleDot, format!("#{number}")),
        NotificationSubject::Other(kind) => (Lucide::Bell, kind.clone()),
    };
    let tint = if notification.unread {
        color::info()
    } else {
        color::text_tertiary()
    };
    Row::new(
        id.to_owned(),
        Icon::new(icon)
            .size(size::icon_md())
            .text_color(tint)
            .into_any_element(),
        notification.title.clone(),
    )
    .time(
        since_short(notification.updated_at),
        since(notification.updated_at),
    )
    .detail(kept(reason_words(&notification.reason)))
    .detail(cut(format!("{} {kind}", notification.repo)))
    .dimmed(!notification.unread)
}

/// Why GitHub sent a notification, in words.
fn reason_words(reason: &str) -> String {
    match reason {
        "review_requested" => "Review requested".to_owned(),
        "author" => "You opened it".to_owned(),
        "assign" => "Assigned to you".to_owned(),
        "mention" => "Mentioned you".to_owned(),
        "team_mention" => "Mentioned your team".to_owned(),
        "comment" => "You commented".to_owned(),
        "ci_activity" => "CI".to_owned(),
        "state_change" => "State changed".to_owned(),
        "subscribed" => "Watching".to_owned(),
        other => {
            let words = other.replace('_', " ");
            let mut letters = words.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().collect::<String>() + letters.as_str()
            })
        }
    }
}

/// What a list or tab reads, for saying which permission a refusal is
/// about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    PullRequests,
    Issues,
    Actions,
    Checks,
    Repository,
}

impl Need {
    /// What is read, and the repository permission that reads it.
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::PullRequests => ("pull requests", "Pull requests"),
            Self::Issues => ("issues", "Issues"),
            Self::Actions => ("CI runs", "Actions"),
            Self::Checks => ("checks", "Checks"),
            Self::Repository => ("this repo", "Metadata and Contents"),
        }
    }
}

/// An error in words the user can act on: which permission a refusal
/// wants, and where to give it.
pub(crate) fn explain(error: &forge::ForgeError, need: Need) -> String {
    use forge::ForgeError;
    let (what, permission) = need.words();
    match error {
        ForgeError::Forbidden(message) if message.contains("SAML") => format!(
            "This repo's organization wants single sign-on: authorize your token for it on GitHub, then refresh. ({message})"
        ),
        ForgeError::Forbidden(message) => {
            let said = if message.is_empty() {
                String::new()
            } else {
                format!(" GitHub said: {message}")
            };
            format!(
                "This sign-in can't read {what}. Give it read access to \"{permission}\" (a fine-grained token's or the GitHub App's repository permissions), then refresh.{said}"
            )
        }
        ForgeError::NotFound => format!(
            "GitHub shows no {what} here to this sign-in. If the repo is private, the token or GitHub App needs access to it: fine-grained tokens list their repos, and a GitHub App must be installed on the repo."
        ),
        ForgeError::Http {
            status: 405 | 409 | 422,
            message,
        } if !message.is_empty() => format!("GitHub refused: {message}"),
        other => sentence(&other.to_string()),
    }
}

/// The same words, starting with a capital.
fn sentence(words: &str) -> String {
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A failed write in words the user can act on.
pub(crate) fn explain_write(error: &forge::ForgeError, need: Need) -> String {
    use forge::ForgeError;
    let (_, permission) = need.words();
    match error {
        ForgeError::Forbidden(message) if !message.contains("SAML") => {
            let said = if message.is_empty() {
                String::new()
            } else {
                format!(" GitHub said: {message}")
            };
            format!(
                "This sign-in can't make that change. Give it read and write access to \"{permission}\" (a fine-grained token's or the GitHub App's repository permissions).{said}"
            )
        }
        ForgeError::NotFound => format!(
            "GitHub refused the change as not found: this sign-in may lack write access to \"{permission}\", or the repo isn't one it can reach."
        ),
        other => explain(other, need),
    }
}
