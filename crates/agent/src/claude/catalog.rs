use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read as _, Write};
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
pub(super) fn catalog_from_initialize(response: &Value, modes: Vec<AgentKindRef>) -> Catalog {
    let models = models_from_initialize(response);
    Catalog {
        agents: modes,
        default_agent: None,
        permissions: Vec::new(),
        // Claude lists "no choice" as a model of its own.
        default_model: models
            .iter()
            .find(|model| model.model_id == "default")
            .cloned(),
        models,
        efforts: efforts_from_initialize(response),
        windows: Vec::new(),
    }
}

/// Asks a short-lived `claude` process for its `initialize` catalog without
/// creating a persisted session, so the picker has real models before the
/// first chat starts.
pub(super) fn fetch_catalog(
    directory: Option<&Path>,
    modes: Vec<AgentKindRef>,
) -> Result<Catalog, HarnessError> {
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
    command.current_dir(directory.map_or_else(host::no_project::folder, Path::to_path_buf));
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
    let catalog = catalog_from_initialize(&response, modes);
    if catalog.models.is_empty() {
        return Err(HarnessError::BadResponse(
            "Claude reported no models".to_string(),
        ));
    }
    Ok(catalog)
}

/// How long `claude --help` may take.
const HELP_TIMEOUT: Duration = Duration::from_secs(20);

/// The mode with every check off.
const ALLOW_ALL: &str = "bypassPermissions";

/// Permission modes openAE has words for, the default first. Which of them
/// are offered is up to the installed `claude` ([`ModeOffer::read`]).
const KNOWN_MODES: [(&str, &str, &str, ModeAccess); 6] = [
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
        ALLOW_ALL,
        "Allow all",
        "Edits and runs anything without asking",
        ModeAccess::Full,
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

/// The permission modes the installed `claude` takes. It lists them only in
/// its help.
#[derive(Debug, Clone)]
pub(super) struct ModeOffer {
    ids: Vec<String>,
    /// It has a flag that lets a session switch to [`ALLOW_ALL`] later on.
    allow_all_flag: bool,
}

impl Default for ModeOffer {
    /// What every `claude` openAE works with has, for when it can't be
    /// asked.
    fn default() -> Self {
        let modes = KNOWN_MODES.into_iter().map(|(id, ..)| id);
        Self {
            ids: modes
                .filter(|id| *id != ALLOW_ALL)
                .map(str::to_string)
                .collect(),
            allow_all_flag: false,
        }
    }
}

impl ModeOffer {
    /// Asks the installed `claude`.
    pub(super) fn read() -> Result<Self, HarnessError> {
        let mut offer = Self::from_help(&help()?).ok_or_else(|| {
            HarnessError::BadResponse("claude --help names no permission modes".to_string())
        })?;
        // It ends at once when it is started that way as root.
        if is_root() {
            offer.ids.retain(|id| id != ALLOW_ALL);
            offer.allow_all_flag = false;
        }
        Ok(offer)
    }

    /// The modes in the text of `claude --help`, which has them as
    /// `--permission-mode <mode> ... (choices: "acceptEdits", ...)`, broken
    /// over lines wherever they end.
    fn from_help(help: &str) -> Option<Self> {
        let (_, option) = help.split_once("--permission-mode")?;
        let end = option.find("\n  -").unwrap_or(option.len());
        let (_, choices) = option[..end].split_once("choices:")?;
        let choices = choices.split(')').next()?;
        let mut ids: Vec<String> = Vec::new();
        for id in choices.split('"').skip(1).step_by(2) {
            // The newer name for the same mode; what a session reports is
            // still called "default" here.
            let id = if id == "manual" { "default" } else { id };
            if !id.is_empty() && !ids.iter().any(|known| known == id) {
                ids.push(id.to_string());
            }
        }
        (!ids.is_empty()).then(|| Self {
            ids,
            allow_all_flag: help.contains("--allow-dangerously-skip-permissions"),
        })
    }

    /// Whether a session can be started in mode `id`.
    pub(super) fn has(&self, id: &str) -> bool {
        self.ids.iter().any(|known| known == id)
    }

    /// Whether a session has to be told at its start that it may be switched
    /// to the mode with every check off. Being told changes nothing by
    /// itself.
    pub(super) fn needs_allow_all_flag(&self) -> bool {
        self.allow_all_flag && self.has(ALLOW_ALL)
    }

    /// The modes for the picker: those openAE knows in its own order, then
    /// any newer ones under the name `claude` gives them.
    pub(super) fn modes(&self) -> Vec<AgentKindRef> {
        let known = KNOWN_MODES.into_iter().filter(|(id, ..)| self.has(id)).map(
            |(id, name, description, access)| AgentKindRef {
                id: id.to_string(),
                name: name.to_string(),
                description: description.to_string(),
                access: Some(access),
            },
        );
        let newer = self
            .ids
            .iter()
            .filter(|id| !KNOWN_MODES.iter().any(|(known, ..)| known == id))
            .map(|id| AgentKindRef {
                id: id.clone(),
                name: spelled_out(id),
                description: String::new(),
                access: None,
            });
        known.chain(newer).collect()
    }
}

/// `acceptEdits` as "Accept edits".
fn spelled_out(id: &str) -> String {
    let mut name = String::new();
    for (index, letter) in id.chars().enumerate() {
        if index == 0 {
            name.extend(letter.to_uppercase());
        } else if letter.is_uppercase() {
            name.push(' ');
            name.extend(letter.to_lowercase());
        } else {
            name.push(letter);
        }
    }
    name
}

/// The text of `claude --help`.
fn help() -> Result<String, HarnessError> {
    let mut child = host::process::command("claude")
        .arg("--help")
        .env_remove("CLAUDECODE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| HarnessError::Unreachable(format!("failed to start claude: {error}")))?;
    let stdout = child.stdout.take();
    let (tx, rx) = crossbeam_channel::bounded(1);
    let reader = std::thread::Builder::new()
        .name("openae-agent-claude-help".to_string())
        .spawn(move || {
            let mut text = String::new();
            if let Some(mut stdout) = stdout {
                let _ = stdout.read_to_string(&mut text);
            }
            let _ = tx.send(text);
        });
    let text = match reader {
        Ok(_) => rx.recv_timeout(HELP_TIMEOUT).map_err(|error| {
            HarnessError::Unreachable(format!("claude --help did not answer: {error}"))
        }),
        Err(error) => Err(HarnessError::Unreachable(format!(
            "failed to start the Claude help reader: {error}"
        ))),
    };
    let _ = child.kill();
    let _ = child.wait();
    text
}

/// Whether openAE runs as root, on systems that have one.
fn is_root() -> bool {
    cfg!(unix)
        && host::process::command("id")
            .arg("-u")
            .output()
            .is_ok_and(|output| output.stdout.trim_ascii() == b"0")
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
