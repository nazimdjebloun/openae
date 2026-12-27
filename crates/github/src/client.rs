//! The REST client: one signed-in account on one host.

mod transport;

use base64::Engine as _;
use forge::{
    Account, Annotation, Artifact, Capabilities, CheckRun, CheckSummary, CloseReason, Comment,
    CommentKind, Fetched, Forge, ForgeCommit, ForgeError, Issue, IssueEdit, Job, Label, ListState,
    MergeMethod, Milestone, NewPullRequest, NewReviewComment, Notification, PrCommit, PrFile,
    PullRequest, RateLimit, Reaction, Readme, Release, RemoteRepo, Repository, Review,
    ReviewComment, ReviewThread, ReviewVerdict, Workflow, WorkflowInput, WorkflowRun,
};

use serde_json::json;

use crate::net::Net;
use crate::wire;

use transport::{Answer, Limits, Method, encode_path, fetched};

/// Rows asked for per page: the most GitHub gives.
const PAGE: usize = 100;
/// Pages read of a list that is read whole.
const MAX_PAGES: usize = 30;
/// Pages read of the pull request and issue lists, newest change first.
const LIST_PAGES: usize = 3;

/// Rows of a list read ahead of the whole of it: about what shows at once.
const NEWEST: usize = 30;

/// GitHub, as one account sees it. Cheap to share: calls block, so the app
/// makes them on its background executor.
pub struct GitHub {
    host: String,
    api: String,
    token: String,
    net: Net,
    /// The request budget the last read reported.
    limits: Limits,
}

impl std::fmt::Debug for GitHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the token.
        f.debug_struct("GitHub")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// The query of a list in `state`, the last changed first.
