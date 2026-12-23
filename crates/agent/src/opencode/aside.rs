//! Asking an OpenCode session something on the side. The server has a call
//! for it: text from the session's context that leaves its history alone.

use serde_json::{Value, json};

use super::wire::text_of;
use super::{OpenCodeHarness, body_text, parse_json, request_error};
use crate::aside::{self, GiveUp, LOOK};
use crate::events::SessionRef;
use crate::harness::HarnessError;

pub(super) fn ask(
    opencode: &OpenCodeHarness,
    session: &SessionRef,
    prompt: &str,
    give_up: &GiveUp,
) -> Result<String, HarnessError> {
    let url = format!(
        "{}/api/session/{}/generate",
        opencode.base, session.provider_session_id
    );
    let mut request = opencode
        .http
        .post(&url)
        .config()
        .timeout_global(Some(give_up.left()))
        .build();
    if let Some(auth) = &opencode.auth {
        request = request.header("Authorization", auth);
    }
    let body = json!({ "prompt": prompt });
    let (tx, rx) = crossbeam_channel::bounded(1);
    // Away from here, so that the wait can end before the answer comes. The
    // server is done with it when it is.
    std::thread::spawn(move || {
        let answered = request.send_json(body).map_err(request_error);
        let _ = tx.send(answered.map(|response| {
            let status = response.status().as_u16();
            (status, body_text(response))
        }));
    });
    let (status, body) = loop {
        match rx.recv_timeout(LOOK) {
            Ok(answered) => break answered?,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => give_up.check()?,
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                return Err(HarnessError::Unreachable("OpenCode went away".to_string()));
            }
        }
    };
    if status >= 400 {
        return Err(match parse_json(&body) {
            Ok(error) => HarnessError::Failed(why(&error, status)),
            Err(_) => HarnessError::Status { status, body },
        });
    }
    aside::answer(text_of(parse_json(&body)?.pointer("/data/text")).unwrap_or_default())
}

/// What went wrong, in the server's words.
fn why(error: &Value, status: u16) -> String {
    text_of(error.get("message"))
        .or_else(|| text_of(error.pointer("/data/message")))
        .map_or_else(|| format!("OpenCode answered {status}"), str::to_string)
}
