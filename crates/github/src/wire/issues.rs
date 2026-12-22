//! Issues as GitHub sends them.

use forge::{Issue, IssueState};
use serde::Deserialize;

use super::{Milestone, User, WireLabel, labels, login, time};

#[derive(Deserialize)]
pub(crate) struct WireIssue {
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    state_reason: Option<String>,
    #[serde(default)]
    user: Option<User>,
    #[serde(default)]
    labels: Vec<WireLabel>,
    #[serde(default)]
    assignees: Vec<User>,
    #[serde(default)]
    milestone: Option<Milestone>,
    #[serde(default)]
    comments: u64,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    html_url: String,
    /// Present on the issues list's pull requests.
    #[serde(default)]
    pull_request: Option<serde_json::Value>,
}

impl WireIssue {
    pub(crate) fn is_pull_request(&self) -> bool {
        self.pull_request.is_some()
    }
}

impl From<WireIssue> for Issue {
    fn from(issue: WireIssue) -> Self {
        let state = match (issue.state.as_str(), issue.state_reason.as_deref()) {
            ("open", _) => IssueState::Open,
            (_, Some("not_planned")) => IssueState::NotPlanned,
            _ => IssueState::Closed,
        };
        Self {
            number: issue.number,
            title: issue.title,
            state,
            author: login(&issue.user),
            labels: labels(issue.labels),
            assignees: issue.assignees.into_iter().map(|user| user.login).collect(),
            milestone: issue.milestone.map(|milestone| milestone.title),
            comments: issue.comments,
            body: issue.body,
            created_at: time(&issue.created_at),
            updated_at: time(&issue.updated_at),
            url: issue.html_url,
        }
    }
}
