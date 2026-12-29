//! Keeping the user's agent programs up to date: the version installed, the
//! newest one there is, and the agent's own updater.
//!
//! openAE never downloads or replaces an agent itself. [`latest`] asks the
//! public npm registry for Claude, Codex and OpenCode, asks Grok Build's own
//! CLI for its newest release, and reads Antigravity's releases JSON; [`update`]
//! runs the program's own update command.

use std::path::{Path, PathBuf};
use std::time::Duration;

pub use semver::Version;
use serde_json::Value;

mod run;

use run::run;

/// How long a program may take to say its version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(30);
/// How long an updater may take: they download a few hundred megabytes.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// An agent program openAE drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    /// Anthropic's Claude Code.
    Claude,
    /// OpenAI's Codex.
    Codex,
    /// OpenCode.
    OpenCode,
    /// SpaceXSI's Grok Build.
    Grok,
    /// Google's Antigravity.
    Antigravity,
}

/// The copy of an agent openAE runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// The program itself.
    pub path: PathBuf,
    /// The version it says it is.
    pub version: Version,
}

impl Agent {
    /// The command it is started with.
    pub fn program(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Grok => "grok",
            Self::Antigravity => "agy",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::Grok => "Grok Build",
            Self::Antigravity => "Antigravity",
        }
    }

    /// Its package on npm. OpenCode changed its name with version 2.
    fn package(self, installed: &Installed) -> &'static str {
        match self {
            Self::Claude => "@anthropic-ai/claude-code",
            Self::Codex => "@openai/codex",
            Self::OpenCode if installed.version.major < 2 => "opencode-ai",
            Self::OpenCode => "@opencode/cli",
            Self::Grok => "grok",
            Self::Antigravity => "agy",
        }
    }

    /// Which of the package's releases the user follows. Only Claude Code
    /// has a slower channel to choose.
    fn channel(self, installed: &Installed) -> &'static str {
        if self == Self::Claude && follows_stable(&installed.path) {
            "stable"
        } else {
            "latest"
        }
    }
}

impl Installed {
    fn is_under(&self, folder: &str) -> bool {
        let real = std::fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        [&self.path, &real]
            .into_iter()
            .any(|path| path.components().any(|part| part.as_os_str() == folder))
    }

    /// Whether the updater can put the new version in place while the
    /// program runs. Claude Code's own installer moves the old one aside; a
    /// package manager on Windows can't replace a program in use.
    pub fn updates_while_running(&self) -> bool {
        !cfg!(windows) || !self.is_under("node_modules")
    }
}

/// The copy of `agent` openAE would start now; `None` when there is none.
pub fn installed(agent: Agent) -> Result<Option<Installed>, String> {
    let Some(path) = host::process::find_program(agent.program()) else {
        return Ok(None);
    };
    let said = run(&path, &["--version"], VERSION_TIMEOUT)?;
    let version = version_in(&said.stdout).ok_or_else(|| {
        format!(
            "{} didn't say which version it is: {}",
            path.display(),
            said.last_words()
        )
    })?;
    Ok(Some(Installed { path, version }))
}

/// The newest version of `agent` on the channel the user follows. Asks the
/// npm registry; the request names the package and openAE, nothing more.
pub fn latest(agent: Agent, installed: &Installed) -> Result<Version, String> {
    if agent == Agent::Antigravity {
        let mut response = client()
            .get("https://antigravity.google/api/releases.json")
            .call()
            .map_err(|error| format!("Couldn't ask Antigravity for its versions: {error}"))?;
        let releases: Value = response
            .body_mut()
            .read_json()
            .map_err(|error| format!("Antigravity's releases answer wasn't clear: {error}"))?;
        let version = version_at(&releases, "/latest/cli/version")
            .ok_or_else(|| "Antigravity named no current version of itself.".to_string())?;
        return Ok(version);
    }
    if agent == Agent::Grok {
        let said = run(
            &installed.path,
            &["--no-auto-update", "update", "--check", "--json"],
            VERSION_TIMEOUT,
        )?;
        if !said.success {
            return Err(format!("Grok's update check failed: {}", said.last_words()));
        }
        let answer: Value = serde_json::from_str(&said.stdout)
            .map_err(|error| format!("Grok's update check wasn't clear: {error}"))?;
        let version = version_at(&answer, "/latestVersion")
            .ok_or_else(|| "Grok named no current version of itself.".to_string())?;
        return Ok(version);
    }
    let package = agent.package(installed);
    let url = format!("https://registry.npmjs.org/-/package/{package}/dist-tags");
    let mut response = client()
        .get(&url)
        .call()
        .map_err(|error| format!("Couldn't ask npm for {}'s versions: {error}", agent.name()))?;
    let tags: Value = response
        .body_mut()
        .read_json()
        .map_err(|error| format!("npm's answer about {} wasn't clear: {error}", agent.name()))?;
    version_in_tags(&tags, agent.channel(installed))
        .ok_or_else(|| format!("npm named no current version of {}.", agent.name()))
}

