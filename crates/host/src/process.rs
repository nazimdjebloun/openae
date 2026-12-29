//! Launching the command-line programs openAE drives.
//!
//! `Command::new("tool")` on Windows only finds `tool.exe`, while many of
//! these tools install as `tool.cmd` shims. [`command`] looks a program up
//! the way a shell does and runs it by its full path, so a tool that is
//! reported as installed is also one openAE can start.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::SystemTime;

/// The endings a program may have on Windows, the real executable first
/// within one folder.
#[cfg(windows)]
const ENDINGS: [&str; 4] = [".exe", ".com", ".cmd", ".bat"];
#[cfg(not(windows))]
const ENDINGS: [&str; 1] = [""];

/// Where `program` is on `PATH`, without starting it: the first folder that
/// has it wins, so openAE runs the same copy the user's terminal does.
pub fn find_program(program: &str) -> Option<PathBuf> {
    let path = crate::user_env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        ENDINGS
            .iter()
            .map(|ending| dir.join(format!("{program}{ending}")))
            .find(|candidate| is_runnable(candidate))
            .map(|found| behind_shim(&found).unwrap_or(found))
    })
}

/// The `.exe` a package manager's `.cmd` shim starts, when that is all the
/// shim does. Starting it directly leaves no `cmd.exe` in between.
#[cfg(windows)]
fn behind_shim(shim: &Path) -> Option<PathBuf> {
    /// Shims are a few lines; anything longer is a script of its own.
    const MAX_SHIM: u64 = 8 * 1024;
    let script = shim
        .extension()
        .is_some_and(|ending| ending.eq_ignore_ascii_case("cmd"));
    if !script || std::fs::metadata(shim).ok()?.len() > MAX_SHIM {
        return None;
    }
    let text = std::fs::read_to_string(shim).ok()?;
    // One that runs a script through node needs all its lines.
    if text.contains("node.exe") {
        return None;
    }
    let dir = shim.parent()?;
    text.split('"').find_map(|quoted| {
        let inside = quoted
            .strip_prefix("%dp0%")
            .or_else(|| quoted.strip_prefix("%~dp0"))?
            .trim_start_matches('\\');
        if !inside.to_ascii_lowercase().ends_with(".exe") {
            return None;
        }
        let target = std::path::absolute(dir.join(inside)).ok()?;
        is_runnable(&target).then_some(target)
    })
}

#[cfg(not(windows))]
fn behind_shim(_: &Path) -> Option<PathBuf> {
    None
}

/// Tells one installed version of a program from the next without starting
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramStamp {
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
}

/// The stamp of `program` as it is on `PATH` now.
pub fn program_stamp(program: &str) -> Option<ProgramStamp> {
    let path = find_program(program)?;
    let meta = std::fs::metadata(&path).ok()?;
    Some(ProgramStamp {
        path,
        size: meta.len(),
        modified: meta.modified().ok(),
    })
}

fn is_runnable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// A command for `program`, resolved on `PATH`, that opens no console
/// window. When the program can't be found the bare name is kept, so
/// starting it fails with the system's own "not found".
pub fn command(program: &str) -> Command {
    let mut command = match find_program(program) {
        Some(path) => Command::new(path),
        None => Command::new(program),
    };
    prepare(&mut command);
    command
}

/// Sets `command` up as every program openAE starts is: without a console
/// window, and with what the user's shell sets.
pub fn prepare(command: &mut Command) {
    hide_window(command);
    crate::user_env::apply(command);
}

/// Runs `command` without opening a console window on Windows.
pub fn hide_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        /// `CREATE_NO_WINDOW`.
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
    }
}

/// Whether the process with this id runs.
pub fn is_running(pid: u64) -> bool {
    #[cfg(windows)]
    {
        command("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .is_ok_and(|found| {
                String::from_utf8_lossy(&found.stdout).contains(&format!("\"{pid}\""))
            })
    }
    #[cfg(not(windows))]
    {
        command("kill")
            .args(["-0", &pid.to_string()])
            .output()
            .is_ok_and(|found| found.status.success())
    }
}

