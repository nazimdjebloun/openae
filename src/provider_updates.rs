//! Newer versions of the agents: finding them, and running the agents' own
//! updaters when the user asks.
//!
//! Looking for a newer version asks the npm registry. That happens at launch
//! and once a day while the setting is on, which it is by default;
//! [`ProviderUpdates::check`] is also the "Check now" button. Nothing is installed without a click.
//!
//! openAE itself never has to restart for an update. A provider's processes
//! are let go and started again on the new program, once no reply is under
//! way in them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use agent::Harness;
use agent_updates::{Installed, Version};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, EventEmitter, Global, SharedString, Task, WeakEntity};

use crate::chat::store::{ChatStore, HarnessKind};
use crate::provider_store::ProviderStore;
use crate::settings_store::SettingsStore;

pub(crate) mod menu;
pub(crate) mod notice;

/// How often a new check is due.
const BETWEEN_CHECKS: Duration = Duration::from_secs(24 * 60 * 60);
/// How often to look whether one is.
const LOOK_AGAIN: Duration = Duration::from_secs(30 * 60);
/// How often to look whether the replies an update waits for are over.
const WAIT: Duration = Duration::from_millis(500);

/// What is going on with one agent's program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Step {
    #[default]
    Idle,
    /// Finding out which version is installed.
    Reading,
    /// Asking npm for the newest one.
    Checking,
    /// The user wants the update; a reply has to end first.
    Waiting,
    /// Its updater runs.
    Updating,
    /// OpenCode's background service starts again.
    Restarting,
    /// OpenCode's background service ends.
    Stopping,
}

/// How the last thing done with an agent ended.
#[derive(Debug, Clone)]
pub(crate) enum Note {
    Good(SharedString),
    Bad(SharedString),
}

/// One agent's program.
#[derive(Default)]
pub(crate) struct Program {
    pub(crate) installed: Option<Installed>,
    /// The newest version, once npm was asked.
    pub(crate) latest: Option<Version>,
    /// An update couldn't restart OpenCode's background service, which still
    /// runs the old version.
    pub(crate) service_left: bool,
    /// The version the last update replaced.
    replaced: Option<Version>,
    pub(crate) step: Step,
    pub(crate) note: Option<Note>,
    /// Somebody looked for the program, whether or not it was there.
    pub(crate) read: bool,
    task: Option<Task<()>>,
}

impl Program {
    /// The newest version, when the installed one is older.
    pub(crate) fn newer(&self) -> Option<&Version> {
        let installed = self.installed.as_ref()?;
        self.latest
            .as_ref()
            .filter(|latest| **latest > installed.version)
    }
}

/// An update ended, for the window on show to say so.
pub(crate) struct Finished {
    pub(crate) kind: HarnessKind,
    pub(crate) note: Note,
}

/// The agents' versions, shared by every window.
pub(crate) struct ProviderUpdates {
    settings: Entity<SettingsStore>,
    /// Every open project's chats, whose providers an update has to stop.
    chats: Vec<WeakEntity<ChatStore>>,
    programs: [Program; HarnessKind::ALL.len()],
    last_check: Option<Instant>,
    timer: Option<Task<()>>,
}

struct Shared(Entity<ProviderUpdates>);
impl Global for Shared {}

impl EventEmitter<Finished> for ProviderUpdates {}

/// What looking at one agent found.
struct Look {
    installed: Result<Option<Installed>, String>,
    latest: Option<Result<Version, String>>,
}

impl ProviderUpdates {
    /// The one store, made on first use.
    pub(crate) fn shared(settings: &Entity<SettingsStore>, cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<Shared>() {
            return shared.0.clone();
        }
        let settings = settings.clone();
        let store = cx.new(|cx| {
            cx.observe(&settings, |this: &mut Self, _, cx| {
                this.follow_settings(cx);
                cx.notify();
            })
            .detach();
            Self {
                settings,
                chats: Vec::new(),
                programs: std::array::from_fn(|_| Program::default()),
                last_check: None,
                timer: None,
            }
        });
        cx.set_global(Shared(store.clone()));
        store
    }

