//! A store of sample conversations for the design-system tab.
//!
//! The tab shows the real agent sidebar and the real chat, so they need
//! threads in every state and an agent to talk to. [`Rehearsal`] is that
//! agent: it plays a scripted turn for every message. No provider process is
//! started, and everything lives in an in-memory database that goes away
//! with the tab.

use std::collections::HashMap;

use agent::activity::{
    ActivityConfidence, ActivityInfo, ActivityKind, ActivityProgress, ActivityStatus,
    ActivityToolCall,
};
use agent::events::{ModelEfforts, QuestionField};
use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;

use super::*;

/// The thread the tab opens on.
pub const OPENING: &str = "sample-working";

/// The thread of [`ChatStore::sample_switch`].
pub const SWITCHING: &str = "sample-switching";

/// How long the stand-in agent takes over a summary, in tenths of a second.
const WRITING: u32 = 80;

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// How a sample thread's last turn stands, by age in seconds.
enum Turn {
    /// Still going, since then.
    Open(i64),
    /// Over; `true` when its result was already looked at.
    Over(i64, bool),
}

struct Sample {
    id: &'static str,
    title: &'static str,
    kind: HarnessKind,
    turn: Turn,
    /// What happened in the thread, after its first message.
    events: Vec<AgentEvent>,
}

impl ChatStore {
    /// A store of sample threads, for the design-system tab.
    pub fn sample(cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(PathBuf::from("sample-project"));
        let samples = samples();
        for sample in &samples {
            this.add_sample(sample);
        }
        this.read_lists_now();
        for kind in HarnessKind::ALL {
            this.connection_made(kind, Arc::new(Rehearsal::new(kind)), cx);
        }
        for sample in samples {
            let updates = sample
                .events
                .into_iter()
                .map(|event| update(sample.id, event))
                .collect();
            this.apply_batch(updates, sample.kind, cx);
            this.age_sample(sample.id, &sample.turn);
        }
        this.move_samples();
        this.shelve_samples();
        this.draft_sample(cx);
        this.read_lists_now();
        this.start_ticker(cx);
        this
    }

    /// A store of one long thread that already moved from Codex to Claude,
    /// and moves on to OpenCode with the next message.
    pub fn sample_switch(cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(PathBuf::from("sample-project"));
        this.add_sample(&Sample {
            id: SWITCHING,
            title: "Rework the settings page",
            kind: HarnessKind::Codex,
            turn: Turn::Over(HOUR, true),
            events: Vec::new(),
        });
        this.fill_switch()
            .log_err("chat", "write the sample that switches");
        let record = this.db.direct().conversation(SWITCHING);
        if let Some(record) = record
            .log_err("chat", "read the sample that switches")
            .flatten()
        {
            let live = super::staging::read_live(this.db.direct(), &record);
            this.chats.load(live);
        }
        this.read_lists_now();
        for kind in HarnessKind::ALL {
            this.connection_made(kind, Arc::new(Rehearsal::new(kind)), cx);
        }
        this.set_summaries(true);
        this.stage_provider(SWITCHING, HarnessKind::OpenCode, cx);
        this.start_ticker(cx);
        this
    }

