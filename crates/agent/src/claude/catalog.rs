use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};

use super::wire::{parse_line, text_of};
use crate::events::{AgentKindRef, Catalog, ModeAccess, ModelEfforts, ModelRef};
use crate::harness::HarnessError;

/// How long the one-shot model catalog probe may wait for `initialize`.
const CATALOG_PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Reads an `initialize` control response into the model picker's models.
///
/// The list is exactly what the local `claude` CLI reports for this account
/// and machine; no model names are defined here.
pub fn models_from_initialize(response: &Value) -> Vec<ModelRef> {
    response
        .get("models")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |models| {
            let mut seen = BTreeSet::new();
            models
                .iter()
                .filter_map(|model| {
                    let id = text_of(model.get("value"))
                        .filter(|value| !value.is_empty())
                        .or_else(|| {
                            text_of(model.get("resolvedModel")).filter(|value| !value.is_empty())
                        })?
                        .to_string();
                    let name = text_of(model.get("displayName"))
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&id)
                        .to_string();
                    if !seen.insert(id.clone()) {
                        return None;
                    }
                    Some(ModelRef {
                        provider_id: "anthropic".to_string(),
                        model_id: id,
                        name,
                    })
                })
                .collect()
        })
}

/// The effort levels the same response lists for each model that has them.
pub fn efforts_from_initialize(response: &Value) -> Vec<ModelEfforts> {
    let Some(models) = response.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter(|model| model.get("supportsEffort").and_then(Value::as_bool) != Some(false))
        .filter_map(|model| {
            let id = text_of(model.get("value"))
                .filter(|value| !value.is_empty())
                .or_else(|| text_of(model.get("resolvedModel")))?;
            let levels: Vec<String> = model
                .get("supportedEffortLevels")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            (!levels.is_empty()).then(|| ModelEfforts {
                provider_id: "anthropic".to_string(),
                model_id: id.to_string(),
                levels,
                default: None,
            })
        })
        .collect()
}

/// Everything the pickers offer, from an `initialize` response.
pub(super) fn catalog_from_initialize(response: &Value) -> Catalog {
    let models = models_from_initialize(response);
    Catalog {
        agents: agent_modes(),
        // Claude lists "no choice" as a model of its own.
        default_model: models
            .iter()
            .find(|model| model.model_id == "default")
            .cloned(),
        models,
        efforts: efforts_from_initialize(response),
    }
}

/// Asks a short-lived `claude` process for its `initialize` catalog without
/// creating a persisted session, so the picker has real models before the
/// first chat starts.
pub(super) fn fetch_catalog(directory: Option<&Path>) -> Result<Catalog, HarnessError> {
    let mut command = host::process::command("claude");
    command
        .arg("--output-format")
        .arg("stream-json")
        .arg("--verbose")
        .arg("--input-format")
        .arg("stream-json")
        .arg("--permission-prompt-tool")
        .arg("stdio")
        .arg("--permission-mode")
        .arg("default")
        .arg("--no-session-persistence");
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    command
        .env_remove("CLAUDECODE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|error| HarnessError::Unreachable(format!("failed to start claude: {error}")))?;
    let request = json!({
        "type": "control_request",
        "request_id": "req_catalog",
        "request": { "subtype": "initialize", "hooks": null }
    });
    let write_result = (|| -> Result<(), HarnessError> {
        let stdin = child
            .stdin
            .as_mut()
            .ok_or_else(|| HarnessError::Unreachable("claude opened no stdin".to_string()))?;
        let mut line = serde_json::to_string(&request)
            .map_err(|error| HarnessError::BadResponse(error.to_string()))?;
        line.push('\n');
        stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|error| {
                HarnessError::Unreachable(format!("failed to write to claude: {error}"))
            })
    })();
    if let Err(error) = write_result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(HarnessError::Unreachable(
            "claude opened no stdout".to_string(),
        ));
    };
    let (tx, rx) = crossbeam_channel::bounded(1);
    let reader = std::thread::Builder::new()
        .name("openae-agent-claude-catalog".to_string())
        .spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else {
                    break;
                };
                let Some(message) = parse_line(&line) else {
                    continue;
                };
                if text_of(message.get("type")) != Some("control_response") {
                    continue;
                }
                let response = message.get("response").unwrap_or(&Value::Null);
                if text_of(response.get("subtype")) != Some("success") {
                    continue;
                }
                let data = response.get("response").cloned().unwrap_or(Value::Null);
                let _ = tx.send(data);
                return;
            }
        });
    let outcome = match reader {
        Ok(handle) => {
            let received = rx.recv_timeout(CATALOG_PROBE_TIMEOUT).map_err(|error| {
                HarnessError::Unreachable(format!("Claude catalog probe did not answer: {error}"))
            });
            let _ = child.kill();
            let _ = child.wait();
            let _ = handle.join();
            received
        }
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(HarnessError::Unreachable(format!(
                "failed to start the Claude catalog reader: {error}"
            )))
        }
    };
    let response = outcome?;
    let catalog = catalog_from_initialize(&response);
    if catalog.models.is_empty() {
        return Err(HarnessError::BadResponse(
            "Claude reported no models".to_string(),
        ));
    }
    Ok(catalog)
}

/// Claude Code's permission modes, the default first. Running with every
/// check off is not offered: the CLI only allows it when it was started
/// with a flag that says so for the whole session.
const MODES: [(&str, &str, &str, ModeAccess); 5] = [
    (
        "default",
        "Ask first",
        "Asks before edits and commands that aren't already allowed",
        ModeAccess::Ask,
    ),
    (
        "acceptEdits",
        "Accept edits",
        "Edits files freely, asks before other commands",
        ModeAccess::Edits,
    ),
    (
        "auto",
        "Auto",
        "Approves safe actions itself and blocks risky ones",
        ModeAccess::Auto,
    ),
    (
        "plan",
        "Plan",
        "Reads and plans without changing anything",
        ModeAccess::ReadOnly,
    ),
    (
        "dontAsk",
        "Don't ask",
        "Never asks; anything not already allowed is refused",
        ModeAccess::ReadOnly,
    ),
];

pub(super) fn agent_modes() -> Vec<AgentKindRef> {
    MODES
        .into_iter()
        .map(|(id, name, description, access)| AgentKindRef {
            id: id.to_string(),
            name: name.to_string(),
            description: description.to_string(),
            access: Some(access),
        })
        .collect()
}

/// Whether `id` is a mode openAE may start a session with.
pub(super) fn is_mode(id: &str) -> bool {
    MODES.iter().any(|(mode, ..)| *mode == id)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::models_from_initialize;

    #[test]
    fn initialize_models_keep_every_model_the_cli_reports() {
        let response = json!({
            "models": [
                {"value": "model-a", "resolvedModel": "resolved-a", "displayName": "Model A"},
                {"value": "model-b", "resolvedModel": "resolved-b", "displayName": "Model B"},
                {"value": "model-a", "resolvedModel": "resolved-a", "displayName": "Model A"},
                {"resolvedModel": "resolved-c", "displayName": "Model C"}
            ]
        });
        let models = models_from_initialize(&response);
        let ids: Vec<&str> = models.iter().map(|model| model.model_id.as_str()).collect();
        assert_eq!(ids, vec!["model-a", "model-b", "resolved-c"]);
        assert_eq!(models[0].name, "Model A");
        assert_eq!(models[1].name, "Model B");
        assert_eq!(models[2].name, "Model C");
    }
}
