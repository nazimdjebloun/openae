//! Asking a Claude Code session something on the side: a copy of it, in a
//! process of its own that stores nothing and has no tools, answers and ends.

use std::io::{Read, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

use super::wire::{text_of, truncate};
use crate::aside::{self, GiveUp, LOOK};
use crate::harness::{HarnessError, SessionSetup};

fn command(directory: &Path, session_id: &str, setup: &SessionSetup) -> Command {
    let mut command = host::process::command("claude");
    command
        .current_dir(directory)
        .arg("--print")
        .arg("--output-format=json")
        .arg(format!("--resume={session_id}"))
        .arg("--fork-session")
        .arg("--no-session-persistence")
        // None of its own, and none of the user's servers.
        .arg("--tools=")
        .arg("--strict-mcp-config")
        // The user's hooks are for their sessions, not for this.
        .arg("--settings={\"disableAllHooks\":true}")
        .arg("--effort=low");
    if let Some(model) = &setup.model
        && !model.model_id.is_empty()
        && model.model_id != "default"
    {
        command.arg(format!("--model={}", model.model_id));
    }
    command
        .env_remove("CLAUDECODE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

pub(super) fn ask(
    directory: &Path,
    session_id: &str,
    setup: &SessionSetup,
    prompt: &str,
    give_up: &GiveUp,
) -> Result<String, HarnessError> {
    let unreachable = |error: std::io::Error| HarnessError::Unreachable(error.to_string());
    let mut child = command(directory, session_id, setup)
        .spawn()
        .map_err(unreachable)?;
    let said = collect(child.stdout.take());
    let complained = collect(child.stderr.take());
    // Dropped after this, which is how it knows that was all.
    let asked = child
        .stdin
        .take()
        .map_or(Ok(()), |mut stdin| stdin.write_all(prompt.as_bytes()));
    let ended = loop {
        match child.try_wait() {
            Ok(Some(_)) => break Ok(()),
            Ok(None) => {}
            Err(error) => break Err(unreachable(error)),
        }
        if let Err(over) = give_up.check() {
            break Err(over);
        }
        std::thread::sleep(LOOK);
    };
    if let Err(error) = ended {
        host::process::kill_tree(&mut child);
        return Err(error);
    }
    let said = said
        .recv_timeout(give_up.left().max(LOOK))
        .unwrap_or_default();
    match read(&said) {
        Some(answer) => answer,
        None => {
            asked.map_err(unreachable)?;
            let complained = complained.recv_timeout(LOOK).unwrap_or_default();
            let last = complained
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty());
            Err(HarnessError::Failed(match last {
                Some(line) => truncate(line.trim(), 200),
                None => "Claude Code gave no answer".to_string(),
            }))
        }
    }
}

/// Everything a pipe says, once it is closed.
fn collect(pipe: Option<impl Read + Send + 'static>) -> crossbeam_channel::Receiver<String> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    if let Some(mut pipe) = pipe {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
        });
    }
    rx
}

/// The answer in what `claude` printed: its result alone, or at the end of
/// everything that happened when the user's settings ask for all of it.
fn read(said: &str) -> Option<Result<String, HarnessError>> {
    let printed: Value = serde_json::from_str(said.trim()).ok()?;
    let is_result = |value: &&Value| text_of(value.get("type")) == Some("result");
    let result = match &printed {
        Value::Array(all) => all.iter().rev().find(is_result)?,
        one => Some(one).filter(is_result)?,
    };
    let text = text_of(result.get("result")).unwrap_or_default();
    if result.get("is_error").and_then(Value::as_bool) == Some(true) || text.is_empty() {
        let why = Some(text)
            .filter(|text| !text.is_empty())
            .or_else(|| text_of(result.pointer("/errors/0")))
            .or_else(|| text_of(result.get("subtype")))
            .unwrap_or("Claude Code gave no answer");
        return Some(Err(HarnessError::Failed(truncate(why, 200))));
    }
    Some(aside::answer(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_or_the_reason_is_read() {
        let one = r#"{"type":"result","subtype":"success","is_error":false,"result":" Done. "}"#;
        assert_eq!(read(one).and_then(Result::ok).as_deref(), Some("Done."));
        let all = format!(r#"[{{"type":"system"}},{one}]"#);
        assert_eq!(read(&all).and_then(Result::ok).as_deref(), Some("Done."));
        let limit = r#"{"type":"result","is_error":true,"result":"You've hit your limit"}"#;
        let why = read(limit).and_then(Result::err).map(|why| why.to_string());
        assert_eq!(why.as_deref(), Some("You've hit your limit"));
        assert!(read("not json").is_none());
    }
}