    /// What was said in the thread that switches: more than can be passed on
    /// whole.
    fn fill_switch(&self) -> Result<(), sessions::SessionError> {
        const PARTS: [&str; 12] = [
            "the page's layout",
            "the search box",
            "the theme picker",
            "keyboard focus",
            "the font list",
            "the reset button",
            "the provider rows",
            "the shortcuts table",
            "the update check",
            "saving",
            "the empty states",
            "the tests",
        ];
        let db = self.db.direct();
        let (before, after) = (HarnessKind::Codex, HarnessKind::Claude);
        let by = |kind: HarnessKind| Some(kind.id().to_owned());
        let now = when::unix_now() - HOUR;
        for part in PARTS {
            let mut said = format!("Here is where {part} stands.");
            for step in 1..=20 {
                said.push_str(&format!(
                    "\n\n{step}. I went through {part} once more and compared it with the rest \
                     of the window. The spacing now comes from the same tokens, the states read \
                     the same in both themes, and nothing else on the page moved. The one thing \
                     left open is noted in the review list, together with what was tried."
                ));
            }
            db.append_message(
                SWITCHING,
                NewMessage::user(format!("Now look at {part}."), by(before), now),
            )?;
            db.append_message(SWITCHING, NewMessage::assistant(said, by(before), now))?;
        }
        let switch = db.create_handoff(NewHandoff {
            id: None,
            conversation_id: SWITCHING.to_owned(),
            from_provider: before.id().to_owned(),
            to_provider: after.id().to_owned(),
            state: HandoffState::Preparing,
            context_from_seq: 0,
            context_to_seq: db.max_seq(SWITCHING)?,
            destination_limit: handoff_budget(None) as i64,
            error: None,
            created_at: now,
            completed_at: None,
        })?;
        db.finalize_handoff(HandoffFinalize {
            handoff_id: switch.id,
            conversation_id: SWITCHING.to_owned(),
            to_provider: after.id().to_owned(),
            summary: compact_conversation(&CompactionInput {
                title: "Rework the settings page".to_owned(),
                project_root: self.root.to_string_lossy().into_owned(),
                from_provider: before.id().to_owned(),
                to_provider: after.id().to_owned(),
                prior_providers: vec![before.id().to_owned()],
                messages: db.messages(SWITCHING, None)?,
                returning: false,
                written: Some(SUMMARY.to_owned()),
                moved: None,
                budget_chars: handoff_budget(None),
            }),
            native_session_id: format!("{}-after", native(SWITCHING)),
            model: models(after).into_iter().next().map(|model| ModelSpec {
                provider_id: model.provider_id,
                model_id: model.model_id,
                name: model.name,
            }),
            agent: Some("default".to_owned()),
            permission: None,
            effort: None,
            checkout_id: None,
            now,
        })?;
        let mut first = NewMessage::user("Pick it up from here.", by(after), now);
        first.handoff_id = Some(switch.id);
        db.append_message(SWITCHING, first)?;
        db.mark_handoff_delivered(switch.id, now)?;
        db.append_message(
            SWITCHING,
            NewMessage::assistant(
                "I have the whole picture. The shortcuts table is the one part still open; \
                 I'll start there.",
                by(after),
                now,
            ),
        )?;
        Ok(())
    }

    /// Stores a sample's conversation and its first message.
    fn add_sample(&mut self, sample: &Sample) {
        let created_at = when::unix_now() - 3 * HOUR;
        let model = models(sample.kind).into_iter().next();
        self.db
            .direct()
            .create_conversation(NewConversation {
                id: sample.id.to_owned(),
                project_id: self.project.as_str().to_owned(),
                checkout_id: None,
                title: sample.title.to_owned(),
                active_provider: sample.kind.id().to_owned(),
                active_native_session_id: Some(native(sample.id)),
                agent: Some("default".to_owned()),
                permission: None,
                model: model.map(|model| ModelSpec {
                    provider_id: model.provider_id,
                    model_id: model.model_id,
                    name: model.name,
                }),
                adopted: false,
                created_at,
            })
            .log_err("chat", "create a sample conversation");
        self.db
            .direct()
            .append_message(
                sample.id,
                NewMessage::user(
                    format!("{}, please.", sample.title),
                    Some(sample.kind.id().to_owned()),
                    created_at,
                ),
            )
            .log_err("chat", "write a sample message");
    }

    /// Makes a sample's turn as old as it says it is.
    fn age_sample(&mut self, id: &str, turn: &Turn) {
        let now = when::unix_now();
        let Some(live) = self.chats.live_mut(id) else {
            return;
        };
        let Some(execution) = live.execution.as_mut() else {
            return;
        };
        let touched = match *turn {
            Turn::Open(age) => {
                execution.started_at = Some(now - age);
                now - age
            }
            Turn::Over(age, seen) => {
                execution.started_at = Some(now - age - 102);
                execution.finished_at = Some(now - age);
                live.seen_execution_id = seen.then_some(execution.id);
                if seen {
                    self.db
                        .direct()
                        .mark_seen(id, execution.id)
                        .log_err("chat", "mark a sample as seen");
                }
                now - age
            }
        };
        self.db
            .direct()
            .touch_conversation(id, touched)
            .log_err("chat", "date a sample conversation");
    }

