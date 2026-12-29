//! Running an agent's program to its end, with a limit on how long it takes.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use parking_lot::Mutex;

/// How long to wait for the rest of the output once the program ended. Not
/// forever: an updater may leave a service behind that holds the pipe open.
const LAST_OUTPUT: Duration = Duration::from_secs(2);

/// What a program printed, and whether it ended well.
pub(crate) struct Said {
    pub(crate) success: bool,
    pub(crate) stdout: String,
    stderr: String,
}

impl Said {
    /// The end of what it printed, for an error message.
    pub(crate) fn last_words(&self) -> String {
        const LINES: usize = 4;
        let text = if self.stderr.trim().is_empty() {
            &self.stdout
        } else {
            &self.stderr
        };
        // Installers draw boxes and bars around their words.
        let lines: Vec<&str> = text
            .lines()
            .map(|line| line.trim_matches(|c: char| c.is_whitespace() || !c.is_ascii()))
            .filter(|line| !line.is_empty())
            .collect();
        if lines.is_empty() {
            return "it printed nothing.".to_owned();
        }
        lines[lines.len().saturating_sub(LINES)..].join(" ")
    }
}

/// Runs `program` with `args` and waits for it, at most `limit`.
pub(crate) fn run(program: &Path, args: &[&str], limit: Duration) -> Result<Said, String> {
    let mut command = Command::new(program);
    host::process::prepare(&mut command);
    let mut child = command
        .args(args)
        .env("NO_COLOR", "1")
        .env("CODEX_NON_INTERACTIVE", "1")
        .env_remove("CLAUDECODE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Couldn't start {}: {error}", program.display()))?;
    let stdout = child.stdout.take().map(collect);
    let stderr = child.stderr.take().map(collect);
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                host::process::kill_tree(&mut child);
                return Err(format!(
                    "{} took longer than {} minutes and was stopped.",
                    program.display(),
                    limit.as_secs().div_ceil(60)
                ));
            }
            Err(error) => {
                host::process::kill_tree(&mut child);
                return Err(format!("Couldn't wait for {}: {error}", program.display()));
            }
        }
    };
    Ok(Said {
        success: status.success(),
        stdout: finish(stdout),
        stderr: finish(stderr),
    })
}

type Collected = (Arc<Mutex<Vec<u8>>>, Receiver<()>);

/// Reads `pipe` to its end on a thread of its own.
fn collect(mut pipe: impl Read + Send + 'static) -> Collected {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let (ended, end) = crossbeam_channel::bounded(1);
    let into = bytes.clone();
    std::thread::spawn(move || {
        let mut chunk = [0; 4096];
        while let Ok(count) = pipe.read(&mut chunk) {
            if count == 0 {
                break;
            }
            into.lock().extend_from_slice(&chunk[..count]);
        }
        let _ = ended.send(());
    });
    (bytes, end)
}

fn finish(collected: Option<Collected>) -> String {
    let Some((bytes, end)) = collected else {
        return String::new();
    };
    let _ = end.recv_timeout(LAST_OUTPUT);
    without_escapes(&String::from_utf8_lossy(&bytes.lock()))
}

/// `text` without the codes that color a terminal or move its cursor.
fn without_escapes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            // A bar redrawn in place starts its line over.
            plain.push(if c == '\r' { '\n' } else { c });
            continue;
        }
        if chars.next() == Some('[') {
            // The code ends with a letter or one of a few signs.
            for c in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&c) {
                    break;
                }
            }
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(success: bool, stdout: &str, stderr: &str) -> Said {
        Said {
            success,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        }
    }

    #[test]
    fn last_words_use_stderr_when_there_is_any() {
        let out = said(false, "stdout line", "error one\nerror two\n");
        assert_eq!(out.last_words(), "error one error two");
    }

    #[test]
    fn last_words_fallback_to_stdout_and_keep_only_the_end() {
        let out = said(true, "one\ntwo\nthree\nfour\nfive\n", "   \n");
        assert_eq!(out.last_words(), "two three four five");
    }

    #[test]
    fn last_words_drop_box_drawing_and_blank_lines() {
        let out = said(false, "", "╭────────╮\n│ failed │\n╰────────╯\n");
        let words = out.last_words();
        assert!(words.contains("failed"), "{words}");
        assert!(words.is_ascii(), "{words}");

        assert_eq!(said(false, "", "").last_words(), "it printed nothing.");
        assert_eq!(said(false, "", "\n\n").last_words(), "it printed nothing.");
    }

    #[test]
    fn terminal_escapes_are_dropped_and_carriage_returns_break_lines() {
        assert_eq!(without_escapes("\u{1b}[32mgreen\u{1b}[0m"), "green");
        assert_eq!(
            without_escapes("progress 10%\rprogress 100%"),
            "progress 10%\nprogress 100%"
        );
        assert_eq!(without_escapes("plain text"), "plain text");
        // An unfinished escape at the end doesn't panic.
        assert_eq!(without_escapes("tail\u{1b}["), "tail");
        assert_eq!(without_escapes("tail\u{1b}"), "tail");
    }
}
