//! Launching the command-line programs openAE drives.
//!
//! `Command::new("tool")` on Windows only finds `tool.exe`, while many of
//! these tools install as `tool.cmd` shims. [`command`] looks a program up
//! the way a shell does and runs it by its full path, so a tool that is
//! reported as installed is also one openAE can start.

use std::path::PathBuf;
use std::process::{Child, Command};

/// The endings a program may have on Windows, the real executable first: a
/// `.exe` anywhere on `PATH` wins over a script shim.
#[cfg(windows)]
const ENDINGS: [&str; 4] = [".exe", ".com", ".cmd", ".bat"];
#[cfg(not(windows))]
const ENDINGS: [&str; 1] = [""];

/// Where `program` is on `PATH`, without starting it.
pub fn find_program(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    ENDINGS.iter().find_map(|ending| {
        let name = format!("{program}{ending}");
        std::env::split_paths(&path)
            .map(|dir| dir.join(&name))
            .find(|candidate| is_runnable(candidate))
    })
}

fn is_runnable(path: &std::path::Path) -> bool {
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
