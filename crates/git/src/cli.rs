//! Running the `git` program, for everything that changes a repo.
//!
//! Reads go through gix; writes go through the real `git`, so hooks,
//! signing, credential helpers and the user's config all behave as they do
//! in a terminal. Every run here:
//!
//! - never asks anything: no terminal prompt, no editor, stdin closed
//!   unless the call hands it input;
//! - opens no console window on Windows;
//! - takes paths on stdin (`--pathspec-from-file`), NUL-separated, so a
//!   long list can't overflow the command line and a name is never read as
//!   a pattern (`--literal-pathspecs`);
//! - turns a failure into git's own words, minus its hints.
//!
//! The calls block; the app runs them on its background executor, one write
//! per repo at a time.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use crossbeam_channel::RecvTimeoutError;

use crate::GitError;

thread_local! {
    /// What stops the runs on this thread, while [`stoppable`] is in effect.
    static STOP: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// Runs `work`, whose `git` runs on this thread end early with
/// [`GitError::Cancelled`] once `stop` is set. A hook or a signing prompt
/// can keep git waiting forever; this is the way out.
pub fn stoppable<T>(stop: Arc<AtomicBool>, work: impl FnOnce() -> T) -> T {
    /// Puts back what was there, a panic in `work` included.
    struct Restore(Option<Arc<AtomicBool>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            STOP.set(self.0.take());
        }
    }
    let _restore = Restore(STOP.replace(Some(stop)));
    work()
}

