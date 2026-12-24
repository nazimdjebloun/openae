//! The tools for the project's repo on GitHub: reading a pull request, an
//! issue or CI, answering a review, and showing any of them in a tab.
//!
//! They use the user's sign-in, so they stay with the repo the project has
//! on GitHub, and an agent without one of its own (`gh`) can read it too.
//! Reading asks nobody. What others would see under the user's name, a
//! comment or a new CI run, is asked with the exact words, unless the chat's
//! mode allows everything. An agent opens a pull request from its own shell;
//! the form here is for a user who wants to look it over first. There is no
//! tool to merge, close or delete anything.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent::{Consent, ToolAnswer, ToolContent, ToolSpec};
use forge::{
    CheckState, Forge, ForgeError, Invalidation, ListState, PrState, RemoteRepo, RepoKey, WebItem,
    WebLink, parse_remote,
};
use gpui_kit::prelude::*;
use gpui_kit::{AsyncApp, Global, Task};
use serde_json::{Value, json};
use smol::channel::Sender;

use super::Caller;
use super::tabs::{self, Opening, Placing, PullDraft, Target, placed_input};
use super::terminals::{text, visible};
use crate::chat::store::{ChatEvent, ChatStore};
use crate::github::account::{Connection, GitHubAccount};
use report::{Checks, Pull};

mod report;

pub(super) use report::CONTENT;

/// How often `ci_wait` looks.
const LOOK_EVERY: Duration = Duration::from_secs(15);
/// How long CI gets to start after a push before there is said to be none.
const STARTS_WITHIN: Duration = Duration::from_secs(60);
/// How many seconds `ci_wait` waits unless told, and at most.
const WAIT: u64 = 300;
const MOST_WAIT: u64 = 600;

const CHANGED_REPO: &str = "The user turned to another repository since they were asked, so \
     nothing was sent. Ask them which one they mean.";

/// Asks the project's window which repo it shows.
#[derive(Debug, Clone)]
pub(crate) struct RepoAsk {
    /// The openAE conversation that asks.
    pub(crate) conversation: String,
    reply: Sender<ShownRepo>,
}

impl RepoAsk {
    pub(crate) fn answer(&self, repo: ShownRepo) {
        let _ = self.reply.try_send(repo);
    }
}

/// The repo a window shows.
#[derive(Debug, Clone)]
pub(crate) struct ShownRepo {
    /// Its folder, or the project's when that is in no repo.
    pub(crate) folder: PathBuf,
    /// Where it is on GitHub.
    pub(crate) remote: Option<RemoteRepo>,
}

/// The repo each call was about when the user was asked: they can turn to
/// another before they answer.
#[derive(Default)]
struct Asked(HashMap<(String, String, String), RemoteRepo>);

impl Global for Asked {}

/// Where to read, and with what.
#[derive(Clone)]
struct Site {
    forge: Arc<dyn Forge>,
    repo: RemoteRepo,
    folder: PathBuf,
}