    /// Says of a few samples that another provider worked on them first.
    fn move_samples(&mut self) {
        let hours_ago = when::unix_now() - 3 * HOUR;
        for (id, before) in [
            ("sample-permission", HarnessKind::Claude),
            ("sample-limited", HarnessKind::Codex),
            ("sample-finished", HarnessKind::OpenCode),
            ("sample-seen", HarnessKind::Claude),
        ] {
            let model = models(before).into_iter().next().map(|model| ModelSpec {
                provider_id: model.provider_id,
                model_id: model.model_id,
                name: model.name,
            });
            self.db
                .direct()
                .ensure_participation(
                    id,
                    before.id(),
                    &format!("{}-before", native(id)),
                    None,
                    None,
                    model.as_ref(),
                    hours_ago,
                )
                .log_err("chat", "give a sample an earlier provider");
        }
    }

    /// Adds a thread with something typed in it and nothing sent.
    fn draft_sample(&self, cx: &mut Context<Self>) {
        let id = "sample-draft";
        self.db
            .direct()
            .create_conversation(NewConversation {
                id: id.to_owned(),
                project_id: self.project.as_str().to_owned(),
                checkout_id: None,
                title: "New chat".to_owned(),
                active_provider: HarnessKind::Claude.id().to_owned(),
                active_native_session_id: None,
                agent: None,
                permission: None,
                model: None,
                adopted: false,
                created_at: when::unix_now() - 5 * MINUTE,
            })
            .log_err("chat", "add a sample draft");
        let draft = crate::chat::drafts::Draft::of("Why does the first launch take two seconds?");
        crate::chat::drafts::keep(id, draft, &self.db, cx);
    }

    /// Puts the last few samples where the closed sections show them.
    fn shelve_samples(&mut self) {
        let now = when::unix_now();
        let db = &self.db.direct();
        db.set_snoozed("sample-snoozed", Some(now + 2 * HOUR), now)
            .log_err("chat", "snooze a sample");
        db.set_done("sample-accepted", true, now)
            .log_err("chat", "finish a sample");
        db.set_archived("sample-archived", true, now)
            .log_err("chat", "archive a sample");
        db.soft_delete_conversation("sample-trashed", now)
            .log_err("chat", "delete a sample");
    }
}

fn native(id: &str) -> String {
    format!("native-{id}")
}

fn update(id: &str, event: AgentEvent) -> SessionUpdate {
    SessionUpdate {
        session: SessionRef {
            provider_session_id: native(id),
        },
        event,
    }
}

fn tool(id: &str, name: &str, summary: &str) -> AgentEvent {
    AgentEvent::ToolStarted {
        id: id.to_owned(),
        title: Some(name.to_owned()),
        summary: summary.to_owned(),
    }
}

fn tool_done(id: &str, ok: bool, summary: &str) -> AgentEvent {
    AgentEvent::ToolCompleted {
        id: id.to_owned(),
        ok,
        summary: summary.to_owned(),
    }
}

/// A finished block of the reply.
fn said(text: &str) -> [AgentEvent; 3] {
    [
        AgentEvent::TextStarted,
        AgentEvent::TextDelta {
            delta: text.to_owned(),
        },
        AgentEvent::TextEnded,
    ]
}

/// A sub-agent at work on `doing`, started by the step `parent` `age` seconds
/// ago.
fn helper(id: &str, parent: &str, title: &str, age: i64, doing: (&str, &str)) -> AgentEvent {
    let mut info = ActivityInfo::new(id, "claude", ActivityKind::Subagent, title);
    info.started_at_ms = Some((when::unix_now() - age) * 1000);
    info.parent_id = Some(parent.to_owned());
    info.agent_type = Some("Explore".to_owned());
    info.model = Some("Sonnet 5.5".to_owned());
    info.model_reported = true;
    info.prompt = Some(format!("{title} and report what you find."));
    info.output = "Two callers found so far.\n".to_owned();
    info.tools = vec![
        ActivityToolCall {
            id: format!("{id}-grep"),
            name: "Grep".to_owned(),
            summary: "fn scroll".to_owned(),
            status: ActivityStatus::Completed,
        },
        ActivityToolCall {
            id: format!("{id}-now"),
            name: doing.0.to_owned(),
            summary: doing.1.to_owned(),
            status: ActivityStatus::Running,
        },
    ];
    AgentEvent::ActivityUpdated(info)
}

