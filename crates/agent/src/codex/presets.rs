//! The permission modes openAE offers for Codex.
//!
//! Codex has no single "mode": what it may do comes from an approval
//! policy, who reviews the approvals and a sandbox. These are the useful
//! combinations, the same ones Codex's own clients offer.

use serde_json::{Value, json};

use crate::events::{AgentKindRef, ModeAccess};

/// One combination of approval policy, reviewer and sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Preset {
    /// Works inside the project and asks to go beyond it.
    #[default]
    Workspace,
    /// Reads freely and asks before changing anything.
    Ask,
    /// As [`Preset::Workspace`], with Codex reviewing the approvals.
    AutoReview,
    /// Reads and plans; changes nothing.
    ReadOnly,
    /// No sandbox and no questions.
    FullAccess,
}

impl Preset {
    /// The default first, then from more to less supervised.
    const ALL: [Self; 5] = [
        Self::Workspace,
        Self::Ask,
        Self::AutoReview,
        Self::ReadOnly,
        Self::FullAccess,
    ];

    /// The preset of a stored mode id, or the default for an unknown one.
    pub(super) fn from_mode(id: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|preset| Some(preset.id()) == id)
            .unwrap_or_default()
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Ask => "ask",
            Self::AutoReview => "auto-review",
            Self::ReadOnly => "read-only",
            Self::FullAccess => "full-access",
        }
    }

    pub(super) fn approval(self) -> &'static str {
        match self {
            Self::Workspace | Self::Ask | Self::AutoReview => "on-request",
            Self::ReadOnly | Self::FullAccess => "never",
        }
    }

    /// Always said: some accounts have approvals reviewed automatically
    /// unless told otherwise, and then nobody would be asked.
    pub(super) fn reviewer(self) -> &'static str {
        match self {
            Self::AutoReview => "auto_review",
            _ => "user",
        }
    }

    /// The sandbox as opening a thread names it.
    pub(super) fn sandbox(self) -> &'static str {
        match self {
            Self::Workspace | Self::AutoReview => "workspace-write",
            Self::Ask | Self::ReadOnly => "read-only",
            Self::FullAccess => "danger-full-access",
        }
    }

    /// The same sandbox as starting a turn spells it.
    pub(super) fn sandbox_policy(self) -> Value {
        match self {
            Self::Workspace | Self::AutoReview => json!({
                "type": "workspaceWrite",
                "writableRoots": [],
                "networkAccess": false,
                "excludeTmpdirEnvVar": false,
                "excludeSlashTmp": false
            }),
            Self::Ask | Self::ReadOnly => json!({ "type": "readOnly", "networkAccess": false }),
            Self::FullAccess => json!({ "type": "dangerFullAccess" }),
        }
    }

    fn describe(self) -> (&'static str, &'static str, ModeAccess) {
        match self {
            Self::Workspace => (
                "Work in project",
                "Edits and runs inside the project, asks to go beyond it",
                ModeAccess::Edits,
            ),
            Self::Ask => (
                "Ask first",
                "Reads freely, asks before changing anything",
                ModeAccess::Ask,
            ),
            Self::AutoReview => (
                "Auto review",
                "Codex reviews its own requests instead of asking you",
                ModeAccess::Auto,
            ),
            Self::ReadOnly => (
                "Read only",
                "Reads and plans without changing anything",
                ModeAccess::ReadOnly,
            ),
            Self::FullAccess => (
                "Full access",
                "No sandbox and no questions, anywhere on this computer",
                ModeAccess::Full,
            ),
        }
    }
}

/// The presets Codex accepts here, as the picker's modes, the default first.
/// `profiles` is its answer to `permissionProfile/list` and `requirements`
/// the one to `configRequirements/read`: an organization can rule some out.
/// What Codex doesn't say anything about is offered.
pub(super) fn modes(profiles: Option<&Value>, requirements: Option<&Value>) -> Vec<AgentKindRef> {
    let refused = |sandbox: &str| {
        let id = match sandbox {
            "read-only" => ":read-only",
            "workspace-write" => ":workspace",
            _ => ":danger-full-access",
        };
        profiles
            .and_then(|profiles| profiles.get("data"))
            .and_then(Value::as_array)
            .is_some_and(|profiles| {
                profiles.iter().any(|profile| {
                    profile.get("id").and_then(Value::as_str) == Some(id)
                        && profile.get("allowed").and_then(Value::as_bool) == Some(false)
                })
            })
    };
    let ruled_out = |list: &str, value: &str| {
        requirements
            .and_then(|answer| answer.get("requirements"))
            .and_then(|requirements| requirements.get(list))
            .and_then(Value::as_array)
            .is_some_and(|allowed| !allowed.iter().any(|entry| entry.as_str() == Some(value)))
    };
    let permitted: Vec<Preset> = Preset::ALL
        .into_iter()
        .filter(|preset| {
            !refused(preset.sandbox())
                && !ruled_out("allowedSandboxModes", preset.sandbox())
                && !ruled_out("allowedApprovalPolicies", preset.approval())
        })
        .collect();
    // Codex says itself what is wrong with one it turns down.
    let offered = if permitted.is_empty() {
        Preset::ALL.to_vec()
    } else {
        permitted
    };
    offered
        .into_iter()
        .map(|preset| {
            let (name, description, access) = preset.describe();
            AgentKindRef {
                id: preset.id().to_string(),
                name: name.to_string(),
                description: description.to_string(),
                access: Some(access),
            }
        })
        .collect()
}