pub(super) fn specs() -> Vec<ToolSpec> {
    let pull = json!({
        "type": "integer",
        "description": "The pull request's number. Leave out for the current branch's."
    });
    let run = json!({
        "type": "integer",
        "description": "A CI run's id, from ci_read or its address, instead of a pull request."
    });
    vec![
        ToolSpec {
            name: "github_list",
            title: "List on GitHub",
            description: "Lists the pull requests, issues or CI runs of the project's repository \
                on GitHub, newest first.",
            input: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["pull", "issue", "run"] },
                    "state": {
                        "type": "string",
                        "enum": ["open", "closed", "all"],
                        "description": "Of pull requests and issues. \"open\" unless given."
                    },
                    "branch": {
                        "type": "string",
                        "description": "Only the CI runs of this branch."
                    }
                },
                "required": ["kind"]
            }),
        },
        ToolSpec {
            name: "pr_read",
            title: "Read a pull request",
            description: "Reads a pull request of the project's repository on GitHub: what it \
                says, its reviews with the threads still open, its comments, its files and \
                whether its checks pass. Use it to look into one yourself; github_open shows it \
                to the user.",
            input: json!({
                "type": "object",
                "properties": {
                    "pull": pull,
                    "diff": {
                        "type": "boolean",
                        "description": "Give what changed in each file too, for one that isn't checked out."
                    }
                }
            }),
        },
        ToolSpec {
            name: "issue_read",
            title: "Read an issue",
            description: "Reads an issue of the project's repository on GitHub, with its comments.",
            input: json!({
                "type": "object",
                "properties": {
                    "issue": { "type": "integer", "description": "The issue's number." }
                },
                "required": ["issue"]
            }),
        },
        ToolSpec {
            name: "ci_read",
            title: "Read CI",
            description: "Says how CI goes, and why it failed: the errors it reported and the \
                part of each failed job's log around them. Without arguments it is about what \
                was last pushed of the current branch.",
            input: json!({
                "type": "object",
                "properties": {
                    "pull": pull,
                    "run": run,
                    "job": {
                        "type": "string",
                        "description": "A job's name, for the end of its whole log."
                    }
                }
            }),
        },
        ToolSpec {
            name: "ci_wait",
            title: "Wait for CI",
            description: "Waits until CI is done, then says how it went as ci_read does. Use it \
                after a push instead of asking again and again.",
            input: json!({
                "type": "object",
                "properties": {
                    "pull": pull,
                    "run": run,
                    "seconds": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MOST_WAIT,
                        "description": "How long to wait at most. 300 unless given."
                    }
                }
            }),
        },
        ToolSpec {
            name: "ci_rerun",
            title: "Run CI again",
            description: "Runs a finished CI run again, only its failed jobs unless told \
                otherwise. The user is asked first.",
            input: json!({
                "type": "object",
                "properties": {
                    "run": { "type": "integer", "description": "The run's id, from ci_read." },
                    "all": {
                        "type": "boolean",
                        "description": "Run every job again, not only the failed ones."
                    }
                },
                "required": ["run"]
            }),
        },
        ToolSpec {
            name: "pr_reply",
            title: "Answer on a pull request",
            description: "Comments on a pull request under the user's name: in answer to a review \
                comment, whose thread it can also mark as resolved, or on the pull request as a \
                whole. The user is shown the exact text first. Only when they want an answer \
                posted.",
            input: json!({
                "type": "object",
                "properties": {
                    "pull": { "type": "integer", "description": "The pull request's number." },
                    "comment": {
                        "type": "integer",
                        "description": "The review comment to answer, by the id pr_read gives. Leave out to comment on the whole."
                    },
                    "text": { "type": "string", "description": "What to say, in Markdown." },
                    "resolve": {
                        "type": "boolean",
                        "description": "Mark the comment's thread as resolved. \"text\" can be left out then."
                    }
                },
                "required": ["pull"]
            }),
        },
        ToolSpec {
            name: "pr_draft",
            title: "Fill in a pull request",
            description: "Opens the form for a new pull request, filled in, for the user to look \
                over and open. Push the branch first. Only when they ask to look it over before \
                it opens, or when you can't open one yourself. Otherwise a request for a pull \
                request is for you to carry out: push the branch, open it from your own shell, \
                as with `gh pr create`, and link it.",
            input: placed_input(
                json!({
                    "title": { "type": "string" },
                    "body": { "type": "string", "description": "The description, in Markdown." },
                    "branch": {
                        "type": "string",
                        "description": "The branch with the changes. The current one unless given: no need to check it out."
                    },
                    "base": {
                        "type": "string",
                        "description": "The branch to merge into. The repository's default branch unless given."
                    },
                    "draft": { "type": "boolean", "description": "Open it as a draft." }
                }),
                &["title", "body"],
            ),
        },
        ToolSpec {
            name: "github_open",
            title: "Open a GitHub page",
            description: "Shows the user a pull request, an issue or a CI run in a tab beside the \
                chat; without arguments, the pull request of the current branch. Only when the \
                user asks to see or open one. To find something out yourself, use pr_read, \
                ci_read or issue_read and answer in the chat.",
            input: placed_input(
                json!({
                    "pull": { "type": "integer", "description": "A pull request's number." },
                    "issue": { "type": "integer", "description": "An issue's number." },
                    "run": { "type": "integer", "description": "A CI run's id." }
                }),
                &[],
            ),
        },
    ]
}