/// A dev server the agent left running, as told from its command.
fn dev_server() -> AgentEvent {
    let mut info = ActivityInfo::new(
        "claude:task:server",
        "claude",
        ActivityKind::DevServer,
        "npm run dev",
    );
    info.confidence = ActivityConfidence::Inferred;
    info.started_at_ms = Some((when::unix_now() - 6 * MINUTE) * 1000);
    info.command = Some("npm run dev -- --port 5173".to_owned());
    info.url = Some("http://localhost:5173/".to_owned());
    info.port = Some(5173);
    info.can_stop = true;
    info.output = "> docs@1.4.0 dev\n> vite --port 5173\n\n  \
                   VITE v7.1.2  ready in 412 ms\n\n  \
                   Local:   http://localhost:5173/\n\n\
                   10:42:07 hmr update /src/sidebar.css\n\
                   10:42:31 hmr update /src/sidebar.css\n"
        .to_owned();
    AgentEvent::ActivityUpdated(info)
}

/// A background task that is partway through.
fn benchmark() -> AgentEvent {
    let mut info = ActivityInfo::new(
        "claude:task:bench",
        "claude",
        ActivityKind::BackgroundTask,
        "Measure scrolling on the big list",
    );
    info.started_at_ms = Some((when::unix_now() - 75) * 1000);
    info.command = Some("cargo bench --bench sidebar_scroll".to_owned());
    info.progress = Some(ActivityProgress {
        current: Some(3.),
        total: Some(8.),
        fraction: None,
        message: None,
        phase: None,
    });
    info.output = "Benchmarking scroll/1k rows: 412 us\n\
                   Benchmarking scroll/10k rows: 455 us\n\
                   Benchmarking scroll/100k rows: 1.21 ms\n"
        .to_owned();
    AgentEvent::ActivityUpdated(info)
}

/// The same sub-agent, finished.
fn helper_done(id: &str, title: &str) -> AgentEvent {
    let mut info = ActivityInfo::new(id, "claude", ActivityKind::Subagent, title);
    info.status = ActivityStatus::Completed;
    info.completed_at_ms = Some(when::unix_now() * 1000);
    AgentEvent::ActivityUpdated(info)
}

fn test_permission() -> AgentEvent {
    AgentEvent::PermissionAsked(PermissionRequest {
        id: "sample-permission".to_owned(),
        action: "bash".to_owned(),
        title: "Run the settings tests".to_owned(),
        resources: vec!["cargo test --package settings".to_owned()],
    })
}

fn redirect_question() -> AgentEvent {
    AgentEvent::QuestionAsked(Question {
        id: "sample-question".to_owned(),
        title: "Where should people land after signing in?".to_owned(),
        fields: vec![
            QuestionField::MultiChoice {
                key: "target".to_owned(),
                title: "Landing page".to_owned(),
                description: None,
                options: vec![
                    "The page they came from".to_owned(),
                    "The dashboard".to_owned(),
                    "Their last project".to_owned(),
                ],
                required: true,
            },
            QuestionField::Boolean {
                key: "remember".to_owned(),
                title: "Keep them signed in for 30 days".to_owned(),
                description: None,
                default: Some(true),
            },
            QuestionField::MultiChoice {
                key: "providers".to_owned(),
                title: "Which sign-ins should it cover?".to_owned(),
                description: Some("The others keep today's redirect.".to_owned()),
                options: ["Email and password", "Google", "GitHub", "Single sign-on"]
                    .map(str::to_owned)
                    .to_vec(),
                required: true,
            },
            QuestionField::Text {
                key: "fallback".to_owned(),
                title: "Where to go when that page is gone".to_owned(),
                description: None,
                required: false,
                number: false,
            },
            QuestionField::Boolean {
                key: "notice".to_owned(),
                title: "Say that they were signed out".to_owned(),
                description: None,
                default: Some(false),
            },
        ],
    })
}

