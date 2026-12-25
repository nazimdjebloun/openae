//! What is running in a shell: asked before closing a terminal, and shown to
//! agents.

use alacritty_terminal::tty::Pty;

/// The shell of a session, to look for what it runs.
pub(crate) struct ShellProcess {
    pid: u32,
    /// The pseudoterminal, which knows whose turn it is.
    #[cfg(unix)]
    terminal: std::fs::File,
}

#[cfg(windows)]
impl ShellProcess {
    pub(crate) fn of(pty: &Pty) -> Option<Self> {
        let pid = pty.child_watcher().pid()?.get();
        Some(Self { pid })
    }

    /// The newest program the shell started that still runs.
    pub(crate) fn running(&self) -> Option<String> {
        let process = processes()
            .into_iter()
            .rfind(|process| process.parent == self.pid && !is_console_host(&process.name))?;
        let name = &process.name;
        Some(
            name.strip_suffix(".exe")
                .or_else(|| name.strip_suffix(".EXE"))
                .unwrap_or(name)
                .to_owned(),
        )
    }
}

/// Makes Ctrl+C work in shells started from now on. A program started in its
/// own process group, as launchers often do, ignores Ctrl+C, and passes that
/// on to everything it starts.
#[cfg(windows)]
pub(crate) fn let_ctrl_c_through() {
    // SAFETY: a null handler changes only this process's inherited flag.
    let _ = unsafe { windows::Win32::System::Console::SetConsoleCtrlHandler(None, false) };
}

/// Only Windows passes a Ctrl+C setting on to shells.
#[cfg(not(windows))]
pub(crate) fn let_ctrl_c_through() {}

/// Windows' own helper for console programs, not something the user ran.
#[cfg(windows)]
fn is_console_host(name: &str) -> bool {
    name.eq_ignore_ascii_case("conhost.exe") || name.eq_ignore_ascii_case("OpenConsole.exe")
}

#[cfg(windows)]
struct Process {
    parent: u32,
    name: String,
}

/// Every process on the machine.
#[cfg(windows)]
fn processes() -> Vec<Process> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    let mut found = Vec::new();
    // SAFETY: takes no pointers; the handle is closed below.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return found;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..Default::default()
    };
    // SAFETY: `snapshot` is open and `entry` is a sized, writable entry.
    let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) }.is_ok();
    while more {
        let length = entry
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szExeFile.len());
        found.push(Process {
            parent: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..length]),
        });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &raw mut entry) }.is_ok();
    }
    // SAFETY: opened above and not used again.
    let _ = unsafe { CloseHandle(snapshot) };
    found
}

#[cfg(unix)]
impl ShellProcess {
    pub(crate) fn of(pty: &Pty) -> Option<Self> {
        Some(Self {
            pid: pty.child().id(),
            terminal: pty.file().try_clone().ok()?,
        })
    }

    /// The program in the foreground, when it isn't the shell.
    pub(crate) fn running(&self) -> Option<String> {
        use std::os::fd::AsRawFd as _;
        // SAFETY: the descriptor stays open as long as `self.terminal`.
        let group = unsafe { libc::tcgetpgrp(self.terminal.as_raw_fd()) };
        let group = u32::try_from(group).ok().filter(|group| *group != 0)?;
        if group == self.pid {
            return None;
        }
        let both = format!("{group},{}", self.pid);
        let output = std::process::Command::new("ps")
            .args(["-o", "pid=,ppid=,comm=", "-p", &both])
            .output()
            .ok()?;
        let listed = String::from_utf8_lossy(&output.stdout);
        let programs: Vec<(u32, u32, &str)> = listed.lines().filter_map(program).collect();
        let of = |pid: u32| programs.iter().find(|(other, ..)| *other == pid);
        let Some((_, parent, name)) = of(group) else {
            return Some("a program".to_owned());
        };
        // A Mac's `login` starts the shell and stays above it, so there the
        // shell itself is what `login` started.
        let by_login = of(self.pid).is_some_and(|(.., name)| *name == "login");
        (!by_login || *parent != self.pid).then(|| (*name).to_owned())
    }
}

/// A line of `ps`: a process, its parent, and its program's name.
#[cfg(unix)]
fn program(line: &str) -> Option<(u32, u32, &str)> {
    let (pid, rest) = line.trim().split_once(char::is_whitespace)?;
    let (parent, path) = rest.trim_start().split_once(char::is_whitespace)?;
    let name = path.trim().rsplit('/').next()?;
    Some((pid.parse().ok()?, parent.parse().ok()?, name))
}
