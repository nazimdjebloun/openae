//! The permission modes openAE offers for Codex.
//!
//! Codex has no single "mode": what it may do comes from an approval
//! policy, who reviews the approvals and a sandbox. These are the useful
//! combinations, the same ones Codex's own clients offer.

use serde_json::{Map, Value, json};

use crate::events::{AgentKindRef, ModeAccess};

const READ_ONLY_PROFILE: &str = ":read-only";
const WORKSPACE_PROFILE: &str = ":workspace";
const FULL_ACCESS_PROFILE: &str = ":danger-full-access";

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

/// One thread's selected permission mode: a provider permission profile when
/// Codex reports the catalog, or one of the legacy presets as a fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ThreadMode {
    Preset(Preset),
    Profile { id: String },
}

impl Default for ThreadMode {
    fn default() -> Self {
        Self::Preset(Preset::default())
    }
}

impl ThreadMode {
    /// Reads a stored mode id. Known legacy preset ids select a preset; any
    /// other non-empty id is a provider permission profile.
    pub(super) fn from_id(id: Option<&str>) -> Self {
        match id {
            None => Self::default(),
            Some(id) if id.trim().is_empty() => Self::default(),
            Some(id) => {
                let preset = Preset::from_mode(Some(id));
                if preset.id() == id {
                    Self::Preset(preset)
                } else {
                    Self::Profile { id: id.to_string() }
                }
            }
        }
    }

    /// The parameters that open or resume a thread in this mode.
    pub(super) fn open_params(&self, params: &mut Map<String, Value>) {
        match self {
            Self::Preset(preset) => {
                params.insert("approvalPolicy".to_string(), json!(preset.approval()));
                params.insert("approvalsReviewer".to_string(), json!(preset.reviewer()));
                params.insert("sandbox".to_string(), json!(preset.sandbox()));
            }
            Self::Profile { id } => {
                params.insert("approvalPolicy".to_string(), json!(profile_approval(id)));
                params.insert("approvalsReviewer".to_string(), json!("user"));
                params.insert("permissions".to_string(), json!(id));
            }
        }
    }

    /// The parameters a turn needs when its mode changed. Provider profiles
    /// are selected with `permissions` and must not include a sandbox policy.
    pub(super) fn turn_params(&self, params: &mut Map<String, Value>) {
        match self {
            Self::Preset(preset) => {
                params.insert("approvalPolicy".to_string(), json!(preset.approval()));
                params.insert("approvalsReviewer".to_string(), json!(preset.reviewer()));
                params.insert("sandboxPolicy".to_string(), preset.sandbox_policy());
            }
            Self::Profile { id } => {
                params.insert("approvalPolicy".to_string(), json!(profile_approval(id)));
                params.insert("approvalsReviewer".to_string(), json!("user"));
                params.insert("permissions".to_string(), json!(id));
            }
        }
    }

    pub(super) fn is_full_access(&self) -> bool {
        match self {
            Self::Preset(preset) => *preset == Preset::FullAccess,
            Self::Profile { id } => id == FULL_ACCESS_PROFILE,
        }
    }

    pub(super) fn is_read_only(&self) -> bool {
        match self {
            Self::Preset(preset) => *preset == Preset::ReadOnly,
            Self::Profile { id } => id == READ_ONLY_PROFILE,
        }
    }
}

fn profile_approval(id: &str) -> &'static str {
    if id == FULL_ACCESS_PROFILE {
        "never"
    } else {
        "on-request"
    }
}

fn ruled_out(requirements: Option<&Value>, list: &str, value: &str) -> bool {
    requirements
        .and_then(|answer| answer.get("requirements"))
        .and_then(|requirements| requirements.get(list))
        .and_then(Value::as_array)
        .is_some_and(|allowed| !allowed.iter().any(|entry| entry.as_str() == Some(value)))
}

fn profile_refused(requirements: Option<&Value>, id: &str) -> bool {
    requirements
        .and_then(|answer| answer.get("requirements"))
        .and_then(|requirements| requirements.get("allowedPermissionProfiles"))
        .and_then(Value::as_object)
        .and_then(|allowed| allowed.get(id))
        .and_then(Value::as_bool)
        == Some(false)
}

fn profile_name(id: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in id.trim_start_matches(':').chars() {
        if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
        if matches!(ch, '-' | '_' | ' ') {
            upper = true;
            if ch == '-' || ch == '_' {
                out.pop();
                out.push(' ');
            }
        }
    }
    if out.is_empty() { id.to_string() } else { out }
}