    /// Reads what is installed and, while the setting is on, checks for newer
    /// versions from now on.
    pub(crate) fn start(&mut self, cx: &mut Context<Self>) {
        self.follow_settings(cx);
        self.timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_AGAIN).await;
                let looked = this.update(cx, |this, cx| {
                    this.follow_settings(cx);
                    // The user may have updated one in a terminal since.
                    if this.programs.iter().any(|it| it.newer().is_some()) {
                        this.reread(cx);
                    }
                });
                if looked.is_err() {
                    break;
                }
            }
        }));
    }

    /// Does what the settings ask for now: a check when one is due, or else
    /// only reading the versions not known yet, which stays on this computer.
    fn follow_settings(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings.read(cx).settings();
        let allowed = settings.check_agent_updates;
        let due = self
            .last_check
            .is_none_or(|last| last.elapsed() >= BETWEEN_CHECKS);
        if allowed && due {
            self.check(cx);
            return;
        }
        for kind in HarnessKind::ALL {
            if !self.program(kind).read && self.enabled(kind, cx) {
                self.look(kind, false, cx);
            }
        }
    }

    /// Reads the installed versions again, without asking npm.
    pub(crate) fn reread(&mut self, cx: &mut Context<Self>) {
        for kind in HarnessKind::ALL {
            if self.enabled(kind, cx) {
                self.look(kind, false, cx);
            }
        }
    }

    /// Asks npm for the newest version of every agent that is switched on.
    pub(crate) fn check(&mut self, cx: &mut Context<Self>) {
        self.last_check = Some(Instant::now());
        for kind in HarnessKind::ALL {
            if self.enabled(kind, cx) {
                self.look(kind, true, cx);
            }
        }
    }

    /// Reads one agent's version, and with `ask` the newest one from npm.
    fn look(&mut self, kind: HarnessKind, ask: bool, cx: &mut Context<Self>) {
        // Headless tests start no programs and ask nobody.
        if cfg!(test) {
            return;
        }
        let program = self.program_mut(kind);
        match program.step {
            Step::Idle => {}
            // What is being read already is asked about when that is done.
            Step::Reading if ask => {}
            _ => return,
        }
        program.step = if ask { Step::Checking } else { Step::Reading };
        program.read = true;
        if ask {
            program.note = None;
        }
        program.task = Some(cx.spawn(async move |this, cx| {
            let found = smol::unblock(move || look_at(kind, ask)).await;
            this.update(cx, |this, cx| this.found(kind, found, cx)).ok();
        }));
        cx.notify();
    }

    fn found(&mut self, kind: HarnessKind, found: Look, cx: &mut Context<Self>) {
        let program = self.program_mut(kind);
        program.step = Step::Idle;
        let mut problem = None;
        match found.installed {
            Ok(installed) => program.installed = installed,
            Err(error) => problem = Some(error),
        }
        match found.latest {
            Some(Ok(latest)) => program.latest = Some(latest),
            Some(Err(error)) => problem = Some(error),
            None => {}
        }
        if let Some(problem) = problem {
            host::log::warn("updates", &problem);
            program.note = Some(Note::Bad(problem.into()));
        }
        cx.notify();
    }

    /// The chats of a project that was opened. Its providers stay off while
    /// they are being updated.
    pub(crate) fn track(&mut self, chats: &Entity<ChatStore>, cx: &mut Context<Self>) {
        self.chats.retain(|known| known.upgrade().is_some());
        let known = chats.downgrade();
        if self.chats.contains(&known) {
            return;
        }
        self.chats.push(known);
        for kind in HarnessKind::ALL {
            if self.holds(kind) {
                chats.update(cx, |store, _| store.hold_provider(kind));
            }
        }
    }

    pub(crate) fn program(&self, kind: HarnessKind) -> &Program {
        &self.programs[index(kind)]
    }

    fn program_mut(&mut self, kind: HarnessKind) -> &mut Program {
        &mut self.programs[index(kind)]
    }

    fn enabled(&self, kind: HarnessKind, cx: &App) -> bool {
        self.settings
            .read(cx)
            .settings()
            .providers
            .enabled(kind.id())
    }

    /// The newer version to point out for `kind`: not one the user skipped,
    /// nor for a provider that is off.
    pub(crate) fn offer(&self, kind: HarnessKind, cx: &App) -> Option<Version> {
        let newer = self.program(kind).newer()?;
        let preference = self.settings.read(cx).settings().providers.get(kind.id());
        let skipped = preference.skipped_update.as_deref() == Some(newer.to_string().as_str());
        (preference.enabled && !skipped).then(|| newer.clone())
    }

    /// The agents the rail's icon is about: those with an update to offer,
    /// while the setting is on, and those being updated.
    pub(crate) fn on_rail(&self, cx: &App) -> Vec<HarnessKind> {
        let shown = self.settings.read(cx).settings().check_agent_updates;
        HarnessKind::ALL
            .into_iter()
            .filter(|kind| self.under_way(*kind) || (shown && self.offer(*kind, cx).is_some()))
            .collect()
    }

    fn under_way(&self, kind: HarnessKind) -> bool {
        matches!(
            self.program(kind).step,
            Step::Waiting | Step::Updating | Step::Restarting | Step::Stopping
        )
    }

    /// Whether an updater runs, which closing openAE could cut short.
    pub(crate) fn installing(&self) -> bool {
        self.programs.iter().any(|program| {
            matches!(
                program.step,
                Step::Updating | Step::Restarting | Step::Stopping
            )
        })
    }

    /// What an update that hasn't begun waits for, in words.
    pub(crate) fn waiting_for(&self) -> &'static str {
        if self.installing() {
            "Up next"
        } else {
            "After this reply"
        }
    }

    /// Doesn't offer the newest version of `kind` again; the next one is.
    pub(crate) fn skip(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let Some(version) = self.program(kind).newer().map(Version::to_string) else {
            return;
        };
        self.settings.update(cx, |store, cx| {
            store.update_settings(cx, |settings| {
                settings.update_provider(kind.id(), |preference| {
                    preference.skipped_update = Some(version);
                });
            });
        });
    }

    /// Updates every agent the rail offers one for.
    pub(crate) fn update_all(&mut self, cx: &mut Context<Self>) {
        for kind in HarnessKind::ALL {
            if self.offer(kind, cx).is_some() {
                self.update(kind, cx);
            }
        }
    }

    /// Whether updating `kind` needs its processes gone. Codex runs one for
    /// as long as openAE is open, OpenCode's service is started again, and
    /// a package manager on Windows can't replace a program in use.
    fn holds_for(&self, kind: HarnessKind) -> bool {
        kind != HarnessKind::Claude
            || self
                .program(kind)
                .installed
                .as_ref()
                .is_some_and(|installed| !installed.updates_while_running())
    }

    fn holds(&self, kind: HarnessKind) -> bool {
        matches!(
            self.program(kind).step,
            Step::Updating | Step::Restarting | Step::Stopping
        ) && self.holds_for(kind)
    }

    /// Runs `kind`'s own updater, after the replies it would cut short.
    pub(crate) fn update(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let program = self.program(kind);
        let Some(before) = program.installed.clone() else {
            return;
        };
        if program.step != Step::Idle || program.newer().is_none() {
            return;
        }
        self.when_free(kind, Step::Updating, cx, move || {
            let after = agent_updates::update(kind.agent(), &before)?;
            // The new program is in place; its service may still be the old.
            let service = if kind == HarnessKind::OpenCode {
                renew_service(&before.version)
            } else {
                Ok(Service::Settled)
            };
            Ok(Done {
                installed: after,
                service,
            })
        });
    }

    /// Starts OpenCode's background service again, on what is installed, when
    /// an update had to leave it.
    pub(crate) fn restart_service(&mut self, cx: &mut Context<Self>) {
        let kind = HarnessKind::OpenCode;
        let program = self.program(kind);
        let Some(installed) = program.installed.clone() else {
            return;
        };
        let Some(old) = program.replaced.clone() else {
            return;
        };
        if program.step != Step::Idle {
            return;
        }
        self.when_free(kind, Step::Restarting, cx, move || {
            let service = renew_service(&old);
            Ok(Done { installed, service })
        });
    }

    /// Stops OpenCode's background service, which goes on after openAE is
    /// closed, unless something works in it. The next OpenCode chat starts
    /// it again.
    pub(crate) fn stop_service(&mut self, cx: &mut Context<Self>) {
        let kind = HarnessKind::OpenCode;
        let program = self.program(kind);
        let Some(installed) = program.installed.clone() else {
            return;
        };
        if program.step != Step::Idle {
            return;
        }
        self.when_free(kind, Step::Stopping, cx, move || {
            Ok(Done {
                installed,
                service: end_service(),
            })
        });
    }

    /// Changes its mind about an update that hasn't begun.
    pub(crate) fn cancel(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let program = self.program_mut(kind);
        if program.step == Step::Waiting {
            program.step = Step::Idle;
            program.task = None;
            cx.notify();
        }
    }

    /// Runs `work` in the background once no reply of `kind` is under way
    /// and no other update runs: two package managers at once can trip over
    /// each other.
    fn when_free(
        &mut self,
        kind: HarnessKind,
        step: Step,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<Done, String> + Send + 'static,
    ) {
        let program = self.program_mut(kind);
        program.step = Step::Waiting;
        program.note = None;
        program.task = Some(cx.spawn(async move |this, cx| {
            let stopped = loop {
                match this.update(cx, |this, cx| this.begin(kind, step, cx)) {
                    Ok(Some(stopped)) => break stopped,
                    Ok(None) => cx.background_executor().timer(WAIT).await,
                    Err(_) => return,
                }
            };
            let done = smol::unblock(move || {
                // Ends their processes, before their program is replaced.
                drop(stopped);
                work()
            })
            .await;
            this.update(cx, |this, cx| this.finish(kind, step, done, cx))
                .ok();
        }));
        cx.notify();
    }

    /// Takes `kind`'s providers off every project, or `None` while that
    /// would interrupt something.
    fn begin(
        &mut self,
        kind: HarnessKind,
        step: Step,
        cx: &mut Context<Self>,
    ) -> Option<Vec<Arc<dyn Harness>>> {
        if self.installing() {
            return None;
        }
        let mut stopped = Vec::new();
        if self.holds_for(kind) {
            let chats = self.open_chats();
            if chats.iter().any(|store| store.read(cx).busy_with(kind)) {
                return None;
            }
            for store in chats {
                stopped.extend(store.update(cx, |store, _| store.hold_provider(kind)));
            }
        }
        self.program_mut(kind).step = step;
        cx.notify();
        Some(stopped)
    }

    fn finish(
        &mut self,
        kind: HarnessKind,
        step: Step,
        done: Result<Done, String>,
        cx: &mut Context<Self>,
    ) {
        let updated = step == Step::Updating && done.is_ok();
        let stopping = step == Step::Stopping;
        let program = self.program_mut(kind);
        program.step = Step::Idle;
        let note = match done {
            Ok(done) if stopping => match done.service {
                Ok(Service::Settled) => {
                    program.service_left = false;
                    Note::Good(
                        "OpenCode's background service is stopped. The next OpenCode chat starts \
                         it again."
                            .into(),
                    )
                }
                Ok(Service::Busy) => Note::Bad(
                    "OpenCode's background service is working on something, so it was left \
                     running."
                        .into(),
                ),
                Err(error) => {
                    host::log::warn("updates", &error);
                    let words =
                        format!("OpenCode's background service couldn't be stopped: {error}");
                    Note::Bad(words.into())
                }
            },
            Ok(done) => {
                let version = done.installed.version.clone();
                let old = program.installed.replace(done.installed);
                if updated {
                    program.replaced = old.map(|old| old.version);
                }
                program.service_left = !matches!(done.service, Ok(Service::Settled));
                let trouble = match done.service {
                    Ok(Service::Settled) => None,
                    Ok(Service::Busy) => Some(
                        "OpenCode's background service is busy, so it still runs the old \
                         version. Restart it when it is done."
                            .to_owned(),
                    ),
                    Err(error) => Some(format!(
                        "OpenCode's background service couldn't be started again: {error}"
                    )),
                };
                match (updated, trouble) {
                    (true, None) => Note::Good(format!("Updated to {version}.").into()),
                    (true, Some(trouble)) => {
                        Note::Bad(format!("Updated to {version}, but {trouble}").into())
                    }
                    (false, None) => {
                        Note::Good(format!("The background service runs {version} now.").into())
                    }
                    (false, Some(trouble)) => Note::Bad(trouble.into()),
                }
            }
            Err(error) => {
                host::log::warn("updates", &error);
                Note::Bad(error.into())
            }
        };
        self.program_mut(kind).note = Some(note.clone());
        for store in self.open_chats() {
            store.update(cx, |store, cx| {
                if stopping {
                    store.release_stopped(kind, cx);
                } else {
                    store.release_provider(kind, cx);
                }
                // Those that ran on while the program was replaced.
                if updated && kind != HarnessKind::OpenCode {
                    store.restart_when_idle(kind, cx);
                }
            });
        }
        if updated {
            ProviderStore::program_changed(kind, cx);
        }
        cx.emit(Finished { kind, note });
        cx.notify();
    }

    fn open_chats(&self) -> Vec<Entity<ChatStore>> {
        self.chats.iter().filter_map(WeakEntity::upgrade).collect()
    }
}