fn samples() -> Vec<Sample> {
    let finished = AgentEvent::TurnCompleted(TurnOutcome::Completed);
    let answered = |text: &str| {
        let mut events = vec![AgentEvent::TurnStarted];
        events.extend(said(text));
        events.push(finished.clone());
        events
    };
    let mut working = vec![AgentEvent::TurnStarted];
    working.extend(said(
        "The rows jump because the list is measured again on every token. \
         I'll look at who scrolls it first.",
    ));
    working.extend([
        tool("w1", "Grep", "on_scroll"),
        tool_done("w1", true, "8 matches in 3 files"),
        tool("w2", "Read", "src/ui/sidebar.rs"),
        tool_done("w2", true, "src/ui/sidebar.rs"),
        helper(
            "claude:task:callers",
            "w2",
            "Find every scroll caller",
            48,
            ("Grep", "scroll_to"),
        ),
        helper(
            "claude:task:tests",
            "w2",
            "Check the sidebar tests",
            41,
            ("Bash", "cargo test sidebar"),
        ),
        helper(
            "claude:task:docs",
            "w2",
            "Read the scrolling docs",
            36,
            ("Read", "docs/scrolling.md"),
        ),
        dev_server(),
        benchmark(),
        tool("w3", "Edit", "src/ui/sidebar.rs"),
        tool_done("w3", true, "src/ui/sidebar.rs"),
        // openAE's own tools, as every provider reports them.
        tool("w4", "mcp__openae__terminal_open", "[about: npm run dev]"),
        tool_done("w4", true, "t1 \"dev server\" (pwsh): running node"),
        tool("w7", "mcp__openae__pr_read", "[about: PR #42]"),
        tool_done(
            "w7",
            true,
            "https://github.com/octo/app/pull/42\nPR #42 Fix the sidebar scroll (open)",
        ),
        tool(
            "w5",
            "mcp__openae__browser_click",
            "[about: ]\np1 \"Sidebar\" at http://localhost:5173/",
        ),
        tool_done(
            "w5",
            true,
            "p1 \"Sidebar\" at http://localhost:5173/\nbrowser_read gives what is on it.",
        ),
        tool(
            "w6",
            "mcp__openae__browser_open",
            "[about: localhost:5173/long-list]",
        ),
    ]);
    let mut asking = vec![AgentEvent::TurnStarted];
    asking.extend(said(
        "The picker is in. The settings tests should confirm it.",
    ));
    asking.push(test_permission());
    let limited = vec![
        AgentEvent::TurnStarted,
        AgentEvent::StatusChanged(SessionLiveStatus::Retrying {
            attempt: 2,
            message: "You've reached your 5-hour limit.".to_owned(),
            reason: Some("rate_limit".to_owned()),
            link: None,
            resets_at: Some((when::unix_now() + 42 * MINUTE) as f64),
            category: ErrorCategory::RateLimit,
        }),
    ];
    let failed = vec![
        AgentEvent::TurnStarted,
        tool("f1", "Read", "src/ui/diff.rs"),
        tool_done("f1", true, "src/ui/diff.rs"),
        AgentEvent::TurnCompleted(TurnOutcome::Failed {
            error: AgentError::new(
                ErrorCategory::Connection,
                "The connection to the model closed before the turn finished.",
            ),
        }),
    ];
    let sample = |id, title, kind, turn, events| Sample {
        id,
        title,
        kind,
        turn,
        events,
    };
    vec![
        sample(
            OPENING,
            "Rework the sidebar scroll",
            HarnessKind::Claude,
            Turn::Open(102),
            working,
        ),
        sample(
            "sample-permission",
            "Add a theme picker",
            HarnessKind::Codex,
            Turn::Open(3 * MINUTE),
            asking,
        ),
        sample(
            "sample-question",
            "Fix the login redirect",
            HarnessKind::Claude,
            Turn::Open(6 * MINUTE),
            vec![AgentEvent::TurnStarted, redirect_question()],
        ),
        sample(
            "sample-limited",
            "Speed up large repositories",
            HarnessKind::OpenCode,
            Turn::Open(14 * MINUTE),
            limited,
        ),
        sample(
            "sample-failed",
            "Port the diff view",
            HarnessKind::Codex,
            Turn::Over(26 * MINUTE, false),
            failed,
        ),
        sample(
            "sample-finished",
            "Write the release notes",
            HarnessKind::Claude,
            Turn::Over(HOUR, false),
            answered("The notes are in `CHANGELOG.md`, grouped by what people will notice first."),
        ),
        sample(
            "sample-seen",
            "Clean up the icon set",
            HarnessKind::OpenCode,
            Turn::Over(5 * HOUR, true),
            answered("Eleven icons were not used anywhere, so they are gone."),
        ),
        sample(
            "sample-snoozed",
            "Upgrade the toolkit",
            HarnessKind::Claude,
            Turn::Over(DAY, true),
            answered("Waiting for the next release."),
        ),
        sample(
            "sample-accepted",
            "Rename the settings pages",
            HarnessKind::Codex,
            Turn::Over(2 * DAY, true),
            answered("All five pages are renamed."),
        ),
        sample(
            "sample-archived",
            "Try a custom allocator",
            HarnessKind::OpenCode,
            Turn::Over(9 * DAY, true),
            answered("It made no difference worth keeping."),
        ),
        sample(
            "sample-trashed",
            "Scratch",
            HarnessKind::Claude,
            Turn::Over(12 * DAY, true),
            answered("Nothing here."),
        ),
    ]
}

