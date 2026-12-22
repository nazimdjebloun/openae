//! CI runs, jobs, checks and artifacts as GitHub sends them.

use forge::{
    Annotation, AnnotationLevel, Artifact, Job, JobStep, RunConclusion, RunStatus, Workflow,
    WorkflowRun,
};
use serde::Deserialize;

use super::{User, time};

/// The workflows list.
#[derive(Deserialize)]
pub(crate) struct Workflows {
    #[serde(default)]
    pub(crate) workflows: Vec<WireWorkflow>,
}

#[derive(Deserialize)]
pub(crate) struct WireWorkflow {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    state: String,
}

impl From<WireWorkflow> for Workflow {
    fn from(workflow: WireWorkflow) -> Self {
        Self {
            id: workflow.id,
            name: workflow.name,
            path: workflow.path,
            active: workflow.state == "active",
        }
    }
}
#[derive(Deserialize)]
pub(crate) struct Runs {
    pub(crate) workflow_runs: Vec<WireRun>,
}

#[derive(Deserialize)]
pub(crate) struct WireRun {
    id: u64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    display_title: Option<String>,
    #[serde(default)]
    run_number: u64,
    #[serde(default)]
    head_branch: Option<String>,
    head_sha: String,
    #[serde(default)]
    event: String,
    #[serde(default)]
    actor: Option<User>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    run_started_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    html_url: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    run_attempt: Option<u64>,
    #[serde(default)]
    head_commit: Option<HeadCommit>,
    #[serde(default)]
    pull_requests: Vec<RunPull>,
}

#[derive(Deserialize)]
pub(crate) struct HeadCommit {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RunPull {
    number: u64,
}

pub(crate) fn run_status(status: Option<&str>) -> RunStatus {
    match status {
        Some("queued" | "requested" | "pending") => RunStatus::Queued,
        Some("waiting" | "action_required") => RunStatus::Waiting,
        Some("in_progress") => RunStatus::InProgress,
        Some("completed") => RunStatus::Completed,
        _ => RunStatus::Unknown,
    }
}

pub(crate) fn run_conclusion(conclusion: Option<&str>) -> Option<RunConclusion> {
    Some(match conclusion? {
        "success" => RunConclusion::Success,
        "failure" | "startup_failure" => RunConclusion::Failure,
        "cancelled" => RunConclusion::Cancelled,
        "timed_out" => RunConclusion::TimedOut,
        "action_required" => RunConclusion::ActionRequired,
        "neutral" => RunConclusion::Neutral,
        "skipped" => RunConclusion::Skipped,
        _ => RunConclusion::Other,
    })
}

impl From<WireRun> for WorkflowRun {
    fn from(run: WireRun) -> Self {
        let name = run.name.unwrap_or_else(|| "Workflow".to_owned());
        Self {
            id: run.id,
            title: run
                .display_title
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| name.clone()),
            name,
            number: run.run_number,
            branch: run.head_branch,
            sha: run.head_sha,
            event: run.event,
            actor: run.actor.map(|actor| actor.login),
            status: run_status(run.status.as_deref()),
            conclusion: run_conclusion(run.conclusion.as_deref()),
            started_at: time(&run.run_started_at),
            updated_at: time(&run.updated_at),
            url: run.html_url,
            // `.github/workflows/ci.yml@refs/heads/main` for reusable
            // workflows: the file is before the `@`.
            workflow_path: run
                .path
                .map(|path| path.split('@').next().unwrap_or_default().to_owned())
                .filter(|path| !path.is_empty()),
            attempt: run.run_attempt.unwrap_or(1),
            commit_message: run.head_commit.and_then(|commit| commit.message),
            pulls: run
                .pull_requests
                .into_iter()
                .map(|pull| pull.number)
                .collect(),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct CheckRuns {
    pub(crate) check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
pub(crate) struct CheckRun {
    #[serde(default)]
    pub(crate) id: u64,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) status: Option<String>,
    #[serde(default)]
    pub(crate) conclusion: Option<String>,
    #[serde(default)]
    pub(crate) started_at: Option<String>,
    #[serde(default)]
    pub(crate) completed_at: Option<String>,
    #[serde(default)]
    pub(crate) html_url: Option<String>,
    #[serde(default)]
    pub(crate) details_url: Option<String>,
    #[serde(default)]
    pub(crate) app: Option<App>,
}

#[derive(Deserialize)]
pub(crate) struct App {
    #[serde(default)]
    pub(crate) name: Option<String>,
}

impl From<CheckRun> for forge::CheckRun {
    fn from(run: CheckRun) -> Self {
        Self {
            id: run.id,
            name: run.name,
            status: run_status(run.status.as_deref()),
            conclusion: run_conclusion(run.conclusion.as_deref()),
            started_at: time(&run.started_at),
            completed_at: time(&run.completed_at),
            url: run.html_url,
            details_url: run.details_url,
            app: run.app.and_then(|app| app.name),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct CombinedStatus {
    #[serde(default)]
    pub(crate) statuses: Vec<CommitStatus>,
}

#[derive(Deserialize)]
pub(crate) struct CommitStatus {
    pub(crate) state: String,
}
#[derive(Deserialize)]
pub(crate) struct Jobs {
    pub(crate) jobs: Vec<WireJob>,
}

#[derive(Deserialize)]
pub(crate) struct WireStep {
    #[serde(default)]
    number: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct WireJob {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    steps: Option<Vec<WireStep>>,
    #[serde(default)]
    runner_name: Option<String>,
}

impl From<WireJob> for Job {
    fn from(job: WireJob) -> Self {
        Self {
            id: job.id,
            name: job.name,
            status: run_status(job.status.as_deref()),
            conclusion: run_conclusion(job.conclusion.as_deref()),
            started_at: time(&job.started_at),
            completed_at: time(&job.completed_at),
            url: job.html_url,
            steps: job
                .steps
                .unwrap_or_default()
                .into_iter()
                .map(|step| JobStep {
                    number: step.number,
                    name: step.name,
                    status: run_status(step.status.as_deref()),
                    conclusion: run_conclusion(step.conclusion.as_deref()),
                    started_at: time(&step.started_at),
                    completed_at: time(&step.completed_at),
                })
                .collect(),
            runner: job.runner_name.filter(|runner| !runner.is_empty()),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct WireAnnotation {
    #[serde(default)]
    path: String,
    #[serde(default)]
    start_line: u32,
    #[serde(default)]
    end_line: u32,
    #[serde(default)]
    annotation_level: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    message: String,
}

impl From<WireAnnotation> for Annotation {
    fn from(annotation: WireAnnotation) -> Self {
        Self {
            path: annotation.path,
            start_line: annotation.start_line,
            end_line: annotation.end_line.max(annotation.start_line),
            level: match annotation.annotation_level.as_deref() {
                Some("failure") => AnnotationLevel::Failure,
                Some("warning") => AnnotationLevel::Warning,
                _ => AnnotationLevel::Notice,
            },
            title: annotation.title.filter(|title| !title.trim().is_empty()),
            message: annotation.message,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Artifacts {
    pub(crate) artifacts: Vec<WireArtifact>,
}

#[derive(Deserialize)]
pub(crate) struct WireArtifact {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    size_in_bytes: u64,
    #[serde(default)]
    expired: bool,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    expires_at: Option<String>,
}

impl From<WireArtifact> for Artifact {
    fn from(artifact: WireArtifact) -> Self {
        Self {
            id: artifact.id,
            name: artifact.name,
            size: artifact.size_in_bytes,
            expired: artifact.expired,
            created_at: time(&artifact.created_at),
            expires_at: time(&artifact.expires_at),
        }
    }
}