fn number(arguments: &Value, name: &str) -> Option<u64> {
    let number = arguments.get(name)?;
    number
        .as_u64()
        .or_else(|| number.as_str()?.trim_start_matches('#').parse().ok())
        .filter(|number| *number > 0)
}

fn yes(arguments: &Value, name: &str) -> bool {
    arguments.get(name).and_then(Value::as_bool) == Some(true)
}

/// What `tool` would send in the user's name. `None` for one that sends
/// nothing.
enum Sent {
    Comment {
        pull: u64,
        answers: Option<u64>,
        text: Option<String>,
        resolve: bool,
    },
    Rerun {
        run: u64,
        all: bool,
    },
}

impl Sent {
    fn read(tool: &str, arguments: &Value) -> Result<Option<Self>, String> {
        Ok(match tool {
            "pr_reply" => {
                let answers = number(arguments, "comment");
                let text = text(arguments, "text")
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned);
                let resolve = yes(arguments, "resolve");
                if resolve && answers.is_none() {
                    return Err("Give \"comment\", one of the thread to resolve.".to_owned());
                }
                if text.is_none() && !resolve {
                    return Err("Give \"text\", what to say.".to_owned());
                }
                Some(Self::Comment {
                    pull: number(arguments, "pull").ok_or("Give \"pull\", its number.")?,
                    answers,
                    text,
                    resolve,
                })
            }
            "ci_rerun" => Some(Self::Rerun {
                run: number(arguments, "run").ok_or("Give \"run\", its id from ci_read.")?,
                all: yes(arguments, "all"),
            }),
            _ => None,
        })
    }

    /// What the user is asked.
    fn question(&self, repo: &RemoteRepo) -> Consent {
        let name = repo.full_name();
        let link = |item| {
            WebLink {
                repo: repo.clone(),
                item,
            }
            .url()
        };
        match self {
            Self::Comment {
                pull,
                answers,
                text,
                resolve,
            } => {
                let title = match (text, answers, resolve) {
                    (None, ..) => format!("Mark a review thread on PR #{pull} as resolved?"),
                    (Some(_), Some(_), true) => {
                        format!("Answer a review comment on PR #{pull} and resolve its thread?")
                    }
                    (Some(_), Some(_), false) => {
                        format!("Answer a review comment on PR #{pull}?")
                    }
                    (Some(_), None, _) => format!("Comment on PR #{pull}?"),
                };
                let mut detail: Vec<String> = text
                    .iter()
                    .flat_map(|text| text.lines())
                    .map(visible)
                    .collect();
                detail.push(format!("on {name}, under your name"));
                Consent::Ask { title, detail }
            }
            Self::Rerun { run, all } => Consent::Ask {
                title: if *all {
                    "Run all of this CI run again?".to_owned()
                } else {
                    "Run the failed jobs of this CI run again?".to_owned()
                },
                detail: vec![link(WebItem::Run(*run))],
            },
        }
    }

    /// Sends it. Blocking.
    fn send(&self, site: &Site) -> Result<String, String> {
        let (forge, repo) = (&site.forge, &site.repo);
        match self {
            Self::Comment {
                pull,
                answers,
                text,
                resolve,
            } => {
                let mut done = Vec::new();
                if let Some(text) = text {
                    match answers {
                        Some(comment) => {
                            let first = forge
                                .review_comments(repo, *pull)
                                .map_err(sorry)?
                                .into_iter()
                                .find(|given| given.id == *comment)
                                .ok_or_else(|| no_comment(*comment, *pull))?;
                            // GitHub takes answers to a thread's first only.
                            let first = first.reply_to.unwrap_or(first.id);
                            forge
                                .reply_review_comment(repo, *pull, first, text)
                                .map(|_| ())
                        }
                        None => forge.add_comment(repo, *pull, text).map(|_| ()),
                    }
                    .map_err(sorry)?;
                    done.push("Posted.".to_owned());
                }
                if let (true, Some(comment)) = (*resolve, answers) {
                    let resolved = forge
                        .review_threads(repo, *pull)
                        .map_err(sorry)
                        .and_then(|threads| {
                            threads
                                .into_iter()
                                .find(|thread| thread.comments.contains(comment))
                                .ok_or_else(|| no_comment(*comment, *pull))
                        })
                        .and_then(|thread| {
                            forge.set_thread_resolved(&thread.id, true).map_err(sorry)
                        });
                    done.push(match resolved {
                        Ok(()) => "The thread is marked as resolved.".to_owned(),
                        Err(why) if done.is_empty() => return Err(why),
                        Err(why) => format!("The thread is still open: {why}"),
                    });
                }
                Ok(done.join(" "))
            }
            Self::Rerun { run, all } => {
                forge.rerun(repo, *run, !all).map_err(sorry)?;
                Ok("Started again. ci_wait waits for it.".to_owned())
            }
        }
    }

    /// What it is sent to.
    fn item(&self) -> WebItem {
        match self {
            Self::Comment { pull, .. } => WebItem::Pull(*pull),
            Self::Rerun { run, .. } => WebItem::Run(*run),
        }
    }

    /// What is out of date once it was sent.
    fn stale(&self, repo: &RemoteRepo) -> Invalidation {
        let key = RepoKey {
            host: repo.host.clone(),
            full_name: repo.full_name(),
            id: None,
        };
        match self {
            Self::Comment { pull, .. } => Invalidation::PullRequest(key, *pull),
            Self::Rerun { .. } => Invalidation::Runs(key),
        }
    }
}

