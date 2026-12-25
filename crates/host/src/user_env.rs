//! What the user's shell sets, such as `PATH`.
//!
//! A program opened from the desktop on a Mac gets next to none of it, so
//! agents and tools that any terminal finds would be missing. There the shell
//! is started once, out of sight, and says what it sets. That happens in the
//! background: only who asks for a variable before it has answered waits.
//! Started from a terminal, and on Windows, openAE has it all already.
//!
//! What the shell sets can hold keys, so it is never logged or written down.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::process::Command;
use std::sync::OnceLock;

/// Started with this alone, openAE says which variables it was given and ends.
/// The user's shell is asked to start it so.
const SAY: &str = "--print-environment";

/// What the shell sets. Not set when nobody had to ask it.
static ASKED: OnceLock<shell::Asked> = OnceLock::new();

/// Says what this process was given, if that is all it was started for.
pub fn said() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(SAY)) || args.next().is_some() {
        return false;
    }
    shell::say();
    true
}

/// Asks the user's shell what it sets, if openAE wasn't given that. Call it
/// once, as openAE starts.
pub fn begin() {
    if let Some(asked) = shell::ask() {
        let _ = ASKED.set(asked);
    }
}

/// The variable `name`, as a program in the user's terminal has it. May wait
/// for the shell, so not for the UI thread.
pub fn var_os(name: &str) -> Option<OsString> {
    from_shell()
        .and_then(|set| set.get(OsStr::new(name)).cloned())
        .or_else(|| std::env::var_os(name))
}

/// Gives `command` what the user's shell sets. What it is told itself before
/// or after this still counts.
pub fn apply(command: &mut Command) {
    let Some(set) = from_shell() else {
        return;
    };
    let told: Vec<OsString> = command
        .get_envs()
        .map(|(name, _)| name.to_owned())
        .collect();
    command.envs(set.iter().filter(|(name, _)| !told.contains(name)));
}

fn from_shell() -> Option<&'static HashMap<OsString, OsString>> {
    ASKED.get().map(shell::Asked::wait)
}

#[cfg(unix)]
mod shell {
    use std::collections::HashMap;
    use std::ffi::{OsStr, OsString};
    use std::io::{Read as _, Write as _};
    use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    /// How long the shell may take. Some set up a lot.
    const LONGEST: Duration = Duration::from_secs(10);
    const LOOK: Duration = Duration::from_millis(10);

    /// Stands before and after the variables: shells print other things too.
    const MARK: &[u8] = b"\0openae-environment\0";

    /// Names the program the shell starts.
    const PROGRAM: &str = "OPENAE_PROGRAM";

    /// These belong to that shell, not to what it sets.
    const ITS_OWN: &[&str] = &["_", "PWD", "OLDPWD", "SHLVL", "TERM", PROGRAM];

    type Set = HashMap<OsString, OsString>;

    /// A shell that was asked.
    pub(super) struct Asked(Arc<OnceLock<Set>>);

    impl Asked {
        /// What it sets, once it has said so.
        pub(super) fn wait(&self) -> &Set {
            self.0.wait()
        }
    }

    pub(super) fn say() {
        let mut said = MARK.to_vec();
        for (name, value) in std::env::vars_os() {
            said.extend_from_slice(name.as_bytes());
            said.push(b'=');
            said.extend_from_slice(value.as_bytes());
            said.push(0);
        }
        said.extend_from_slice(MARK);
        let _ = std::io::stdout().write_all(&said);
    }

    pub(super) fn ask() -> Option<Asked> {
        // Every terminal sets this, and nothing that opens a program from the
        // desktop does.
        if std::env::var_os("TERM").is_some() {
            return None;
        }
        let answer = Arc::new(OnceLock::new());
        let asked = Asked(answer.clone());
        std::thread::Builder::new()
            .name("openae-user-env".to_owned())
            .spawn(move || {
                let set = run().unwrap_or_else(|why| {
                    crate::log::warn("app", format_args!("the shell's variables: {why}"));
                    Set::new()
                });
                let _ = answer.set(set);
            })
            .ok()?;
        Some(asked)
    }

    fn run() -> Result<Set, String> {
        let words = |error: std::io::Error| error.to_string();
        let own = std::env::current_exe().map_err(words)?;
        let usual = if cfg!(target_os = "macos") {
            "/bin/zsh"
        } else {
            "/bin/sh"
        };
        let shell = std::env::var_os("SHELL").unwrap_or_else(|| usual.into());
        // A login shell that takes commands reads all of the user's files.
        let mut asked = Command::new(shell);
        // SAFETY: `setsid` may be called between fork and exec, and nothing
        // else is done there.
        unsafe {
            // In a session of its own it has no terminal to take over. One
            // that openAE is in would be stopped by that, and openAE with it.
            asked.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = asked
            .args(["-l", "-i", "-c"])
            .arg(format!("\"${PROGRAM}\" {}", super::SAY))
            .env(PROGRAM, own)
            .current_dir(std::env::var_os("HOME").unwrap_or_else(|| "/".into()))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(words)?;
        let mut out = child.stdout.take().ok_or("it has no output")?;
        let reader = std::thread::spawn(move || {
            // Something the user's files start may keep the pipe open, so
            // this ends with the second mark.
            let (mut said, mut piece) = (Vec::new(), [0; 4096]);
            while let Ok(read) = out.read(&mut piece) {
                said.extend_from_slice(&piece[..read]);
                if read == 0 || between_marks(&said).is_some() {
                    break;
                }
            }
            said
        });
        let until = Instant::now() + LONGEST;
        while !reader.is_finished() && Instant::now() < until {
            std::thread::sleep(LOOK);
        }
        let done = reader.is_finished();
        crate::process::kill_tree(&mut child);
        if !done {
            return Err(format!("no answer in {} seconds", LONGEST.as_secs()));
        }
        let said = reader.join().map_err(|_| "reading them failed")?;
        read(&said).ok_or_else(|| "the answer has none".to_owned())
    }

    fn between_marks(said: &[u8]) -> Option<&[u8]> {
        let find = |from: &[u8]| from.windows(MARK.len()).position(|part| part == MARK);
        let inside = &said[find(said)? + MARK.len()..];
        Some(&inside[..find(inside)?])
    }

    /// The variables in what the shell printed.
    fn read(said: &[u8]) -> Option<Set> {
        let set = between_marks(said)?
            .split(|byte| *byte == 0)
            .filter_map(|line| {
                let at = line.iter().position(|byte| *byte == b'=')?;
                let (name, value) = (&line[..at], &line[at + 1..]);
                let its_own = ITS_OWN.iter().any(|own| OsStr::new(own).as_bytes() == name);
                (!its_own).then(|| {
                    (
                        OsString::from_vec(name.to_vec()),
                        OsString::from_vec(value.to_vec()),
                    )
                })
            })
            .collect();
        Some(set)
    }
}

/// Windows gives every program the user's variables.
#[cfg(not(unix))]
mod shell {
    use std::collections::HashMap;
    use std::ffi::OsString;

    pub(super) enum Asked {}

    impl Asked {
        pub(super) fn wait(&self) -> &HashMap<OsString, OsString> {
            match *self {}
        }
    }

    pub(super) fn say() {}

    pub(super) fn ask() -> Option<Asked> {
        None
    }
}
