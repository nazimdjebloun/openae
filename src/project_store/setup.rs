//! The command a project's new worktrees need, such as `npm install`. It runs
//! out of sight in the new folder; whoever waits for it says so on screen.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{SharedString, Task};
use parking_lot::Mutex;
use projects::ProjectId;

use super::{Checkout, ProjectStore};

/// How often it is looked at whether the command is done.
const LOOK: Duration = Duration::from_millis(100);
/// How much of what a failed command said last is shown, in characters.
const SAID: usize = 400;

/// A command that runs in a new worktree.
pub(super) struct SetupRun {
    command: SharedString,
    child: Running,
}

/// Its process, until it is over or was ended.
type Running = Arc<Mutex<Option<Child>>>;

impl Drop for SetupRun {
    fn drop(&mut self) {
        end(&self.child);
    }
}

fn end(child: &Running) {
    if let Some(mut child) = child.lock().take() {
        host::process::kill_tree(&mut child);
    }
}

/// How a setup command ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupEnd {
    Done,
    /// It was stopped, or openAE is closing.
    Stopped,
    /// It failed, and what it said last.
    Failed(String),
}

impl ProjectStore {
    /// Runs the project's setup command in `checkout`, if it has one. `None`
    /// when there is nothing to wait for.
    pub fn run_setup(
        &mut self,
        checkout: &Checkout,
        cx: &mut Context<Self>,
    ) -> Option<smol::channel::Receiver<SetupEnd>> {
        let command = self
            .worktree_setup(&checkout.project)
            .command
            .trim()
            .to_owned();
        if command.is_empty() {
            return None;
        }
        let (tell, told) = smol::channel::bounded(1);
        let child = Running::default();
        self.setting_up.insert(
            checkout.id,
            SetupRun {
                command: command.clone().into(),
                child: child.clone(),
            },
        );
        cx.notify();
        let (id, folder) = (checkout.id, checkout.path.clone());
        let running = smol::unblock(move || run(&command, &folder, &child));
        cx.spawn(async move |this, cx| {
            let ended = running.await;
            if let SetupEnd::Failed(said) = &ended {
                host::log::warn(
                    "worktrees",
                    format_args!("the setup command failed: {said}"),
                );
            }
            tell.try_send(ended).ok();
            this.update(cx, |this, cx| {
                this.setting_up.remove(&id);
                cx.notify();
            })
            .ok();
        })
        .detach();
        Some(told)
    }

    /// The command that runs in the worktree `checkout` right now.
    pub fn setting_up(&self, checkout: i64) -> Option<SharedString> {
        self.setting_up
            .get(&checkout)
            .map(|setup| setup.command.clone())
    }

    /// Ends the command that runs in `checkout`. It has when the task is
    /// done.
    pub fn stop_setup(&self, checkout: i64, cx: &Context<Self>) -> Task<()> {
        let Some(setup) = self.setting_up.get(&checkout) else {
            return Task::ready(());
        };
        let child = setup.child.clone();
        cx.background_spawn(async move { end(&child) })
    }

    /// Ends those that run in the worktrees of `project`.
    pub fn stop_setups_of(&self, project: &ProjectId, cx: &Context<Self>) {
        for checkout in self.checkouts(project) {
            self.stop_setup(checkout.id, cx).detach();
        }
    }

    /// Ends every such command: openAE is closing.
    pub fn stop_setups(&mut self) {
        self.setting_up.clear();
    }
}

/// Runs `command` in `folder` the way a terminal would, until it is over or
/// taken out of `running`.
fn run(command: &str, folder: &Path, running: &Running) -> SetupEnd {
    let mut shell = shell(command);
    shell
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match shell.spawn() {
        Ok(child) => child,
        Err(err) => return SetupEnd::Failed(err.to_string()),
    };
    // Both are read all along: a full pipe would stop the command.
    let said = Arc::new(Mutex::new(Vec::new()));
    let readers = [
        child.stdout.take().map(|out| follow(out, &said)),
        child.stderr.take().map(|err| follow(err, &said)),
    ];
    *running.lock() = Some(child);
    let status = loop {
        match running.lock().as_mut().map(Child::try_wait) {
            None => return SetupEnd::Stopped,
            Some(Ok(None)) => {}
            Some(Ok(Some(status))) => break Ok(status),
            Some(Err(err)) => break Err(err),
        }
        std::thread::sleep(LOOK);
    };
    running.lock().take();
    if status.as_ref().is_ok_and(std::process::ExitStatus::success) {
        return SetupEnd::Done;
    }
    // What it started in the background may keep the pipes open for good.
    std::thread::sleep(LOOK);
    drop(readers);
    let said = said.lock();
    let words = String::from_utf8_lossy(&said).trim().to_owned();
    let skipped = words.chars().count().saturating_sub(SAID);
    let last: String = words.chars().skip(skipped).collect();
    SetupEnd::Failed(if last.is_empty() {
        match status {
            Ok(status) => format!("It ended with {status}."),
            Err(err) => err.to_string(),
        }
    } else {
        last
    })
}

/// Keeps the end of what `from` says in `said`, from a thread of its own.
fn follow(
    mut from: impl std::io::Read + Send + 'static,
    said: &Arc<Mutex<Vec<u8>>>,
) -> std::thread::JoinHandle<()> {
    /// Plenty for the last words.
    const KEPT: usize = 8 * 1024;
    let said = Arc::clone(said);
    std::thread::spawn(move || {
        let mut piece = [0; 4096];
        while let Ok(read) = from.read(&mut piece) {
            if read == 0 {
                return;
            }
            let mut said = said.lock();
            said.extend_from_slice(&piece[..read]);
            let over = said.len().saturating_sub(KEPT);
            said.drain(..over);
        }
    })
}

/// The system's shell, about to run `command`.
fn shell(command: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let mut shell = host::process::command("cmd");
        // `cmd` reads the rest of the line itself, quotes and all.
        shell
            .args(["/D", "/S", "/C"])
            .raw_arg(format!("\"{command}\""));
        shell
    }
    #[cfg(not(windows))]
    {
        let program = std::env::var("SHELL").unwrap_or_else(|_| "sh".to_owned());
        let mut shell = host::process::command(&program);
        // A login shell, which finds what the user's terminal finds.
        shell.args(["-l", "-c", command]);
        shell
    }
}