fn no_comment(comment: u64, pull: u64) -> String {
    format!("PR #{pull} has no review comment {comment}. pr_read gives their ids.")
}

/// Whether the user has to agree first, and to what exactly. Which repo it
/// would go to is the window's to say, so that takes a moment.
pub(super) fn consent(
    caller: &Caller,
    tool: &str,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<Consent> {
    let sent = match Sent::read(tool, arguments) {
        Ok(Some(sent)) => sent,
        Ok(None) => return Task::ready(Consent::Free),
        Err(why) => return Task::ready(Consent::Refused(why)),
    };
    let site = site(caller, cx);
    let call = called(caller, tool, arguments);
    cx.spawn(async move |_, cx| match site.await {
        Ok(site) => {
            let question = sent.question(&site.repo);
            cx.update(|cx| {
                let asked = cx.default_global::<Asked>();
                asked.0.insert(call, site.repo);
            });
            question
        }
        Err(why) => Consent::Refused(why),
    })
}

fn called(caller: &Caller, tool: &str, arguments: &Value) -> (String, String, String) {
    (
        caller.conversation.clone(),
        tool.to_owned(),
        arguments.to_string(),
    )
}

/// Does what was asked.
pub(super) fn call(
    caller: &Caller,
    tool: &str,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let sent = match Sent::read(tool, arguments) {
        Ok(sent) => sent,
        Err(why) => return Task::ready(ToolAnswer::failed(why)),
    };
    let asked = sent.is_some().then(|| {
        cx.default_global::<Asked>()
            .0
            .remove(&called(caller, tool, arguments))
    });
    let site = site(caller, cx);
    let (conversation, tool, arguments) = (
        caller.conversation.clone(),
        tool.to_owned(),
        arguments.clone(),
    );
    cx.spawn(async move |this, cx| {
        let site = match site.await {
            Ok(site) => site,
            Err(why) => return ToolAnswer::failed(why),
        };
        if let Some(sent) = sent {
            if asked.flatten().is_some_and(|asked| asked != site.repo) {
                return ToolAnswer::failed(CHANGED_REPO);
            }
            let stale = sent.stale(&site.repo);
            let done = smol::unblock(move || {
                let done = sent.send(&site)?;
                Ok(headed(&site.repo, sent.item(), &done))
            })
            .await;
            if done.is_ok() {
                cx.update(|cx| {
                    let account = GitHubAccount::global(cx);
                    account.update(cx, |account, cx| account.invalidate(stale, cx));
                });
            }
            return said(done);
        }
        if tool == "ci_wait" {
            return said(wait(site, &arguments, cx).await);
        }
        if tool != "github_open" && tool != "pr_draft" {
            return said(smol::unblock(move || read(&site, &tool, &arguments)).await);
        }
        let repo = site.repo.clone();
        let look = smol::unblock(move || {
            Ok::<_, String>(Opening {
                to: Placing::read(&arguments)?,
                target: target(&site, &tool, &arguments)?,
            })
        });
        let opening = match look.await {
            Ok(opening) => opening,
            Err(why) => return ToolAnswer::failed(why),
        };
        let item = match opening.target {
            Target::Pull(number) => Some(WebItem::Pull(number)),
            Target::Issue(number) => Some(WebItem::Issue(number)),
            Target::Run(id) => Some(WebItem::Run(id)),
            _ => None,
        };
        let opened = this.update(cx, |_, cx| tabs::open(&conversation, opening, cx));
        let mut answer = match opened {
            Ok(opened) => opened.await,
            Err(_) => return ToolAnswer::failed(super::GONE),
        };
        // The row in the chat leads there again, and so can the agent.
        if let (Some(item), Some(ToolContent::Text(text))) = (item, answer.content.first_mut()) {
            *text = headed(&repo, item, text);
        }
        answer
    })
}

/// What a call gave, under the address of what it was about: the row in the
/// chat leads there, and only keeps how it starts.
fn headed(repo: &RemoteRepo, item: WebItem, words: &str) -> String {
    let link = WebLink {
        repo: repo.clone(),
        item,
    };
    format!("{}\n{words}", link.url())
}

fn said(done: Result<String, String>) -> ToolAnswer {
    match done {
        Ok(words) => ToolAnswer::text(words),
        Err(why) => ToolAnswer::failed(why),
    }
}

fn sorry(error: ForgeError) -> String {
    let words = error.to_string();
    let mut letters = words.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), letters.as_str())
}

