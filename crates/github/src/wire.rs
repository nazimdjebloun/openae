//! GitHub's JSON, as far as the app reads it, and the step to `forge`'s
//! records. Every field the app can do without is optional, so a field
//! GitHub drops or nulls doesn't fail the whole list.

mod ci;
mod issues;
mod pulls;
mod repo;
mod review;

use forge::{Account, Label, parse_time};
use serde::Deserialize;

fn time(text: &Option<String>) -> Option<std::time::SystemTime> {
    text.as_deref().and_then(parse_time)
}

#[derive(Deserialize)]
pub(crate) struct User {
    pub(crate) login: String,
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[serde(default)]
    pub(crate) avatar_url: Option<String>,
    #[serde(default, rename = "type")]
    pub(crate) kind: Option<String>,
}

impl User {
    pub(crate) fn into_account(self, host: &str) -> Account {
        Account {
            login: self.login,
            name: self.name,
            avatar_url: self.avatar_url,
            kind: self.kind.unwrap_or_else(|| "User".to_owned()),
            host: host.to_owned(),
        }
    }
}

fn login(user: &Option<User>) -> String {
    user.as_ref()
        .map_or_else(|| "ghost".to_owned(), |user| user.login.clone())
}

#[derive(Deserialize)]
pub(crate) struct WireLabel {
    name: String,
    #[serde(default)]
    color: Option<String>,
}

pub(crate) fn labels(labels: Vec<WireLabel>) -> Vec<Label> {
    labels
        .into_iter()
        .map(|label| Label {
            name: label.name,
            color: label.color.unwrap_or_else(|| "888888".to_owned()),
        })
        .collect()
}

#[derive(Deserialize)]
pub(crate) struct Milestone {
    title: String,
}

pub(crate) use ci::{
    Artifacts, CheckRuns, CombinedStatus, Jobs, Runs, WireAnnotation, WireRun, Workflows,
    run_conclusion, run_status,
};
pub(crate) use issues::WireIssue;
pub(crate) use pulls::{WireComment, WireCommit, WireCommitDetail, WireFile, WirePull};
pub(crate) use repo::{Contents, Login, Repo, WireMilestone, WireReadme, WireRelease};
pub(crate) use review::{Message, WireNotification, WireReview, WireReviewComment};

#[cfg(test)]
mod tests;