fn models(kind: HarnessKind) -> Vec<ModelRef> {
    let (provider, models): (&str, &[(&str, &str)]) = match kind {
        HarnessKind::Claude => (
            "anthropic",
            &[
                ("claude-opus-5-5", "Opus 5.5"),
                ("claude-sonnet-5-5", "Sonnet 5.5"),
                ("claude-haiku-5-5", "Haiku 5.5"),
            ],
        ),
        HarnessKind::Codex => (
            "openai",
            &[("sample-codex", "Codex"), ("sample-mini", "Codex Mini")],
        ),
        HarnessKind::OpenCode => (
            "opencode",
            &[("sample-large", "Large"), ("sample-small", "Small")],
        ),
        HarnessKind::Grok => ("xai", &[("sample-grok", "Grok")]),
        HarnessKind::Antigravity => (
            "google",
            &[
                ("gemini-helium", "Gemini Helium"),
                ("gemini-4-hydrogen", "Gemini Hydrogen"),
            ],
        ),
    };
    models
        .iter()
        .map(|(id, name)| ModelRef {
            provider_id: provider.to_owned(),
            model_id: (*id).to_owned(),
            name: (*name).to_owned(),
        })
        .collect()
}

/// A stand-in agent. Every message gets the same scripted turn, stopping in
/// the middle to ask before it runs the tests.
struct Rehearsal {
    kind: HarnessKind,
    updates: Sender<SessionUpdate>,
    events: Receiver<SessionUpdate>,
    /// The turn each session is on; a script stops once its own is not the
    /// newest any more.
    turns: Arc<Mutex<HashMap<String, u64>>>,
}

#[cfg(test)]
impl ChatStore {
    /// Puts a stand-in for `kind` in place, which answers everything.
    pub(crate) fn rehearse_for_test(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        self.connection_made(kind, Arc::new(Rehearsal::new(kind)), cx);
        // The stand-in's catalog is known at once; no probe is needed.
        self.providers[kind].catalog = Rehearsal::new(kind).catalog(None).ok();
    }
}

impl Rehearsal {
    fn new(kind: HarnessKind) -> Self {
        let (updates, events) = crossbeam_channel::unbounded();
        Self {
            kind,
            updates,
            events,
            turns: Arc::default(),
        }
    }