/// The repo the project's window shows, on GitHub, and the client to read it
/// with. When no window shows the project, it is the project folder's own.
fn site(caller: &Caller, cx: &mut Context<ChatStore>) -> Task<Result<Site, String>> {
    let account = GitHubAccount::global(cx);
    let account = account.read(cx);
    let Some(forge) = account.forge() else {
        return Task::ready(Err(match account.connection() {
            Connection::Loading | Connection::Validating => {
                "openAE is still connecting to GitHub. Try again in a moment.".to_owned()
            }
            Connection::Offline { note } => format!("GitHub can't be reached: {note}"),
            _ => "The user isn't signed in to GitHub in openAE. They can, in the GitHub panel. \
                  Meanwhile use your own means, such as gh, if you have them."
                .to_owned(),
        }));
    };
    let host = account.host().to_owned();
    let (reply, shown) = smol::channel::bounded(1);
    cx.emit(ChatEvent::RepoAsked(RepoAsk {
        conversation: caller.conversation.clone(),
        reply,
    }));
    let root = caller.root.clone();
    cx.background_executor().spawn(async move {
        let shown = shown.recv().await.ok();
        let (folder, remote) = match shown {
            Some(shown) => (shown.folder, shown.remote),
            None => {
                let folder = root.clone();
                let remote = smol::unblock(move || remote_of(&root, &host)).await;
                (folder, remote)
            }
        };
        let repo = remote.ok_or("The project's repository has no remote on GitHub.")?;
        Ok(Site {
            forge,
            repo,
            folder,
        })
    })
}

/// The repo on `host` that the one at `folder` belongs to. Blocking.
pub(crate) fn remote_of(folder: &Path, host: &str) -> Option<RemoteRepo> {
    let info = git::open(folder).ok()??;
    let on_host = |remote: &git::Remote| {
        let url = remote.fetch.as_ref()?;
        parse_remote(url.host.as_deref()?, &url.path).filter(|repo| repo.host == host)
    };
    let named = |name: &str| info.remotes.iter().find(|remote| remote.name == name);
    ["upstream", "origin"]
        .into_iter()
        .filter_map(named)
        .chain(&info.remotes)
        .find_map(on_host)
}

/// The branch checked out in the repo. Blocking.
fn branch(site: &Site) -> Result<String, String> {
    let info = git::open(&site.folder).map_err(|error| error.to_string())?;
    info.and_then(|info| info.head.branch().map(str::to_owned))
        .ok_or_else(|| "No branch is checked out. Say which one you mean by its number.".to_owned())
}

