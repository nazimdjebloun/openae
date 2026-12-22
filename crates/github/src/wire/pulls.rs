//! Pull requests as GitHub sends them: the request, its files, comments and commits.

use forge::{Comment, ForgeCommit, PrCommit, PrFile, PrFileStatus, PrState, PullRequest, Reaction};
use serde::Deserialize;

use super::{Milestone, User, WireLabel, labels, login, time};

#[derive(Deserialize)]
pub(crate) struct Branch {
    #[serde(rename = "ref")]
    name: String,
    #[serde(default)]
    label: Option<String>,
    sha: String,
}

#[derive(Deserialize)]
pub(crate) struct WirePull {
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    merged: Option<bool>,
    #[serde(default)]
    user: Option<User>,
    base: Branch,
    head: Branch,
    #[serde(default)]
    labels: Vec<WireLabel>,
    #[serde(default)]
    requested_reviewers: Vec<User>,
    #[serde(default)]
    assignees: Vec<User>,
    #[serde(default)]
    milestone: Option<Milestone>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    mergeable_state: Option<String>,
    #[serde(default)]
    commits: Option<u64>,
    #[serde(default)]
    additions: Option<u64>,
    #[serde(default)]
    deletions: Option<u64>,
    #[serde(default)]
    changed_files: Option<u64>,
    #[serde(default)]
    comments: Option<u64>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    html_url: String,
}