/// The permission profiles Codex reports from `permissionProfile/list`, in
/// the provider's order, without the ones its requirements refuse.
pub(super) fn profile_modes(profiles: &[Value], requirements: Option<&Value>) -> Vec<AgentKindRef> {
    let mut modes: Vec<AgentKindRef> = Vec::new();
    for profile in profiles {
        let Some(id) = profile
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if modes.iter().any(|mode| mode.id == id)
            || profile.get("allowed").and_then(Value::as_bool) == Some(false)
            || profile_refused(requirements, id)
        {
            continue;
        }
        let (name, known_description, access, sandbox) = match id {
            READ_ONLY_PROFILE => (
                "Read only".to_string(),
                "Reads and plans without changing anything",
                Some(ModeAccess::ReadOnly),
                Some("read-only"),
            ),
            WORKSPACE_PROFILE => (
                "Work in project".to_string(),
                "Edits and runs inside the project, asks to go beyond it",
                Some(ModeAccess::Edits),
                Some("workspace-write"),
            ),
            FULL_ACCESS_PROFILE => (
                "Full access".to_string(),
                "No sandbox and no questions, anywhere on this computer",
                Some(ModeAccess::Full),
                Some("danger-full-access"),
            ),
            _ => (profile_name(id), "", None, None),
        };
        if let Some(sandbox) = sandbox
            && (ruled_out(requirements, "allowedSandboxModes", sandbox)
                || ruled_out(
                    requirements,
                    "allowedApprovalPolicies",
                    profile_approval(id),
                ))
        {
            continue;
        }
        let description = profile
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|description| !description.is_empty())
            .unwrap_or(known_description)
            .to_string();
        modes.push(AgentKindRef {
            id: id.to_string(),
            name,
            description,
            access,
        });
    }
    modes
}

/// The legacy presets, only used when Codex does not report permission
/// profiles (an older app-server).
pub(super) fn modes(requirements: Option<&Value>) -> Vec<AgentKindRef> {
    let permitted: Vec<Preset> = Preset::ALL
        .into_iter()
        .filter(|preset| {
            !ruled_out(requirements, "allowedSandboxModes", preset.sandbox())
                && !ruled_out(requirements, "allowedApprovalPolicies", preset.approval())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_profiles_become_the_offered_modes() {
        let profiles = vec![
            json!({ "id": ":read-only", "allowed": true }),
            json!({ "id": ":workspace", "allowed": true }),
            json!({ "id": ":danger-full-access", "allowed": false }),
            json!({
                "id": "project-edit",
                "description": "Edit one project only.",
                "allowed": true
            }),
        ];
        let modes = profile_modes(&profiles, None);
        let ids: Vec<&str> = modes.iter().map(|mode| mode.id.as_str()).collect();
        assert_eq!(ids, vec![":read-only", ":workspace", "project-edit"]);
        assert_eq!(modes[0].name, "Read only");
        assert_eq!(modes[1].access, Some(ModeAccess::Edits));
        assert_eq!(modes[2].name, "Project Edit");
        assert_eq!(modes[2].description, "Edit one project only.");
        assert_eq!(modes[2].access, None);
    }

    #[test]
    fn requirements_can_refuse_profiles_and_sandboxes() {
        let requirements = json!({
            "requirements": {
                "allowedSandboxModes": ["read-only", "workspace-write"],
                "allowedApprovalPolicies": ["on-request", "never"],
                "allowedPermissionProfiles": { ":danger-full-access": false }
            }
        });
        let profiles = vec![
            json!({ "id": ":read-only", "allowed": true }),
            json!({ "id": ":workspace", "allowed": true }),
            json!({ "id": ":danger-full-access", "allowed": true }),
        ];
        let modes = profile_modes(&profiles, Some(&requirements));
        let ids: Vec<&str> = modes.iter().map(|mode| mode.id.as_str()).collect();
        assert_eq!(ids, vec![":read-only", ":workspace"]);
    }

    #[test]
    fn selecting_a_profile_omits_sandbox_and_full_uses_never() {
        let full = ThreadMode::from_id(Some(":danger-full-access"));
        let mut open = Map::new();
        full.open_params(&mut open);
        assert_eq!(open.get("permissions"), Some(&json!(":danger-full-access")));
        assert_eq!(open.get("approvalPolicy"), Some(&json!("never")));
        assert!(!open.contains_key("sandbox"));

        let edit = ThreadMode::from_id(Some("project-edit"));
        let mut turn = Map::new();
        edit.turn_params(&mut turn);
        assert_eq!(turn.get("permissions"), Some(&json!("project-edit")));
        assert_eq!(turn.get("approvalPolicy"), Some(&json!("on-request")));
        assert!(!turn.contains_key("sandboxPolicy"));

        // Stored legacy ids keep working through the fallback preset path.
        let legacy = ThreadMode::from_id(Some("full-access"));
        let mut legacy_open = Map::new();
        legacy.open_params(&mut legacy_open);
        assert_eq!(
            legacy_open.get("sandbox"),
            Some(&json!("danger-full-access"))
        );
        assert!(!legacy_open.contains_key("permissions"));
        assert!(legacy.is_full_access());
    }
}