    /// Plays `script` in `session`, in place of whatever plays there. Each
    /// step waits its milliseconds first.
    fn play(&self, session: &SessionRef, script: Vec<(u64, AgentEvent)>) {
        let session = session.clone();
        let turn = {
            let mut turns = self.turns.lock();
            let turn = turns
                .entry(session.provider_session_id.clone())
                .or_default();
            *turn += 1;
            *turn
        };
        let turns = Arc::downgrade(&self.turns);
        let updates = self.updates.clone();
        std::thread::spawn(move || {
            for (wait, event) in script {
                std::thread::sleep(Duration::from_millis(wait));
                let current = turns.upgrade().is_some_and(|turns| {
                    turns.lock().get(&session.provider_session_id) == Some(&turn)
                });
                let step = SessionUpdate {
                    session: session.clone(),
                    event,
                };
                if !current || updates.send(step).is_err() {
                    return;
                }
            }
        });
    }
}

/// `text`, a word at a time.
fn written(text: &str) -> Vec<(u64, AgentEvent)> {
    let mut steps = vec![(200, AgentEvent::TextStarted)];
    steps.extend(text.split_inclusive(' ').map(|word| {
        (
            45,
            AgentEvent::TextDelta {
                delta: word.to_owned(),
            },
        )
    }));
    steps.push((150, AgentEvent::TextEnded));
    steps
}

/// A turn up to the point where it asks to run the tests.
fn first_half() -> Vec<(u64, AgentEvent)> {
    let mut script = vec![
        (150, AgentEvent::TurnStarted),
        (100, AgentEvent::ThinkingStarted),
        (
            1200,
            AgentEvent::ThinkingDelta {
                delta: "The list is the likely place to start.".to_owned(),
            },
        ),
        (400, AgentEvent::ThinkingEnded),
    ];
    script.extend(written("I'll look at the list and at who calls it. "));
    script.extend([
        (200, tool("s1", "Grep", "on_scroll")),
        (1100, tool_done("s1", true, "8 matches in 3 files")),
        (
            200,
            helper(
                "claude:task:sample",
                "s1",
                "Find every caller",
                0,
                ("Grep", "scroll_to"),
            ),
        ),
        (300, tool("s2", "Read", "src/ui/sidebar.rs")),
        (1000, tool_done("s2", true, "src/ui/sidebar.rs")),
        (300, tool("s3", "Edit", "src/ui/sidebar.rs")),
        (1400, tool_done("s3", true, "src/ui/sidebar.rs")),
        (600, helper_done("claude:task:sample", "Find every caller")),
        (400, test_permission()),
    ]);
    script
}

/// The rest of the turn, once the question in it is answered.
fn second_half(allowed: bool) -> Vec<(u64, AgentEvent)> {
    let mut script = Vec::new();
    if allowed {
        script.extend([
            (300, tool("s4", "Bash", "cargo test --package settings")),
            (2200, tool_done("s4", true, "42 passed")),
        ]);
        script.extend(written(
            "The rows keep their place now, and the tests pass. ",
        ));
    } else {
        script.extend(written(
            "The rows keep their place now. I left the tests for you to run. ",
        ));
    }
    script.push((200, AgentEvent::TurnCompleted(TurnOutcome::Completed)));
    script
}

/// The summary the stand-in agent writes.
pub const SUMMARY: &str = "The user wants the settings page reworked, one part at a time, without \
    new dependencies.\n\nDone: the layout, the theme picker, the font list and saving, all in \
    src/settings_window.\n\nTried and dropped: a second column, which left the search box without \
    room.\n\nNext: the shortcuts table still wraps at small widths. The tests pass.";

/// Said when asked for something only a real provider has: the threads'
/// state and history are the store's own.
fn not_kept() -> HarnessError {
    HarnessError::BadResponse("the sample agent keeps no history".to_owned())
}