/// The pull request a call names, or the current branch's: the one that is
/// open, else the last there was. Blocking.
fn pull(site: &Site, arguments: &Value) -> Result<u64, String> {
    if let Some(number) = number(arguments, "pull") {
        return Ok(number);
    }
    let branch = branch(site)?;
    let pulls = site
        .forge
        .branch_pull_requests(&site.repo, &branch)
        .map_err(sorry)?;
    let open = pulls.iter().find(|pull| pull.state == PrState::Open);
    open.or(pulls.first())
        .map(|pull| pull.number)
        .ok_or_else(|| format!("The branch {} has no pull request.", visible(&branch)))
}

/// Answers a tool that only reads. Blocking.
fn read(site: &Site, tool: &str, arguments: &Value) -> Result<String, String> {
    let (forge, repo) = (&site.forge, &site.repo);
    match tool {
        "github_list" => list(site, arguments),
        "issue_read" => {
            let number = number(arguments, "issue").ok_or("Give \"issue\", its number.")?;
            let issue = forge.issue(repo, number).map_err(sorry)?;
            let comments = forge.comments(repo, number).map_err(sorry)?;
            let words = report::issue(&issue, &comments);
            Ok(headed(repo, WebItem::Issue(number), &words))
        }
        "pr_read" => {
            let number = pull(site, arguments)?;
            let pull = forge.pull_request(repo, number).map_err(sorry)?;
            let checks = forge.check_runs(repo, &pull.head_sha).unwrap_or_default();
            let words = report::pull(&Pull {
                files: forge.pull_request_files(repo, number).map_err(sorry)?,
                reviews: forge.reviews(repo, number).map_err(sorry)?,
                review_comments: forge.review_comments(repo, number).map_err(sorry)?,
                // Older tokens can't read which are resolved: all are given.
                threads: forge.review_threads(repo, number).ok(),
                comments: forge.comments(repo, number).map_err(sorry)?,
                checks,
                with_diff: yes(arguments, "diff"),
                pull,
            });
            Ok(headed(repo, WebItem::Pull(number), &words))
        }
        "ci_read" => {
            let checks = Checks::read(site, &about(site, arguments)?).map_err(sorry)?;
            let words = match text(arguments, "job").filter(|job| !job.trim().is_empty()) {
                Some(job) => checks.whole_log(site, job.trim())?,
                None => checks.report(site),
            };
            Ok(match checks.run() {
                Some(run) => headed(repo, WebItem::Run(run), &words),
                None => words,
            })
        }
        _ => Err(format!("openAE has no tool called {tool}.")),
    }
}

/// Which CI a call is about.
enum About {
    Run(u64),
    Commit(String),
}

/// Blocking.
fn about(site: &Site, arguments: &Value) -> Result<About, String> {
    if let Some(run) = number(arguments, "run") {
        return Ok(About::Run(run));
    }
    if number(arguments, "pull").is_some() {
        let number = pull(site, arguments)?;
        let pull = site.forge.pull_request(&site.repo, number);
        return pull.map(|pull| About::Commit(pull.head_sha)).map_err(sorry);
    }
    // What was pushed: CI knows nothing of commits that weren't.
    ["@{upstream}^{commit}", "HEAD^{commit}"]
        .into_iter()
        .find_map(|name| {
            let args = ["rev-parse", "--verify", "--quiet", name];
            git::cli::run_git(&site.folder, &args, None).ok()
        })
        .map(|sha| About::Commit(sha.trim().to_owned()))
        .ok_or_else(|| "The project has no commits yet.".to_owned())
}

