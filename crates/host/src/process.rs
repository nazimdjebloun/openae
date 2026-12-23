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
    let path = std::env::var_os("PATH")?;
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
    hide_window(&mut command);
    command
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

/// Ends `child` and the programs it started, and waits for it to be gone.
pub fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let _ = command("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .output();
    }
    let _ = child.kill();
    let _ = child.wait();
}
