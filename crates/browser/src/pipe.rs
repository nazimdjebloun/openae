//! Starts Chromium with two pipes to talk through. Nothing listens on a
//! port, so no other program can reach the browser.

use std::io::{self, PipeReader, PipeWriter};
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::Arc;

use parking_lot::Mutex;

/// The most of Chromium's error output kept for a failed start.
const MAX_STDERR: usize = 16 * 1024;

/// A running Chromium and the two ends openAE keeps.
pub(crate) struct Started {
    pub(crate) child: Child,
    /// What Chromium reads.
    pub(crate) commands: PipeWriter,
    /// What Chromium writes.
    pub(crate) events: PipeReader,
    /// The last words Chromium wrote to its error stream, keps so a browser
    /// that won't start can say why.
    pub(crate) errors: Arc<Mutex<String>>,
}

/// Reads `stderr` on its own thread into one shared, bounded string.
fn capture(stderr: Option<ChildStderr>) -> Arc<Mutex<String>> {
    let errors = Arc::new(Mutex::new(String::new()));
    let Some(mut stderr) = stderr else {
        return errors;
    };
    let sink = errors.clone();
    let _ = std::thread::Builder::new()
        .name("browser stderr".into())
        .spawn(move || {
            use std::io::Read as _;
            let mut chunk = [0u8; 2048];
            loop {
                match stderr.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        let mut text = sink.lock();
                        let room = MAX_STDERR.saturating_sub(text.len());
                        if room > 0 {
                            let kept = count.min(room);
                            text.push_str(&String::from_utf8_lossy(&chunk[..kept]));
                        }
                    }
                }
            }
        });
    errors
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
        .stderr(Stdio::piped())
        .spawn();
    // Nothing else openAE starts gets them.
    let _ = pass_on(read, false);
    let _ = pass_on(write, false);
    let mut child = child?;
    let errors = capture(child.stderr.take());
    Ok(Started {
        child,
        commands,
        events,
        errors,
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
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"exec "$0" "$@" 3<&0 4>&1 0</dev/null 1>/dev/null"#)
        .arg(program)
        .args(args)
        .arg("--remote-debugging-pipe")
        .stdin(their_commands)
        .stdout(their_events)
        .stderr(Stdio::piped())
        .spawn()?;
    let errors = capture(child.stderr.take());
    Ok(Started {
        child,
        commands,
        events,
        errors,
    })
}