fn version_at(value: &Value, pointer: &str) -> Option<Version> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .and_then(|version| Version::parse(version).ok())
}

fn version_in_tags(tags: &Value, channel: &str) -> Option<Version> {
    tags.get(channel)
        .and_then(Value::as_str)
        .and_then(|version| Version::parse(version).ok())
}

/// Runs the agent's own updater, then looks which version openAE would
/// start now. An updater that changed another copy, or nothing, is an error.
pub fn update(agent: Agent, before: &Installed) -> Result<Installed, String> {
    let args = update_args(agent, before);
    let said = run(&before.path, &args, UPDATE_TIMEOUT)?;
    if !said.success {
        return Err(format!(
            "{}'s updater failed: {}",
            agent.name(),
            said.last_words()
        ));
    }
    let after = installed(agent)?.ok_or_else(|| {
        format!(
            "{} was updated, but openAE can't find it any more. Restart openAE so it sees the new \
             location.",
            agent.name()
        )
    })?;
    if after.version <= before.version {
        return Err(format!(
            "{}'s updater finished, but {} is still version {}. It said: {}",
            agent.name(),
            after.path.display(),
            after.version,
            said.last_words()
        ));
    }
    Ok(after)
}

/// The arguments an agent's own updater runs with.
fn update_args(agent: Agent, before: &Installed) -> Vec<&'static str> {
    let mut args = match agent {
        Agent::Claude | Agent::Codex | Agent::Grok | Agent::Antigravity => vec!["update"],
        Agent::OpenCode => vec!["upgrade"],
    };
    // With several copies installed, OpenCode has to be told which package
    // manager this one came from.
    if agent == Agent::OpenCode {
        if before.is_under(".bun") {
            args.extend(["--method", "bun"]);
        } else if before.is_under("pnpm") {
            args.extend(["--method", "pnpm"]);
        }
    }
    args
}

/// The version in what a program printed, such as `codex-cli 0.179.0`.
fn version_in(text: &str) -> Option<Version> {
    text.split_whitespace()
        .find_map(|word| Version::parse(word.trim_start_matches('v')).ok())
}