/// What an update left behind.
struct Done {
    installed: Installed,
    service: Result<Service, String>,
}

/// OpenCode's background service after an update, or after it was stopped.
enum Service {
    /// It runs the new version, isn't running, or isn't this program's.
    Settled,
    /// Something works in it, so it was left as it is.
    Busy,
}

fn index(kind: HarnessKind) -> usize {
    HarnessKind::ALL
        .iter()
        .position(|candidate| *candidate == kind)
        .unwrap_or(0)
}

fn look_at(kind: HarnessKind, ask: bool) -> Look {
    let installed = agent_updates::installed(kind.agent());
    let present = installed.as_ref().ok().and_then(Option::as_ref);
    let latest = present
        .filter(|_| ask)
        .map(|installed| agent_updates::latest(kind.agent(), installed));
    Look { latest, installed }
}

fn end_service() -> Result<Service, String> {
    let state = agent::opencode::service_state().map_err(|error| error.to_string())?;
    match state {
        None => return Ok(Service::Settled),
        Some(state) if state.active > 0 => return Ok(Service::Busy),
        Some(_) => {}
    }
    agent::opencode::stop_service().map_err(|error| error.to_string())?;
    Ok(Service::Settled)
}

/// Starts OpenCode's service again when it runs `old`, the version just
/// replaced, and nothing works in it. One that runs another version was
/// started by another copy of OpenCode, such as its desktop app, and is that
/// copy's to look after.
fn renew_service(old: &Version) -> Result<Service, String> {
    let state = agent::opencode::service_state().map_err(|error| error.to_string())?;
    let Some(state) = state else {
        return Ok(Service::Settled);
    };
    if Version::parse(&state.version).ok().as_ref() != Some(old) {
        return Ok(Service::Settled);
    }
    if state.active > 0 {
        return Ok(Service::Busy);
    }
    agent::opencode::restart_service().map_err(|error| error.to_string())?;
    Ok(Service::Settled)
}