impl From<WirePull> for PullRequest {
    fn from(pull: WirePull) -> Self {
        let merged = pull.merged.unwrap_or(false) || pull.merged_at.is_some();
        let state = match (pull.state.as_str(), merged) {
            (_, true) => PrState::Merged,
            ("open", _) => PrState::Open,
            _ => PrState::Closed,
        };
        // A fork's head reads `owner:branch`; the repo's own just `branch`.
        let owner = |label: &Option<String>| {
            label
                .as_deref()
                .and_then(|label| label.split_once(':'))
                .map(|(owner, _)| owner.to_owned())
        };
        let head = if owner(&pull.head.label) == owner(&pull.base.label) {
            pull.head.name.clone()
        } else {
            pull.head
                .label
                .clone()
                .unwrap_or_else(|| pull.head.name.clone())
        };
        Self {
            number: pull.number,
            title: pull.title,
            state,
            draft: pull.draft,
            author: login(&pull.user),
            base: pull.base.name,
            head,
            head_branch: pull.head.name,
            head_sha: pull.head.sha,
            labels: labels(pull.labels),
            reviewers: pull
                .requested_reviewers
                .into_iter()
                .map(|user| user.login)
                .collect(),
            assignees: pull.assignees.into_iter().map(|user| user.login).collect(),
            milestone: pull.milestone.map(|milestone| milestone.title),
            body: pull.body,
            merge_state: pull.mergeable_state.filter(|state| state != "unknown"),
            commits: pull.commits,
            additions: pull.additions,
            deletions: pull.deletions,
            changed_files: pull.changed_files,
            comments: pull.comments,
            created_at: time(&pull.created_at),
            updated_at: time(&pull.updated_at),
            url: pull.html_url,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct WireFile {
    filename: String,
    #[serde(default)]
    previous_filename: Option<String>,
    status: String,
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
    #[serde(default)]
    patch: Option<String>,
}

impl From<WireFile> for PrFile {
    fn from(file: WireFile) -> Self {
        let status = match file.status.as_str() {
            "added" => PrFileStatus::Added,
            "modified" => PrFileStatus::Modified,
            "removed" => PrFileStatus::Removed,
            "renamed" => PrFileStatus::Renamed,
            "copied" => PrFileStatus::Copied,
            _ => PrFileStatus::Changed,
        };
        Self {
            path: file.filename,
            previous_path: file.previous_filename,
            status,
            additions: file.additions,
            deletions: file.deletions,
            patch: file.patch,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct WireComment {
    id: u64,
    #[serde(default)]
    user: Option<User>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    html_url: String,
    #[serde(default)]
    reactions: Option<Reactions>,
}

impl From<WireComment> for Comment {
    fn from(comment: WireComment) -> Self {
        Self {
            id: comment.id,
            author: login(&comment.user),
            body: comment.body.unwrap_or_default(),
            created_at: time(&comment.created_at),
            url: comment.html_url,
            reactions: comment.reactions.map(Reactions::counts).unwrap_or_default(),
        }
    }
}

/// A comment's reaction counts.
#[derive(Deserialize, Default)]
pub(crate) struct Reactions {
    #[serde(default, rename = "+1")]
    plus_one: u64,
    #[serde(default, rename = "-1")]
    minus_one: u64,
    #[serde(default)]
    laugh: u64,
    #[serde(default)]
    hooray: u64,
    #[serde(default)]
    confused: u64,
    #[serde(default)]
    heart: u64,
    #[serde(default)]
    rocket: u64,
    #[serde(default)]
    eyes: u64,
}

impl Reactions {
    pub(super) fn counts(self) -> Vec<(Reaction, u64)> {
        [
            (Reaction::PlusOne, self.plus_one),
            (Reaction::MinusOne, self.minus_one),
            (Reaction::Laugh, self.laugh),
            (Reaction::Hooray, self.hooray),
            (Reaction::Confused, self.confused),
            (Reaction::Heart, self.heart),
            (Reaction::Rocket, self.rocket),
            (Reaction::Eyes, self.eyes),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .collect()
    }
}
#[derive(Deserialize)]
pub(crate) struct GitPerson {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    date: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct GitCommit {
    #[serde(default)]
    message: String,
    #[serde(default)]
    author: Option<GitPerson>,
}

#[derive(Deserialize)]
pub(crate) struct WireCommit {
    sha: String,
    #[serde(default)]
    html_url: String,
    commit: GitCommit,
    #[serde(default)]
    author: Option<User>,
}

impl From<WireCommit> for PrCommit {
    fn from(commit: WireCommit) -> Self {
        let person = commit.commit.author;
        let author = commit
            .author
            .map(|user| user.login)
            .or_else(|| person.as_ref().and_then(|person| person.name.clone()))
            .unwrap_or_else(|| "unknown".to_owned());
        Self {
            title: commit
                .commit
                .message
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
            sha: commit.sha,
            author,
            authored_at: person.and_then(|person| time(&person.date)),
            url: commit.html_url,
        }
    }
}

/// The stats a single commit's response carries.
#[derive(Deserialize, Default)]
pub(crate) struct WireStats {
    #[serde(default)]
    additions: u64,
    #[serde(default)]
    deletions: u64,
}

/// One commit read on its own, with its message, author, stats and files.
#[derive(Deserialize)]
pub(crate) struct WireCommitDetail {
    sha: String,
    #[serde(default)]
    html_url: String,
    commit: GitCommit,
    #[serde(default)]
    author: Option<User>,
    #[serde(default)]
    files: Vec<WireFile>,
    #[serde(default)]
    stats: Option<WireStats>,
}

impl From<WireCommitDetail> for ForgeCommit {
    fn from(detail: WireCommitDetail) -> Self {
        let person = detail.commit.author;
        let author = detail
            .author
            .map(|user| user.login)
            .or_else(|| person.as_ref().and_then(|person| person.name.clone()))
            .unwrap_or_else(|| "unknown".to_owned());
        let (additions, deletions) = match detail.stats {
            Some(stats) => (stats.additions, stats.deletions),
            None => detail.files.iter().fold((0, 0), |(added, removed), file| {
                (added + file.additions, removed + file.deletions)
            }),
        };
        let message = detail.commit.message;
        let title = message.lines().next().unwrap_or_default().to_owned();
        Self {
            sha: detail.sha,
            title,
            message,
            author,
            authored_at: person.and_then(|person| time(&person.date)),
            additions,
            deletions,
            files: detail.files.into_iter().map(PrFile::from).collect(),
            url: detail.html_url,
        }
    }
}