async fn wait(site: Site, arguments: &Value, cx: &AsyncApp) -> Result<String, String> {
    let seconds = number(arguments, "seconds")
        .unwrap_or(WAIT)
        .clamp(1, MOST_WAIT);
    let most = Duration::from_secs(seconds);
    let started = Instant::now();
    let about = {
        let (site, arguments) = (site.clone(), arguments.clone());
        Arc::new(smol::unblock(move || about(&site, &arguments)).await?)
    };
    loop {
        let read = {
            let (site, about) = (site.clone(), about.clone());
            smol::unblock(move || Checks::read(&site, &about)).await
        };
        let waited = started.elapsed();
        let note = match &read {
            Ok(checks) => match checks.state() {
                CheckState::Pending if waited >= most => {
                    Some(format!("Not done after {seconds} seconds.\n"))
                }
                CheckState::None if waited < STARTS_WITHIN.min(most) => None,
                CheckState::Pending => None,
                _ => Some(String::new()),
            },
            // Whatever it is may pass before the time is up.
            Err(error) if error.is_transient() && waited < most => None,
            Err(error) => return Err(sorry(error.clone())),
        };
        if let (Some(note), Ok(checks)) = (note, read) {
            let (repo, run) = (site.repo.clone(), checks.run());
            let words = smol::unblock(move || checks.report(&site)).await;
            let words = format!("{note}{words}");
            return Ok(match run {
                Some(run) => headed(&repo, WebItem::Run(run), &words),
                None => words,
            });
        }
        let left = most.saturating_sub(waited);
        cx.background_executor()
            .timer(LOOK_EVERY.min(left).max(Duration::from_secs(1)))
            .await;
    }
}

/// Blocking.
fn list(site: &Site, arguments: &Value) -> Result<String, String> {
    let (forge, repo) = (&site.forge, &site.repo);
    let state = match text(arguments, "state") {
        Some("closed") => ListState::Closed,
        Some("all") => ListState::All,
        _ => ListState::Open,
    };
    let rows = match text(arguments, "kind") {
        Some("issue") => {
            let issues = forge.issues(repo, state, None).map_err(sorry)?;
            report::issues(report::fresh(issues))
        }
        Some("run") => {
            let branch = text(arguments, "branch").filter(|branch| !branch.trim().is_empty());
            let runs = forge.workflow_runs(repo, branch, None).map_err(sorry)?;
            report::runs(report::fresh(runs))
        }
        _ => {
            let pulls = forge.pull_requests(repo, state, None).map_err(sorry)?;
            report::pulls(report::fresh(pulls))
        }
    };
    Ok(report::listed(&repo.full_name(), &rows))
}

/// `name`, once Git knows such a branch here or on a remote. Blocking.
fn known_branch(site: &Site, name: &str) -> Result<String, String> {
    let (local, remote) = (
        format!("refs/heads/{name}"),
        format!("refs/remotes/*/{name}"),
    );
    let known = git::cli::run_git(
        &site.folder,
        &["for-each-ref", "--count=1", &local, &remote],
        None,
    )
    .is_ok_and(|found| !found.trim().is_empty());
    known.then(|| name.to_owned()).ok_or_else(|| {
        format!(
            "There is no branch {}. Push it, or fetch it if it is on GitHub.",
            visible(name)
        )
    })
}

/// What a call wants to be shown. Blocking.
fn target(site: &Site, tool: &str, arguments: &Value) -> Result<Target, String> {
    if tool == "pr_draft" {
        let given = |name: &str| {
            text(arguments, name)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        };
        let head = match given("branch") {
            Some(name) => known_branch(site, name)?,
            None => branch(site)?,
        };
        let base = given("base").map(str::to_owned);
        if base.as_deref() == Some(head.as_str()) {
            return Err(format!(
                "{} can't be merged into itself. Make a branch first.",
                visible(&head)
            ));
        }
        return Ok(Target::NewPull(PullDraft {
            head,
            title: given("title").ok_or("Give \"title\".")?.to_owned(),
            body: given("body").unwrap_or_default().to_owned(),
            base,
            draft: yes(arguments, "draft"),
        }));
    }
    let (forge, repo) = (&site.forge, &site.repo);
    // Looked up first, so a wrong number doesn't leave an empty tab.
    if let Some(issue) = number(arguments, "issue") {
        forge.issue(repo, issue).map_err(sorry)?;
        return Ok(Target::Issue(issue));
    }
    if let Some(run) = number(arguments, "run") {
        forge.workflow_run(repo, run).map_err(sorry)?;
        return Ok(Target::Run(run));
    }
    let named = number(arguments, "pull").is_some();
    let pull = pull(site, arguments)?;
    if named {
        forge.pull_request(repo, pull).map_err(sorry)?;
    }
    Ok(Target::Pull(pull))
}