fn newest_first(state: ListState) -> [(&'static str, String); 3] {
    [
        ("state", state.as_param().to_owned()),
        ("sort", "updated".to_owned()),
        ("direction", "desc".to_owned()),
    ]
}

/// The issues list carries pull requests too.
fn only_issues(rows: Vec<wire::WireIssue>) -> Vec<Issue> {
    rows.into_iter()
        .filter(|issue| !issue.is_pull_request())
        .map(Issue::from)
        .collect()
}

impl Forge for GitHub {
    fn host(&self) -> &str {
        &self.host
    }

    fn rate_limit(&self) -> Option<RateLimit> {
        self.limits.get()
    }

    fn reconnect(&self) {
        self.net.reconnect();
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            pull_requests: true,
            issues: true,
            ci: true,
            notifications: true,
            conditional_requests: true,
        }
    }

    fn account(&self) -> Result<Account, ForgeError> {
        let user: wire::User = self.get_fresh("/user", &[])?;
        Ok(user.into_account(&self.host))
    }

    fn repository(&self, repo: &RemoteRepo) -> Result<Repository, ForgeError> {
        let wire: wire::Repo = self.get_fresh(&Self::repo_path(repo), &[])?;
        Ok(wire.into())
    }

    fn pull_requests(
        &self,
        repo: &RemoteRepo,
        state: ListState,
        etag: Option<&str>,
    ) -> Result<Fetched<Vec<PullRequest>>, ForgeError> {
        let answer: Answer<Vec<wire::WirePull>> = self.get_recent(
            &format!("{}/pulls", Self::repo_path(repo)),
            &newest_first(state),
            etag,
        )?;
        Ok(fetched(answer))
    }

    fn newest_pull_requests(
        &self,
        repo: &RemoteRepo,
        state: ListState,
    ) -> Result<Vec<PullRequest>, ForgeError> {
        let mut query = newest_first(state).to_vec();
        query.push(("per_page", NEWEST.to_string()));
        let rows: Vec<wire::WirePull> =
            self.get_fresh(&format!("{}/pulls", Self::repo_path(repo)), &query)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    fn branch_pull_requests(
        &self,
        repo: &RemoteRepo,
        branch: &str,
    ) -> Result<Vec<PullRequest>, ForgeError> {
        let wire: Vec<wire::WirePull> = self.get_fresh(
            &format!("{}/pulls", Self::repo_path(repo)),
            &[
                ("head", format!("{}:{branch}", repo.owner)),
                ("state", "all".to_owned()),
                ("sort", "created".to_owned()),
                ("direction", "desc".to_owned()),
                ("per_page", "5".to_owned()),
            ],
        )?;
        Ok(wire.into_iter().map(Into::into).collect())
    }

    fn pull_request(&self, repo: &RemoteRepo, number: u64) -> Result<PullRequest, ForgeError> {
        let wire: wire::WirePull =
            self.get_fresh(&format!("{}/pulls/{number}", Self::repo_path(repo)), &[])?;
        Ok(wire.into())
    }

    fn pull_request_files(
        &self,
        repo: &RemoteRepo,
        number: u64,
    ) -> Result<Vec<PrFile>, ForgeError> {
        let files: Vec<wire::WireFile> =
            self.get_all(&format!("{}/pulls/{number}/files", Self::repo_path(repo)))?;
        Ok(files.into_iter().map(PrFile::from).collect())
    }

    fn issues(
        &self,
        repo: &RemoteRepo,
        state: ListState,
        etag: Option<&str>,
    ) -> Result<Fetched<Vec<Issue>>, ForgeError> {
        let answer: Answer<Vec<wire::WireIssue>> = self.get_recent(
            &format!("{}/issues", Self::repo_path(repo)),
            &newest_first(state),
            etag,
        )?;
        Ok(match answer {
            Answer::Fresh(rows, etag) => Fetched::Fresh {
                value: only_issues(rows),
                etag,
            },
            Answer::NotModified => Fetched::NotModified,
        })
    }

    fn newest_issues(&self, repo: &RemoteRepo, state: ListState) -> Result<Vec<Issue>, ForgeError> {
        let mut query = newest_first(state).to_vec();
        query.push(("per_page", NEWEST.to_string()));
        let rows: Vec<wire::WireIssue> =
            self.get_fresh(&format!("{}/issues", Self::repo_path(repo)), &query)?;
        Ok(only_issues(rows))
    }

    fn issue(&self, repo: &RemoteRepo, number: u64) -> Result<Issue, ForgeError> {
        let wire: wire::WireIssue =
            self.get_fresh(&format!("{}/issues/{number}", Self::repo_path(repo)), &[])?;
        Ok(wire.into())
    }

    fn comments(&self, repo: &RemoteRepo, number: u64) -> Result<Vec<Comment>, ForgeError> {
        let comments: Vec<wire::WireComment> = self.get_all(&format!(
            "{}/issues/{number}/comments",
            Self::repo_path(repo)
        ))?;
        Ok(comments.into_iter().map(Comment::from).collect())
    }

    fn reviews(&self, repo: &RemoteRepo, number: u64) -> Result<Vec<Review>, ForgeError> {
        let reviews: Vec<wire::WireReview> =
            self.get_all(&format!("{}/pulls/{number}/reviews", Self::repo_path(repo)))?;
        Ok(reviews.into_iter().map(Review::from).collect())
    }

    fn review_comments(
        &self,
        repo: &RemoteRepo,
        number: u64,
    ) -> Result<Vec<ReviewComment>, ForgeError> {
        let comments: Vec<wire::WireReviewComment> = self.get_all(&format!(
            "{}/pulls/{number}/comments",
            Self::repo_path(repo)
        ))?;
        Ok(comments.into_iter().map(ReviewComment::from).collect())
    }

    fn pull_request_commits(
        &self,
        repo: &RemoteRepo,
        number: u64,
    ) -> Result<Vec<PrCommit>, ForgeError> {
        let commits: Vec<wire::WireCommit> =
            self.get_all(&format!("{}/pulls/{number}/commits", Self::repo_path(repo)))?;
        Ok(commits.into_iter().map(PrCommit::from).collect())
    }

    fn commit(&self, repo: &RemoteRepo, sha: &str) -> Result<ForgeCommit, ForgeError> {
        let detail: wire::WireCommitDetail =
            self.get_fresh(&format!("{}/commits/{sha}", Self::repo_path(repo)), &[])?;
        Ok(detail.into())
    }

    fn workflow_run(&self, repo: &RemoteRepo, id: u64) -> Result<WorkflowRun, ForgeError> {
        let run: wire::WireRun =
            self.get_fresh(&format!("{}/actions/runs/{id}", Self::repo_path(repo)), &[])?;
        Ok(run.into())
    }

    fn run_jobs(&self, repo: &RemoteRepo, run: u64) -> Result<Vec<Job>, ForgeError> {
        let jobs = self.get_all_in(
            &format!("{}/actions/runs/{run}/jobs", Self::repo_path(repo)),
            |page: wire::Jobs| page.jobs,
        )?;
        Ok(jobs.into_iter().map(Job::from).collect())
    }

    fn job_log(&self, repo: &RemoteRepo, job: u64) -> Result<String, ForgeError> {
        self.get_text(
            &format!("{}/actions/jobs/{job}/logs", Self::repo_path(repo)),
            "application/vnd.github+json",
        )?
        .ok_or(ForgeError::NotFound)
    }

    fn run_artifacts(&self, repo: &RemoteRepo, run: u64) -> Result<Vec<Artifact>, ForgeError> {
        let artifacts = self.get_all_in(
            &format!("{}/actions/runs/{run}/artifacts", Self::repo_path(repo)),
            |page: wire::Artifacts| page.artifacts,
        )?;
        Ok(artifacts.into_iter().map(Artifact::from).collect())
    }

    fn check_runs(&self, repo: &RemoteRepo, sha: &str) -> Result<Vec<CheckRun>, ForgeError> {
        let runs = self.get_all_in(
            &format!("{}/commits/{sha}/check-runs", Self::repo_path(repo)),
            |page: wire::CheckRuns| page.check_runs,
        )?;
        Ok(runs.into_iter().map(CheckRun::from).collect())
    }

    fn annotations(&self, repo: &RemoteRepo, check: u64) -> Result<Vec<Annotation>, ForgeError> {
        let annotations: Vec<wire::WireAnnotation> = self.get_all(&format!(
            "{}/check-runs/{check}/annotations",
            Self::repo_path(repo)
        ))?;
        Ok(annotations.into_iter().map(Annotation::from).collect())
    }

    fn languages(&self, repo: &RemoteRepo) -> Result<Vec<(String, u64)>, ForgeError> {
        let languages: serde_json::Map<String, serde_json::Value> =
            self.get_fresh(&format!("{}/languages", Self::repo_path(repo)), &[])?;
        let mut languages: Vec<(String, u64)> = languages
            .into_iter()
            .map(|(name, bytes)| (name, bytes.as_u64().unwrap_or(0)))
            .collect();
        languages.sort_by_key(|language| std::cmp::Reverse(language.1));
        Ok(languages)
    }

    fn latest_release(&self, repo: &RemoteRepo) -> Result<Option<Release>, ForgeError> {
        match self.get_fresh::<wire::WireRelease>(
            &format!("{}/releases/latest", Self::repo_path(repo)),
            &[],
        ) {
            Ok(release) => Ok(Some(release.into())),
            Err(ForgeError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn readme(&self, repo: &RemoteRepo) -> Result<Option<Readme>, ForgeError> {
        let path = format!("{}/readme", Self::repo_path(repo));
        let found: wire::WireReadme = match self.get_fresh(&path, &[]) {
            Ok(found) => found,
            Err(ForgeError::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        let markdown = if found.encoding == "base64" {
            let packed: String = found.content.split_whitespace().collect();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(packed)
                .map_err(|error| ForgeError::Decode(error.to_string()))?;
            String::from_utf8_lossy(&bytes).into_owned()
        } else {
            // Files over the contents API's size limit come raw instead.
            self.get_text(&path, "application/vnd.github.raw+json")?
                .unwrap_or_default()
        };
        Ok(Some(Readme {
            markdown,
            path: found.path,
        }))
    }

    fn add_comment(
        &self,
        repo: &RemoteRepo,
        number: u64,
        body: &str,
    ) -> Result<Comment, ForgeError> {
        let comment: wire::WireComment = self.send_as(
            Method::Post,
            &format!("{}/issues/{number}/comments", Self::repo_path(repo)),
            json!({ "body": body }),
        )?;
        Ok(comment.into())
    }

    fn submit_review(
        &self,
        repo: &RemoteRepo,
        number: u64,
        verdict: ReviewVerdict,
        body: &str,
    ) -> Result<Review, ForgeError> {
        let event = match verdict {
            ReviewVerdict::Approve => "APPROVE",
            ReviewVerdict::RequestChanges => "REQUEST_CHANGES",
            ReviewVerdict::Comment => "COMMENT",
        };
        let mut request = json!({ "event": event });
        if !body.trim().is_empty() {
            request["body"] = json!(body);
        }
        let review: wire::WireReview = self.send_as(
            Method::Post,
            &format!("{}/pulls/{number}/reviews", Self::repo_path(repo)),
            request,
        )?;
        Ok(review.into())
    }

    fn merge_pull_request(
        &self,
        repo: &RemoteRepo,
        number: u64,
        method: MergeMethod,
        head_sha: &str,
    ) -> Result<(), ForgeError> {
        self.send(
            Method::Put,
            &format!("{}/pulls/{number}/merge", Self::repo_path(repo)),
            Some(json!({ "merge_method": method.as_param(), "sha": head_sha })),
        )?;
        Ok(())
    }

    fn set_pull_open(&self, repo: &RemoteRepo, number: u64, open: bool) -> Result<(), ForgeError> {
        self.send(
            Method::Patch,
            &format!("{}/pulls/{number}", Self::repo_path(repo)),
            Some(json!({ "state": if open { "open" } else { "closed" } })),
        )?;
        Ok(())
    }

    fn set_issue_open(
        &self,
        repo: &RemoteRepo,
        number: u64,
        open: bool,
        reason: CloseReason,
    ) -> Result<(), ForgeError> {
        let body = if open {
            json!({ "state": "open" })
        } else {
            let reason = match reason {
                CloseReason::Completed => "completed",
                CloseReason::NotPlanned => "not_planned",
            };
            json!({ "state": "closed", "state_reason": reason })
        };
        self.send(
            Method::Patch,
            &format!("{}/issues/{number}", Self::repo_path(repo)),
            Some(body),
        )?;
        Ok(())
    }

    fn create_issue(
        &self,
        repo: &RemoteRepo,
        title: &str,
        body: &str,
    ) -> Result<Issue, ForgeError> {
        let issue: wire::WireIssue = self.send_as(
            Method::Post,
            &format!("{}/issues", Self::repo_path(repo)),
            json!({ "title": title, "body": body }),
        )?;
        Ok(issue.into())
    }

    fn create_pull_request(
        &self,
        repo: &RemoteRepo,
        new: &NewPullRequest,
    ) -> Result<PullRequest, ForgeError> {
        let pull: wire::WirePull = self.send_as(
            Method::Post,
            &format!("{}/pulls", Self::repo_path(repo)),
            json!({
                "title": new.title,
                "body": new.body,
                "head": new.head,
                "base": new.base,
                "draft": new.draft,
            }),
        )?;
        Ok(pull.into())
    }

    fn rerun(&self, repo: &RemoteRepo, run: u64, failed_only: bool) -> Result<(), ForgeError> {
        let action = if failed_only {
            "rerun-failed-jobs"
        } else {
            "rerun"
        };
        self.send(
            Method::Post,
            &format!("{}/actions/runs/{run}/{action}", Self::repo_path(repo)),
            None,
        )?;
        Ok(())
    }

    fn rerun_job(&self, repo: &RemoteRepo, job: u64) -> Result<(), ForgeError> {
        self.send(
            Method::Post,
            &format!("{}/actions/jobs/{job}/rerun", Self::repo_path(repo)),
            None,
        )?;
        Ok(())
    }

    fn cancel_run(&self, repo: &RemoteRepo, run: u64) -> Result<(), ForgeError> {
        self.send(
            Method::Post,
            &format!("{}/actions/runs/{run}/cancel", Self::repo_path(repo)),
            None,
        )?;
        Ok(())
    }

    fn download_artifact(&self, repo: &RemoteRepo, artifact: u64) -> Result<Vec<u8>, ForgeError> {
        self.get_bytes(
            &format!("{}/actions/artifacts/{artifact}/zip", Self::repo_path(repo)),
            &[],
            "application/vnd.github+json",
            2 * 1024 * 1024 * 1024,
        )
    }

    fn workflow_runs(
        &self,
        repo: &RemoteRepo,
        branch: Option<&str>,
        etag: Option<&str>,
    ) -> Result<Fetched<Vec<WorkflowRun>>, ForgeError> {
        let mut query = vec![("per_page", "30".to_owned())];
        if let Some(branch) = branch {
            query.push(("branch", branch.to_owned()));
        }
        let answer: Answer<wire::Runs> = self.get(
            &format!("{}/actions/runs", Self::repo_path(repo)),
            &query,
            etag,
        )?;
        Ok(match answer {
            Answer::Fresh(runs, etag) => Fetched::Fresh {
                value: runs
                    .workflow_runs
                    .into_iter()
                    .map(WorkflowRun::from)
                    .collect(),
                etag,
            },
            Answer::NotModified => Fetched::NotModified,
        })
    }

    fn checks(&self, repo: &RemoteRepo, sha: &str) -> Result<CheckSummary, ForgeError> {
        let base = Self::repo_path(repo);
        // The two reads are independent: ask together instead of waiting
        // for the check runs before asking for the commit statuses.
        let (runs, combined) = std::thread::scope(|scope| {
            let runs = scope.spawn(|| {
                self.get_all_in(
                    &format!("{base}/commits/{sha}/check-runs"),
                    |page: wire::CheckRuns| page.check_runs,
                )
            });
            let combined = scope.spawn(|| {
                self.get_fresh::<wire::CombinedStatus>(
                    &format!("{base}/commits/{sha}/status"),
                    &[("per_page", PAGE.to_string())],
                )
            });
            let failed = |message: &str| ForgeError::Decode(message.to_owned());
            (
                runs.join()
                    .unwrap_or_else(|_| Err(failed("reading the check runs failed"))),
                combined
                    .join()
                    .unwrap_or_else(|_| Err(failed("reading the commit status failed"))),
            )
        });
        let runs = runs?;
        let combined = combined?;
        let mut summary = CheckSummary::default();
        for run in runs {
            match wire::run_status(run.status.as_deref()) {
                forge::RunStatus::Completed => {
                    match wire::run_conclusion(run.conclusion.as_deref()) {
                        Some(forge::RunConclusion::Success) => summary.passed += 1,
                        Some(forge::RunConclusion::Neutral | forge::RunConclusion::Skipped) => {
                            summary.skipped += 1
                        }
                        _ => summary.failed += 1,
                    }
                }
                _ => summary.pending += 1,
            }
        }
        // Commit statuses (older CI, other services) count beside check runs.
        for status in combined.statuses {
            match status.state.as_str() {
                "success" => summary.passed += 1,
                "pending" => summary.pending += 1,
                _ => summary.failed += 1,
            }
        }
        Ok(summary)
    }

    fn notifications(
        &self,
        all: bool,
        etag: Option<&str>,
    ) -> Result<Fetched<Vec<Notification>>, ForgeError> {
        let answer: Answer<Vec<wire::WireNotification>> = self.get(
            "/notifications",
            &[("all", all.to_string()), ("per_page", PAGE.to_string())],
            etag,
        )?;
        Ok(fetched(answer))
    }

    fn mark_read(&self, thread: &str) -> Result<(), ForgeError> {
        self.send(
            Method::Patch,
            &format!("/notifications/threads/{thread}"),
            None,
        )?;
        Ok(())
    }

    fn add_review_comment(
        &self,
        repo: &RemoteRepo,
        number: u64,
        new: &NewReviewComment,
    ) -> Result<ReviewComment, ForgeError> {
        let mut body = json!({
            "body": new.body,
            "commit_id": new.commit,
            "path": new.path,
            "line": new.line,
            "side": new.side,
        });
        if let Some(start) = new.start_line.filter(|start| *start < new.line) {
            body["start_line"] = json!(start);
            body["start_side"] = json!(new.side);
        }
        let comment: wire::WireReviewComment = self.send_as(
            Method::Post,
            &format!("{}/pulls/{number}/comments", Self::repo_path(repo)),
            body,
        )?;
        Ok(comment.into())
    }

    fn reply_review_comment(
        &self,
        repo: &RemoteRepo,
        number: u64,
        comment: u64,
        body: &str,
    ) -> Result<ReviewComment, ForgeError> {
        let reply: wire::WireReviewComment = self.send_as(
            Method::Post,
            &format!(
                "{}/pulls/{number}/comments/{comment}/replies",
                Self::repo_path(repo)
            ),
            json!({ "body": body }),
        )?;
        Ok(reply.into())
    }

    fn review_threads(
        &self,
        repo: &RemoteRepo,
        number: u64,
    ) -> Result<Vec<ReviewThread>, ForgeError> {
        const QUERY: &str = "query($owner:String!,$name:String!,$number:Int!,$after:String){\
            repository(owner:$owner,name:$name){pullRequest(number:$number){\
            reviewThreads(first:100,after:$after){pageInfo{hasNextPage endCursor}\
            nodes{id isResolved comments(first:100){nodes{databaseId}}}}}}}";
        let mut threads = Vec::new();
        let mut after = serde_json::Value::Null;
        for _ in 0..MAX_PAGES {
            let data = self.graphql_read(
                QUERY,
                &json!({
                    "owner": repo.owner, "name": repo.name, "number": number, "after": after,
                }),
            )?;
            let Some(page) = data.pointer("/repository/pullRequest/reviewThreads") else {
                break;
            };
            let nodes = page.get("nodes").and_then(|nodes| nodes.as_array());
            threads.extend(nodes.into_iter().flatten().filter_map(review_thread));
            let more = page.pointer("/pageInfo/hasNextPage") == Some(&json!(true));
            match page.pointer("/pageInfo/endCursor") {
                Some(cursor) if more => after = cursor.clone(),
                _ => break,
            }
        }
        Ok(threads)
    }

    fn set_thread_resolved(&self, thread: &str, resolved: bool) -> Result<(), ForgeError> {
        let mutation = if resolved {
            "mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){thread{id}}}"
        } else {
            "mutation($id:ID!){unresolveReviewThread(input:{threadId:$id}){thread{id}}}"
        };
        self.graphql(mutation, json!({ "id": thread }))?;
        Ok(())
    }

    fn edit_comment(
        &self,
        repo: &RemoteRepo,
        kind: CommentKind,
        id: u64,
        body: &str,
    ) -> Result<(), ForgeError> {
        self.send(
            Method::Patch,
            &Self::comment_path(repo, kind, id),
            Some(json!({ "body": body })),
        )?;
        Ok(())
    }

    fn delete_comment(
        &self,
        repo: &RemoteRepo,
        kind: CommentKind,
        id: u64,
    ) -> Result<(), ForgeError> {
        self.send(Method::Delete, &Self::comment_path(repo, kind, id), None)?;
        Ok(())
    }

    fn react(
        &self,
        repo: &RemoteRepo,
        kind: CommentKind,
        id: u64,
        reaction: Reaction,
    ) -> Result<(), ForgeError> {
        self.send(
            Method::Post,
            &format!("{}/reactions", Self::comment_path(repo, kind, id)),
            Some(json!({ "content": reaction.as_param() })),
        )?;
        Ok(())
    }

    fn file_bytes(
        &self,
        repo: &RemoteRepo,
        path: &str,
        branch: Option<&str>,
    ) -> Result<Vec<u8>, ForgeError> {
        let query: Vec<(&str, String)> = branch
            .map(|branch| vec![("ref", branch.to_owned())])
            .unwrap_or_default();
        self.get_bytes(
            &format!("{}/contents/{}", Self::repo_path(repo), encode_path(path)),
            &query,
            "application/vnd.github.raw+json",
            16 * 1024 * 1024,
        )
    }

    fn image_bytes(&self, url: &str) -> Result<Vec<u8>, ForgeError> {
        let host = image_url_host(url)
            .ok_or_else(|| ForgeError::Forbidden("this picture isn't on GitHub".to_owned()))?;
        if !self.image_host_allowed(host) {
            return Err(ForgeError::Forbidden(
                "this picture isn't on GitHub".to_owned(),
            ));
        }
        self.get_url_bytes(url, "*/*", 16 * 1024 * 1024)
    }

    fn file_text(
        &self,
        repo: &RemoteRepo,
        path: &str,
        branch: &str,
    ) -> Result<(String, String), ForgeError> {
        let contents: wire::Contents = self.get_fresh(
            &format!("{}/contents/{}", Self::repo_path(repo), encode_path(path)),
            &[("ref", branch.to_owned())],
        )?;
        if contents.encoding != "base64" {
            return Err(ForgeError::Decode(format!(
                "the file came as {:?}; it may be too big",
                contents.encoding
            )));
        }
        let packed: String = contents.content.split_whitespace().collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(packed)
            .map_err(|error| ForgeError::Decode(error.to_string()))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| ForgeError::Decode("the file isn't UTF-8 text".to_owned()))?;
        Ok((text, contents.sha))
    }

    fn commit_file(
        &self,
        repo: &RemoteRepo,
        path: &str,
        branch: &str,
        sha: &str,
        text: &str,
        message: &str,
    ) -> Result<(), ForgeError> {
        self.send(
            Method::Put,
            &format!("{}/contents/{}", Self::repo_path(repo), encode_path(path)),
            Some(json!({
                "message": message,
                "content": base64::engine::general_purpose::STANDARD.encode(text),
                "sha": sha,
                "branch": branch,
            })),
        )?;
        Ok(())
    }

    fn edit_issue(
        &self,
        repo: &RemoteRepo,
        number: u64,
        edit: &IssueEdit,
    ) -> Result<(), ForgeError> {
        let mut body = json!({});
        if let Some(title) = &edit.title {
            body["title"] = json!(title);
        }
        if let Some(text) = &edit.body {
            body["body"] = json!(text);
        }
        if let Some(labels) = &edit.labels {
            body["labels"] = json!(labels);
        }
        if let Some(assignees) = &edit.assignees {
            body["assignees"] = json!(assignees);
        }
        if let Some(milestone) = edit.milestone {
            body["milestone"] = json!(milestone);
        }
        self.send(
            Method::Patch,
            &format!("{}/issues/{number}", Self::repo_path(repo)),
            Some(body),
        )?;
        Ok(())
    }

    fn labels(&self, repo: &RemoteRepo) -> Result<Vec<Label>, ForgeError> {
        let rows: Vec<wire::WireLabel> =
            self.get_all(&format!("{}/labels", Self::repo_path(repo)))?;
        Ok(wire::labels(rows))
    }

    fn assignable(&self, repo: &RemoteRepo) -> Result<Vec<String>, ForgeError> {
        let rows: Vec<wire::Login> =
            self.get_all(&format!("{}/assignees", Self::repo_path(repo)))?;
        Ok(rows.into_iter().map(|user| user.login).collect())
    }

    fn milestones(&self, repo: &RemoteRepo) -> Result<Vec<Milestone>, ForgeError> {
        let rows: Vec<wire::WireMilestone> =
            self.get_all(&format!("{}/milestones", Self::repo_path(repo)))?;
        Ok(rows
            .into_iter()
            .map(|milestone| Milestone {
                number: milestone.number,
                title: milestone.title,
            })
            .collect())
    }

    fn set_reviewers(
        &self,
        repo: &RemoteRepo,
        number: u64,
        add: &[String],
        remove: &[String],
    ) -> Result<(), ForgeError> {
        let path = format!(
            "{}/pulls/{number}/requested_reviewers",
            Self::repo_path(repo)
        );
        if !add.is_empty() {
            self.send(Method::Post, &path, Some(json!({ "reviewers": add })))?;
        }
        if !remove.is_empty() {
            self.send(Method::Delete, &path, Some(json!({ "reviewers": remove })))?;
        }
        Ok(())
    }

    fn set_draft(&self, repo: &RemoteRepo, number: u64, draft: bool) -> Result<(), ForgeError> {
        let id = self.pull_node(repo, number)?;
        let mutation = if draft {
            "mutation($id:ID!){convertPullRequestToDraft(input:{pullRequestId:$id}){pullRequest{id}}}"
        } else {
            "mutation($id:ID!){markPullRequestReadyForReview(input:{pullRequestId:$id}){pullRequest{id}}}"
        };
        self.graphql(mutation, json!({ "id": id }))?;
        Ok(())
    }

    fn update_branch(
        &self,
        repo: &RemoteRepo,
        number: u64,
        head_sha: &str,
    ) -> Result<(), ForgeError> {
        self.send(
            Method::Put,
            &format!("{}/pulls/{number}/update-branch", Self::repo_path(repo)),
            Some(json!({ "expected_head_sha": head_sha })),
        )?;
        Ok(())
    }

    fn delete_branch(&self, repo: &RemoteRepo, branch: &str) -> Result<(), ForgeError> {
        self.send(
            Method::Delete,
            &format!(
                "{}/git/refs/heads/{}",
                Self::repo_path(repo),
                encode_path(branch)
            ),
            None,
        )?;
        Ok(())
    }

    fn branch_exists(&self, repo: &RemoteRepo, branch: &str) -> Result<bool, ForgeError> {
        match self.get_fresh::<serde_json::Value>(
            &format!("{}/branches/{}", Self::repo_path(repo), encode_path(branch)),
            &[],
        ) {
            Ok(_) => Ok(true),
            Err(ForgeError::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn workflows(&self, repo: &RemoteRepo) -> Result<Vec<Workflow>, ForgeError> {
        let workflows = self.get_all_in(
            &format!("{}/actions/workflows", Self::repo_path(repo)),
            |page: wire::Workflows| page.workflows,
        )?;
        Ok(workflows.into_iter().map(Workflow::from).collect())
    }

    fn workflow_inputs(
        &self,
        repo: &RemoteRepo,
        workflow: &Workflow,
        branch: &str,
    ) -> Result<Option<Vec<WorkflowInput>>, ForgeError> {
        let (text, _) = self.file_text(repo, &workflow.path, branch)?;
        Ok(crate::workflow_file::dispatch_inputs(&text))
    }

    fn dispatch_workflow(
        &self,
        repo: &RemoteRepo,
        workflow: u64,
        branch: &str,
        inputs: &[(String, String)],
    ) -> Result<(), ForgeError> {
        let inputs: serde_json::Map<String, serde_json::Value> = inputs
            .iter()
            .map(|(name, value)| (name.clone(), json!(value)))
            .collect();
        self.send(
            Method::Post,
            &format!(
                "{}/actions/workflows/{workflow}/dispatches",
                Self::repo_path(repo)
            ),
            Some(json!({ "ref": branch, "inputs": inputs })),
        )?;
        Ok(())
    }
}

impl GitHub {
    /// Whether `host` is one of GitHub's own hosts that may hold a picture
    /// linked from a repository, comment or review.
    fn image_host_allowed(&self, host: &str) -> bool {
        if host.eq_ignore_ascii_case(&self.host) {
            return true;
        }
        self.host.eq_ignore_ascii_case("github.com")
            && matches!(
                host.to_ascii_lowercase().as_str(),
                "github.com"
                    | "www.github.com"
                    | "raw.githubusercontent.com"
                    | "user-images.githubusercontent.com"
                    | "private-user-images.githubusercontent.com"
            )
    }
}

/// The host of an `https://` URL, without a port.
fn image_url_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some(authority.split(':').next().unwrap_or(authority))
}

/// A diff-line thread from its GraphQL node.
fn review_thread(node: &serde_json::Value) -> Option<ReviewThread> {
    let comments = node
        .pointer("/comments/nodes")
        .and_then(|nodes| nodes.as_array());
    Some(ReviewThread {
        id: node.get("id")?.as_str()?.to_owned(),
        resolved: node.get("isResolved") == Some(&json!(true)),
        comments: comments
            .into_iter()
            .flatten()
            .filter_map(|node| node.get("databaseId")?.as_u64())
            .collect(),
    })
}