impl Harness for Rehearsal {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            model_select: true,
            agent_select: true,
            effort_select: true,
            thinking_stream: true,
            questions: true,
            permission_always: true,
            interrupt: true,
            session_discovery: true,
            title_rename: true,
        }
    }

    fn events(&self) -> Receiver<SessionUpdate> {
        self.events.clone()
    }

    fn catalog(&self, _directory: Option<&Path>) -> Result<Catalog, HarnessError> {
        let mode = |id: &str, name: &str, description: &str, access| AgentKindRef {
            id: id.to_owned(),
            name: name.to_owned(),
            description: description.to_owned(),
            access: Some(access),
        };
        let models = models(self.kind);
        let efforts = models
            .iter()
            .map(|model| ModelEfforts {
                provider_id: model.provider_id.clone(),
                model_id: model.model_id.clone(),
                levels: ["low", "medium", "high"].map(str::to_owned).to_vec(),
                default: Some("medium".to_owned()),
            })
            .collect();
        Ok(Catalog {
            agents: vec![
                mode(
                    "plan",
                    "Plan",
                    "Reads and plans, changes nothing",
                    ModeAccess::ReadOnly,
                ),
                mode(
                    "default",
                    "Ask first",
                    "Asks before it edits or runs anything",
                    ModeAccess::Ask,
                ),
                mode(
                    "acceptEdits",
                    "Accept edits",
                    "Edits files freely, asks before it runs commands",
                    ModeAccess::Edits,
                ),
                mode("full", "Full access", "Never asks", ModeAccess::Full),
            ],
            default_agent: None,
            permissions: Vec::new(),
            default_model: models.first().cloned(),
            models,
            efforts,
            windows: Vec::new(),
        })
    }

    fn list_sessions(&self, _directory: &Path) -> Result<Vec<SessionSummary>, HarnessError> {
        if self.kind != HarnessKind::Codex {
            return Ok(Vec::new());
        }
        Ok(vec![SessionSummary {
            session: SessionRef {
                provider_session_id: "sample-outside".to_owned(),
            },
            title: "Started in a terminal".to_owned(),
            named: true,
            agent: None,
            model: None,
            cost_usd: None,
            tokens: TokenCounts::default(),
            updated_unix: Some((when::unix_now() - 3 * HOUR) as f64),
        }])
    }

    fn create_session(
        &self,
        _directory: &Path,
        _setup: &SessionSetup,
    ) -> Result<SessionRef, HarnessError> {
        Ok(SessionRef {
            provider_session_id: native(&new_conversation_id()),
        })
    }

    fn attach(
        &self,
        _session: &SessionRef,
        _directory: &Path,
        _setup: &SessionSetup,
    ) -> Result<(), HarnessError> {
        Ok(())
    }

    fn live_status(&self, _session: &SessionRef) -> Result<SessionLiveStatus, HarnessError> {
        Err(not_kept())
    }

    fn transcript(&self, _session: &SessionRef) -> Result<Vec<TranscriptEntry>, HarnessError> {
        Err(not_kept())
    }

    fn send(&self, session: &SessionRef, _text: &str) -> Result<(), HarnessError> {
        self.play(session, first_half());
        Ok(())
    }

    fn ask_aside(
        &self,
        _session: &SessionRef,
        _directory: &Path,
        _setup: &SessionSetup,
        _prompt: &str,
        give_up: &agent::GiveUp,
    ) -> Result<String, HarnessError> {
        for _ in 0..WRITING {
            if give_up.stopped() {
                return Err(HarnessError::Failed("stopped".to_owned()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(SUMMARY.to_owned())
    }

    fn interrupt(&self, session: &SessionRef) -> Result<(), HarnessError> {
        let stopped = AgentEvent::TurnCompleted(TurnOutcome::Interrupted);
        self.play(session, vec![(0, stopped)]);
        Ok(())
    }

    fn decide(
        &self,
        session: &SessionRef,
        _request_id: &str,
        decision: PermissionDecision,
    ) -> Result<(), HarnessError> {
        self.play(session, second_half(decision != PermissionDecision::Deny));
        Ok(())
    }

    fn answer(
        &self,
        session: &SessionRef,
        _question_id: &str,
        _answers: BTreeMap<String, FormValue>,
    ) -> Result<(), HarnessError> {
        self.play(session, second_half(true));
        Ok(())
    }

    fn set_model(&self, _session: &SessionRef, _model: &ModelRef) -> Result<(), HarnessError> {
        Ok(())
    }

    fn set_agent(&self, _session: &SessionRef, _agent: &AgentKindRef) -> Result<(), HarnessError> {
        Ok(())
    }

    fn set_effort(&self, _session: &SessionRef, _effort: Option<&str>) -> Result<(), HarnessError> {
        Ok(())
    }
}