/// Runs `git <args>` in `workdir`, feeding it `input` on stdin, and returns
/// what it printed. Fails with git's message when it exits non-zero.
pub fn run_git<S: AsRef<OsStr>>(
    workdir: &Path,
    args: &[S],
    input: Option<&[u8]>,
) -> Result<String, GitError> {
    run_git_bytes(workdir, args, input).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// [`run_git`], returning exactly the bytes git printed (file content in a
/// diff may be in any encoding, with any line endings).
pub fn run_git_bytes<S: AsRef<OsStr>>(
    workdir: &Path,
    args: &[S],
    input: Option<&[u8]>,
) -> Result<Vec<u8>, GitError> {
    run_git_env_bytes(workdir, args, &[], input)
}

/// [`run_git`] with `env` added to (or overriding) the environment every
/// run gets, such as a sequence editor for an interactive rebase.
pub fn run_git_env<S: AsRef<OsStr>>(
    workdir: &Path,
    args: &[S],
    env: &[(&str, &str)],
    input: Option<&[u8]>,
) -> Result<String, GitError> {
    run_git_env_bytes(workdir, args, env, input)
        .map(|out| String::from_utf8_lossy(&out).into_owned())
}

fn run_git_env_bytes<S: AsRef<OsStr>>(
    workdir: &Path,
    args: &[S],
    env: &[(&str, &str)],
    input: Option<&[u8]>,
) -> Result<Vec<u8>, GitError> {
    let mut command = command(workdir, args, env);
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let name = describe(args);
    let mut child = command.spawn().map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => GitError::NoGit,
        _ => GitError::Command {
            command: name.clone(),
            message: err.to_string(),
        },
    })?;
    // Written from another thread: a child that fills its output pipe
    // before reading all its input would otherwise wait on us forever.
    let writer = match (input, child.stdin.take()) {
        (Some(input), Some(mut stdin)) => {
            let input = input.to_vec();
            Some(std::thread::spawn(move || stdin.write_all(&input)))
        }
        _ => None,
    };
    let output = match STOP.with_borrow(Clone::clone) {
        Some(stop) => wait_unless_stopped(child, &stop, workdir, &name)?,
        None => child.wait_with_output().map_err(|err| GitError::Command {
            command: name.clone(),
            message: err.to_string(),
        })?,
    };
    if let Some(writer) = writer {
        // A child that exits early closes its stdin; its exit status says
        // what went wrong, not the broken pipe.
        let _ = writer.join();
    }
    if output.status.success() {
        return Ok(output.stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let said = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    Err(failure(name, &said, output.status))
}

/// Waits for `child` and what it prints, or ends it once `stop` is set.
fn wait_unless_stopped(
    mut child: Child,
    stop: &AtomicBool,
    workdir: &Path,
    name: &str,
) -> Result<Output, GitError> {
    /// How often `stop` is looked at.
    const LOOK: Duration = Duration::from_millis(50);
    let started = SystemTime::now();
    let (stdout, stderr) = (read_all(child.stdout.take()), read_all(child.stderr.take()));
    let mut wait = |pipe: &crossbeam_channel::Receiver<Vec<u8>>| loop {
        match pipe.recv_timeout(LOOK) {
            Ok(out) => return Ok(out),
            Err(RecvTimeoutError::Disconnected) => return Ok(Vec::new()),
            Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Relaxed) => {
                host::process::kill_tree(&mut child);
                drop_own_lock(workdir, started);
                return Err(GitError::Cancelled {
                    command: name.to_owned(),
                });
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    };
    let (stdout, stderr) = (wait(&stdout)?, wait(&stderr)?);
    let status = child.wait().map_err(|err| GitError::Command {
        command: name.to_owned(),
        message: err.to_string(),
    })?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Reads a pipe to its end on its own thread.
fn read_all(pipe: Option<impl Read + Send + 'static>) -> crossbeam_channel::Receiver<Vec<u8>> {
    let (sender, receiver) = crossbeam_channel::bounded(1);
    if let Some(mut pipe) = pipe {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = pipe.read_to_end(&mut out);
            let _ = sender.send(out);
        });
    }
    receiver
}

/// Removes the index lock a run started at `since` left when it was ended;
/// git refuses every later write while it is there. An older lock is
/// somebody else's.
fn drop_own_lock(workdir: &Path, since: SystemTime) {
    let lock = command(workdir, &["rev-parse", "--git-path", "index.lock"], &[]).output();
    let Ok(lock) = lock else {
        return;
    };
    let lock = workdir.join(PathBuf::from(String::from_utf8_lossy(&lock.stdout).trim()));
    let ours = std::fs::metadata(&lock)
        .and_then(|meta| meta.modified())
        .is_ok_and(|made| made >= since);
    if ours {
        let _ = std::fs::remove_file(&lock);
    }
}

/// A failed run, in git's words or else by its exit code.
fn failure(name: String, said: &str, status: ExitStatus) -> GitError {
    let message = message(said).unwrap_or_else(|| match status.code() {
        Some(code) => format!("{name} failed (exit code {code})"),
        None => format!("{name} was stopped"),
    });
    GitError::Command {
        command: name,
        message,
    }
}

/// How long a finished run's output may still take to arrive.
const LINGER: Duration = Duration::from_millis(500);

/// Runs `git <args>` that talks to a remote (fetch, pull, push): hands each
/// line git writes to stderr to `on_line` as it comes (progress rewrites its
/// line with `\r`; each rewrite is a line here), and kills git when
/// `cancel` is set, failing with [`GitError::Cancelled`]. `env` adds to the
/// environment, such as turning off credential windows for a run nobody
/// asked for. Returns what git printed to stdout.
///
/// A failure's message leaves out the progress lines and keeps the rest of
/// stderr and stdout, since `git pull` reports a conflict on stdout.
pub fn run_git_watched<S: AsRef<OsStr>>(
    workdir: &Path,
    args: &[S],
    env: &[(&str, &str)],
    cancel: &AtomicBool,
    on_line: &mut dyn FnMut(&str),
) -> Result<String, GitError> {
    let name = describe(args);
    let spawn_error = |err: io::Error| match err.kind() {
        io::ErrorKind::NotFound => GitError::NoGit,
        _ => GitError::Command {
            command: name.clone(),
            message: err.to_string(),
        },
    };
    let mut child = command(workdir, args, env).spawn().map_err(spawn_error)?;
    let (lines, said) = crossbeam_channel::unbounded::<String>();
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut stderr = io::BufReader::new(stderr);
            let mut line = Vec::new();
            let mut byte = [0_u8; 1];
            while stderr.read(&mut byte).is_ok_and(|read| read == 1) {
                if byte[0] == b'\r' || byte[0] == b'\n' {
                    if !line.is_empty() {
                        let text = String::from_utf8_lossy(&line).into_owned();
                        if lines.send(text).is_err() {
                            return;
                        }
                        line.clear();
                    }
                } else {
                    line.push(byte[0]);
                }
            }
            if !line.is_empty() {
                let _ = lines.send(String::from_utf8_lossy(&line).into_owned());
            }
        });
    }
    let out = read_all(child.stdout.take());
    let mut kept = Vec::new();
    let mut take = |line: String, kept: &mut Vec<String>| {
        on_line(&line);
        if crate::sync::Progress::parse(&line).is_none() {
            kept.push(line);
        }
    };
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            // Whatever git started (ssh, a credential helper) may hold the
            // pipes open after git is gone, so nothing here waits on them.
            let _ = child.kill();
            let _ = child.wait();
            return Err(GitError::Cancelled { command: name });
        }
        match said.recv_timeout(Duration::from_millis(25)) {
            Ok(line) => take(line, &mut kept),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(status) = child.try_wait().map_err(&spawn_error)? {
                    break status;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        if let Some(status) = child.try_wait().map_err(&spawn_error)? {
            break status;
        }
    };
    // The rest of the output, waiting only a moment for pipes something git
    // started may still hold.
    while let Ok(line) = said.recv_timeout(LINGER) {
        take(line, &mut kept);
    }
    let out = out.recv_timeout(LINGER).unwrap_or_default();
    let out = String::from_utf8_lossy(&out).into_owned();
    if status.success() {
        return Ok(out);
    }
    kept.extend(out.lines().map(str::to_owned));
    Err(failure(name, &kept.join("\n"), status))
}