/// Ends `child` and the programs it started, and waits for it to be gone. One
/// whose own parent has ended already belongs to nobody, and is left alone.
pub fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let _ = command("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .output();
    }
    // One that has ended has given up its programs and its number.
    #[cfg(unix)]
    if matches!(child.try_wait(), Ok(None)) {
        tree::kill(child.id());
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Lets openAE have as many files, pipes and terminals open as the system
/// allows. A program opened from the Finder starts with 256.
pub fn raise_file_limit() {
    #[cfg(unix)]
    {
        /// What macOS takes at most, whatever it says the limit is.
        const MOST: libc::rlim_t = 10_240;
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is ours to write in.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) } != 0 {
            return;
        }
        let wanted = limit.rlim_max.min(MOST);
        if limit.rlim_cur < wanted {
            limit.rlim_cur = wanted;
            // SAFETY: only reads `limit`.
            unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) };
        }
    }
}

/// Ending a program with all it started, which only Windows has a tool for.
#[cfg(unix)]
mod tree {
    use std::collections::BTreeSet;
    use std::process::{Command, Stdio};

    /// How often it is looked for programs started meanwhile.
    const ROUNDS: usize = 6;

    /// Ends the process `root`, which is running, and all below it.
    ///
    /// Each is halted before it is ended: a program whose child is gone would
    /// start another, and one whose parent is gone couldn't be found.
    pub(super) fn kill(root: u32) {
        let mut halted = BTreeSet::from([root]);
        signal(root, libc::SIGSTOP);
        for _ in 0..ROUNDS {
            let new: Vec<u32> = below(&halted, &processes())
                .difference(&halted)
                .copied()
                .collect();
            if new.is_empty() {
                break;
            }
            for pid in new {
                signal(pid, libc::SIGSTOP);
                halted.insert(pid);
            }
        }
        for pid in halted {
            signal(pid, libc::SIGKILL);
        }
    }

    /// Every process below one of `roots`, given the parent of each.
    fn below(roots: &BTreeSet<u32>, processes: &[(u32, u32)]) -> BTreeSet<u32> {
        let mut found = roots.clone();
        loop {
            let before = found.len();
            for (pid, parent) in processes {
                if found.contains(parent) {
                    found.insert(*pid);
                }
            }
            if found.len() == before {
                return found;
            }
        }
    }

    /// Every process on the machine, with its parent.
    fn processes() -> Vec<(u32, u32)> {
        let listed = Command::new("ps")
            .args(["-A", "-o", "pid=", "-o", "ppid="])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let listed = match listed {
            Ok(listed) => listed.stdout,
            Err(error) => {
                crate::log::warn("process", format_args!("couldn't list programs: {error}"));
                return Vec::new();
            }
        };
        String::from_utf8_lossy(&listed)
            .lines()
            .filter_map(|line| {
                let mut numbers = line.split_whitespace().map(|word| word.parse().ok());
                Some((numbers.next()??, numbers.next()??))
            })
            .collect()
    }

    fn signal(pid: u32, signal: libc::c_int) {
        // 0 and 1 would mean openAE's own group, and the system.
        if let Some(pid) = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 1) {
            // SAFETY: takes plain numbers.
            unsafe { libc::kill(pid, signal) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_is_found_and_stamped_consistently() {
        let path = find_program("git").expect("git is on PATH");
        assert!(path.is_file(), "{}", path.display());
        let one = program_stamp("git").expect("stamp").clone();
        let two = program_stamp("git").expect("stamp");
        assert_eq!(one, two);
    }

    #[test]
    fn a_missing_program_has_no_stamp() {
        assert_eq!(program_stamp("this-program-does-not-exist-openae"), None);
        let command = command("this-program-does-not-exist-openae");
        assert_eq!(
            command.get_program(),
            std::ffi::OsStr::new("this-program-does-not-exist-openae")
        );
    }

    #[test]
    fn a_running_process_is_seen_and_an_impossible_one_is_not() {
        let own = u64::from(std::process::id());
        assert!(is_running(own));
        assert!(!is_running(u64::MAX));
    }

    fn sleeper() -> Child {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/C", "ping", "-n", "30", "127.0.0.1"]);
            command
        } else {
            let mut command = Command::new("sh");
            command.args(["-c", "sleep 30"]);
            command
        };
        hide_window(&mut command);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("a sleeper")
    }

    #[test]
    fn killing_a_child_tree_ends_and_reaps_it() {
        let mut child = sleeper();
        assert!(child.id() > 0);
        kill_tree(&mut child);
        let status = child.try_wait().expect("wait");
        assert!(status.is_some(), "the child was not reaped");
    }
}