/// Whether Claude Code is on its `stable` channel: chosen in its settings,
/// or because Homebrew's plain `claude-code` only carries that one.
fn follows_stable(program: &Path) -> bool {
    let real = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    let mut parts = real.components().map(|part| part.as_os_str());
    if parts.any(|part| part == "Caskroom") {
        return parts.next().is_some_and(|cask| cask == "claude-code");
    }
    let dir = host::user_env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")));
    dir.and_then(|dir| std::fs::read_to_string(dir.join("settings.json")).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .is_some_and(|settings| {
            settings.get("autoUpdatesChannel").and_then(Value::as_str) == Some("stable")
        })
}

fn client() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("openAE")
        .tls_config(tls)
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(path: &str, version: &str) -> Installed {
        Installed {
            path: PathBuf::from(path),
            version: Version::parse(version).expect("version"),
        }
    }

    #[test]
    fn versions_are_read_from_agent_output() {
        assert_eq!(
            version_in("codex-cli 0.179.0"),
            Some(Version::parse("0.179.0").expect("v"))
        );
        assert_eq!(
            version_in("v1.2.3"),
            Some(Version::parse("1.2.3").expect("v"))
        );
        assert_eq!(
            version_in("Claude Code 2.1.0 (build 9)"),
            Some(Version::parse("2.1.0").expect("v"))
        );
        assert_eq!(
            version_in("1.0.0-beta.1"),
            Some(Version::parse("1.0.0-beta.1").expect("v"))
        );
        assert_eq!(version_in(""), None);
        assert_eq!(version_in("no version here"), None);
        assert_eq!(version_in("build 2026-01-01"), None);
    }

    #[test]
    fn latest_versions_are_read_from_each_registry_answer() {
        let antigravity = serde_json::json!({"latest": {"cli": {"version": "1.2.3"}}});
        assert_eq!(
            version_at(&antigravity, "/latest/cli/version"),
            Some(Version::parse("1.2.3").expect("v"))
        );
        let bad = serde_json::json!({"latest": {"cli": {"version": "not-a-version"}}});
        assert_eq!(version_at(&bad, "/latest/cli/version"), None);
        assert_eq!(
            version_at(&serde_json::json!({}), "/latest/cli/version"),
            None
        );

        let grok = serde_json::json!({"latestVersion": "0.9.1"});
        assert_eq!(
            version_at(&grok, "/latestVersion"),
            Some(Version::parse("0.9.1").expect("v"))
        );
        assert_eq!(version_at(&serde_json::json!({}), "/latestVersion"), None);

        let tags = serde_json::json!({"latest": "2.0.0", "stable": "1.9.0", "beta": "3.0.0-rc.1"});
        assert_eq!(
            version_in_tags(&tags, "stable"),
            Some(Version::parse("1.9.0").expect("v"))
        );
        assert_eq!(
            version_in_tags(&tags, "latest"),
            Some(Version::parse("2.0.0").expect("v"))
        );
        assert_eq!(version_in_tags(&tags, "missing"), None);
        assert_eq!(
            version_in_tags(&serde_json::json!({"latest": 5}), "latest"),
            None
        );
    }

    #[test]
    fn agents_map_to_their_programs_packages_and_updater_commands() {
        let claude = installed("/bin/claude", "2.0.0");
        let codex = installed("/bin/codex", "0.1.0");
        let opencode_old = installed("/bin/opencode", "1.9.0");
        let opencode_new = installed("/bin/opencode", "2.0.0");
        let grok = installed("/bin/grok", "0.9.1");
        let antigravity = installed("/bin/agy", "1.2.3");

        assert_eq!(Agent::Claude.program(), "claude");
        assert_eq!(Agent::Codex.program(), "codex");
        assert_eq!(Agent::OpenCode.program(), "opencode");
        assert_eq!(Agent::Grok.program(), "grok");
        assert_eq!(Agent::Antigravity.program(), "agy");

        assert_eq!(Agent::Claude.package(&claude), "@anthropic-ai/claude-code");
        assert_eq!(Agent::Codex.package(&codex), "@openai/codex");
        assert_eq!(Agent::OpenCode.package(&opencode_old), "opencode-ai");
        assert_eq!(Agent::OpenCode.package(&opencode_new), "@opencode/cli");
        assert_eq!(Agent::Grok.package(&grok), "grok");
        assert_eq!(Agent::Antigravity.package(&antigravity), "agy");

        assert_eq!(update_args(Agent::Claude, &claude), ["update"]);
        assert_eq!(update_args(Agent::Codex, &codex), ["update"]);
        assert_eq!(update_args(Agent::Grok, &grok), ["update"]);
        assert_eq!(update_args(Agent::Antigravity, &antigravity), ["update"]);
        assert_eq!(update_args(Agent::OpenCode, &opencode_new), ["upgrade"]);
    }

    #[test]
    fn only_homebrew_claude_code_follows_the_stable_channel() {
        let stable_path = "/opt/homebrew/Caskroom/claude-code/2.0.0/bin/claude";
        let other_cask = "/opt/homebrew/Caskroom/other/1.0/bin/claude";
        let stable = installed(stable_path, "2.0.0");
        assert_eq!(Agent::Claude.channel(&stable), "stable");
        let unstable = installed(other_cask, "2.0.0");
        assert_eq!(Agent::Claude.channel(&unstable), "latest");
        // Only Claude Code has a stable channel to choose.
        for agent in [
            Agent::Codex,
            Agent::OpenCode,
            Agent::Grok,
            Agent::Antigravity,
        ] {
            let installed = installed(stable_path, "2.0.0");
            assert_eq!(agent.channel(&installed), "latest", "{agent:?}");
        }
    }

    #[test]
    fn package_manager_folders_are_recognized_by_component() {
        let node_modules = installed(
            "/home/me/.npm-global/node_modules/@anthropic-ai/claude-code/cli.js",
            "2.0.0",
        );
        assert!(node_modules.is_under("node_modules"));
        assert!(!node_modules.is_under("anthropic-ai"));
        assert!(!node_modules.is_under("node_module"));

        let namesake = installed("/home/me/my_node_modules/claude", "2.0.0");
        assert!(!namesake.is_under("node_modules"));

        let bun = installed("/home/me/.bun/bin/opencode", "2.0.0");
        assert!(bun.is_under(".bun"));
        let pnpm = installed("/home/me/.local/share/pnpm/opencode", "2.0.0");
        assert!(pnpm.is_under("pnpm"));
    }

    #[test]
    fn running_updaters_respect_locked_files_on_windows() {
        let node_modules = installed(
            "/home/me/node_modules/@anthropic-ai/claude-code/cli.js",
            "2.0.0",
        );
        let plain = installed("/usr/local/bin/claude", "2.0.0");
        let expected_node_modules = !cfg!(windows);
        assert_eq!(node_modules.updates_while_running(), expected_node_modules);
        assert!(plain.updates_while_running());
    }

    #[test]
    fn opencode_updater_passes_its_package_manager() {
        let bun = installed("/home/me/.bun/bin/opencode", "2.0.0");
        assert_eq!(
            update_args(Agent::OpenCode, &bun),
            ["upgrade", "--method", "bun"]
        );

        let pnpm = installed("/home/me/.local/share/pnpm/opencode", "2.0.0");
        assert_eq!(
            update_args(Agent::OpenCode, &pnpm),
            ["upgrade", "--method", "pnpm"]
        );
    }
}