/// `git <args>` in `workdir`, set up as every run here is: no prompts, no
/// editor, English messages, no console window, output piped. `env` adds to
/// the environment.
fn command<S: AsRef<OsStr>>(workdir: &Path, args: &[S], env: &[(&str, &str)]) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(workdir)
        .arg("--literal-pathspecs")
        .args(["-c", "core.quotepath=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        // English messages, whatever the system language: they are shown
        // as they are, and later steps match on some of them.
        .env("LC_ALL", "C")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    host::process::hide_window(&mut command);
    command
}

/// Runs `git <args>` on `paths` (repo-relative, `/`-separated), handing them
/// over on stdin.
pub fn run_git_on_paths(
    workdir: &Path,
    args: &[&str],
    paths: &[String],
) -> Result<String, GitError> {
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    let mut args = args.to_vec();
    args.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    run_git(workdir, &args, Some(&input))
}

/// `git add`, for messages.
fn describe<S: AsRef<OsStr>>(args: &[S]) -> String {
    let mut args = args.iter().map(|arg| arg.as_ref().to_string_lossy());
    let mut verb = String::new();
    while let Some(arg) = args.next() {
        if arg == "-c" {
            args.next();
        } else if !arg.starts_with('-') {
            verb = arg.into_owned();
            break;
        }
    }
    format!("git {verb}").trim_end().to_owned()
}

/// What git said, made readable: `hint:` lines dropped, `fatal: ` and
/// `error: ` taken off, the first letter capitalised. `None` when it said
/// nothing.
fn message(said: &str) -> Option<String> {
    let lines: Vec<&str> = said
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty() && !line.starts_with("hint:"))
        .map(|line| {
            ["fatal: ", "error: "]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix))
                .unwrap_or(line)
        })
        .collect();
    let text = lines.join("\n");
    let mut chars = text.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::{describe, message};

    #[test]
    fn messages_lose_prefixes_and_hints() {
        let said = "error: pathspec 'x' did not match any file(s) known to git\nhint: try this\n";
        assert_eq!(
            message(said).as_deref(),
            Some("Pathspec 'x' did not match any file(s) known to git")
        );
        assert_eq!(
            message("fatal: not a git repository\n").as_deref(),
            Some("Not a git repository")
        );
        assert_eq!(message("\n  \n"), None);
    }

    #[test]
    fn a_command_is_named_by_its_verb() {
        assert_eq!(describe(&["-c", "x=y", "add", "-A"]), "git add");
        assert_eq!(describe(&["reset", "-q"]), "git reset");
        assert_eq!(describe::<&str>(&[]), "git");
    }
}
