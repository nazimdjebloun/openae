//! Reviews, review comments and notifications as GitHub sends them.

use forge::{Notification, NotificationSubject, Review, ReviewComment, ReviewState};
use serde::Deserialize;

use super::pulls::Reactions;
use super::{User, login, time};

#[derive(Deserialize)]
pub(crate) struct Subject {
    title: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
pub(crate) struct NotificationRepo {
    full_name: String,
}

#[derive(Deserialize)]
pub(crate) struct WireNotification {
    id: String,
    repository: NotificationRepo,
    subject: Subject,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    unread: bool,
    #[serde(default)]
    updated_at: Option<String>,
}

impl From<WireNotification> for Notification {
    fn from(notification: WireNotification) -> Self {
        // The subject's API URL ends in its number: `.../pulls/12`.
        let number = notification
            .subject
            .url
            .as_deref()
            .and_then(|url| url.rsplit('/').next())
            .and_then(|last| last.parse::<u64>().ok());
        let subject = match (notification.subject.kind.as_str(), number) {
            ("PullRequest", Some(number)) => NotificationSubject::PullRequest(number),
            ("Issue", Some(number)) => NotificationSubject::Issue(number),
            (kind, _) => NotificationSubject::Other(kind.to_owned()),
        };
        Self {
            id: notification.id,
            repo: notification.repository.full_name,
            subject,
            title: notification.subject.title,
            reason: notification.reason,
            unread: notification.unread,
            updated_at: time(&notification.updated_at),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Message {
    #[serde(default)]
    pub(crate) message: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct WireReview {
    id: u64,
    #[serde(default)]
    user: Option<User>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    submitted_at: Option<String>,
    #[serde(default)]
    html_url: String,
}

impl From<WireReview> for Review {
    fn from(review: WireReview) -> Self {
        let state = match review.state.as_str() {
            "APPROVED" => ReviewState::Approved,
            "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
            "DISMISSED" => ReviewState::Dismissed,
            "PENDING" => ReviewState::Pending,
            _ => ReviewState::Commented,
        };
        Self {
            id: review.id,
            author: login(&review.user),
            state,
            body: review.body.unwrap_or_default(),
            submitted_at: time(&review.submitted_at),
            url: review.html_url,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct WireReviewComment {
    id: u64,
    #[serde(default)]
    user: Option<User>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    line: Option<u64>,
    #[serde(default)]
    original_line: Option<u64>,
    #[serde(default)]
    start_line: Option<u64>,
    #[serde(default)]
    original_start_line: Option<u64>,
    #[serde(default)]
    side: Option<String>,
    #[serde(default)]
    reactions: Option<Reactions>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    diff_hunk: String,
    #[serde(default)]
    in_reply_to_id: Option<u64>,
    #[serde(default)]
    pull_request_review_id: Option<u64>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    html_url: String,
}

impl From<WireReviewComment> for ReviewComment {
    fn from(comment: WireReviewComment) -> Self {
        Self {
            id: comment.id,
            author: login(&comment.user),
            path: comment.path,
            outdated: comment.line.is_none(),
            line: comment.line.or(comment.original_line),
            start_line: comment.start_line.or(comment.original_start_line),
            side: comment.side,
            reactions: comment.reactions.map(Reactions::counts).unwrap_or_default(),
            body: comment.body,
            diff_hunk: comment.diff_hunk,
            reply_to: comment.in_reply_to_id,
            review: comment.pull_request_review_id,
            created_at: time(&comment.created_at),
            url: comment.html_url,
        }
    }
}
