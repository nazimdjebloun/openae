//! Starts Chromium with two pipes to talk through. Nothing listens on a
//! port, so no other program can reach the browser.

use std::io::{self, PipeReader, PipeWriter};
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// A running Chromium and the two ends openAE keeps.
pub(crate) struct Started {
    pub(crate) child: Child,
    /// What Chromium reads.
    pub(crate) commands: PipeWriter,
    /// What Chromium writes.
    pub(crate) events: PipeReader,
}

#[cfg(windows)]
pub(crate) fn start(program: &Path, args: &[String]) -> io::Result<Started> {
    use std::os::windows::io::AsRawHandle as _;

    let (their_commands, commands) = io::pipe()?;
    let (events, their_events) = io::pipe()?;
    let (read, write) = (their_commands.as_raw_handle(), their_events.as_raw_handle());
    pass_on(read, true)?;
    pass_on(write, true)?;
    let mut command = Command::new(program);
    host::process::hide_window(&mut command);
    let child = command
        .args(args)
        .arg("--remote-debugging-pipe")
        .arg(format!(
            "--remote-debugging-io-pipes={},{}",
            read as usize, write as usize
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    // Nothing else openAE starts gets them.
    let _ = pass_on(read, false);
    let _ = pass_on(write, false);
    Ok(Started {
        child: child?,
        commands,
        events,
    })
}

/// Whether programs started from now on inherit `handle`.
#[cfg(windows)]
fn pass_on(handle: std::os::windows::io::RawHandle, on: bool) -> io::Result<()> {
    use windows::Win32::Foundation::{
        HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation,
    };
    let flags = if on {
        HANDLE_FLAG_INHERIT
    } else {
        HANDLE_FLAGS(0)
    };
    // SAFETY: the caller holds the pipe `handle` belongs to open.
    unsafe { SetHandleInformation(HANDLE(handle), HANDLE_FLAG_INHERIT.0, flags) }
        .map_err(io::Error::from)
}

/// Chromium reads its commands from file 3 and writes to file 4. A shell
/// moves the usual input and output there, then becomes Chromium.
#[cfg(unix)]
pub(crate) fn start(program: &Path, args: &[String]) -> io::Result<Started> {
    let (their_commands, commands) = io::pipe()?;
    let (events, their_events) = io::pipe()?;
    let child = Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"exec "$0" "$@" 3<&0 4>&1 0</dev/null 1>/dev/null"#)
        .arg(program)
        .args(args)
        .arg("--remote-debugging-pipe")
        .stdin(their_commands)
        .stdout(their_events)
        .stderr(Stdio::null())
        .spawn()?;
    Ok(Started {
        child,
        commands,
        events,
    })
}
