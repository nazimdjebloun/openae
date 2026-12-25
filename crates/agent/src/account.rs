//! The local account each agent CLI is signed in with.
//!
//! openAE never asks for another login: the CLIs already store who is signed in
//! on this machine, and the Providers settings page shows that identity next
//! to each harness. Reading these files is best-effort: API-key installs and
//! unreadable files simply have no email to show.

use std::fs;
use std::path::PathBuf;

use base64::Engine as _;
use serde_json::Value;

/// The account identity found for one provider CLI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderAccount {
    /// The email address the CLI is signed in with, when its config has one.
    pub email: Option<String>,
    /// A readable subscription label (for example `Claude Pro`), when known.
    pub plan: Option<String>,
}

/// Reads the Claude Code account: `~/.claude.json` stores the OAuth account
/// under `oauthAccount` (`emailAddress` and `organizationType`).
pub fn claude_account() -> ProviderAccount {
    let mut candidates = Vec::new();
    if let Some(dir) = host::user_env::var_os("CLAUDE_CONFIG_DIR") {
        let dir = PathBuf::from(dir);
        candidates.push(dir.join(".claude.json"));
        candidates.push(dir.join("claude.json"));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".claude.json"));
        candidates.push(home.join(".claude").join(".claude.json"));
    }
    candidates
        .into_iter()
        .find_map(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(|config| claude_account_from_config(&config))
        .unwrap_or_default()
}

/// Reads the Codex account from `$CODEX_HOME/auth.json` (default
/// `~/.codex/auth.json`). The OAuth `id_token` carries the email and plan.
pub fn codex_account() -> ProviderAccount {
    let home = dirs::home_dir();
    let path = host::user_env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".codex")))
        .map(|dir| dir.join("auth.json"));
    path.and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(|auth| codex_account_from_auth(&auth))
        .unwrap_or_default()
}

/// Reads the account OpenCode reports through `opencode auth list`.
pub fn opencode_account() -> ProviderAccount {
    crate::opencode::opencode_cli(&["auth", "list"])
        .ok()
        .and_then(|output| account_from_opencode_auth_list(&output))
        .unwrap_or_default()
}

fn claude_account_from_config(config: &Value) -> ProviderAccount {
    let account = config.get("oauthAccount");
    let email = account
        .and_then(|account| account.get("emailAddress"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_owned);
    let plan = account
        .and_then(|account| account.get("organizationType"))
        .and_then(Value::as_str)
        .and_then(claude_plan);
    ProviderAccount { email, plan }
}

/// `claude_pro` becomes `Claude Pro`; internal tier names without a plan
/// suffix are ignored rather than shown as a plan.
fn claude_plan(raw: &str) -> Option<String> {
    let suffix = raw
        .trim()
        .strip_prefix("claude_")
        .unwrap_or(raw.trim())
        .trim();
    if suffix.is_empty() || suffix.starts_with("default") {
        return None;
    }
    let mut words = suffix
        .split('_')
        .filter(|word| !word.is_empty())
        .map(title_word);
    let first = words.next()?;
    let mut label = format!("Claude {first}");
    for word in words {
        label.push(' ');
        label.push_str(&word);
    }
    Some(label)
}

fn codex_account_from_auth(auth: &Value) -> ProviderAccount {
    let Some(claims) = auth
        .pointer("/tokens/id_token")
        .and_then(Value::as_str)
        .and_then(jwt_claims)
    else {
        return ProviderAccount::default();
    };
    let email = claims
        .get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_owned);
    let plan = claims
        .get("https://api.openai.com/auth")
        .and_then(|auth| auth.get("chatgpt_plan_type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|plan| !plan.is_empty())
        .map(|plan| format!("ChatGPT {}", title_word(plan)));
    ProviderAccount { email, plan }
}

fn jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn account_from_opencode_auth_list(output: &str) -> Option<ProviderAccount> {
    for line in output.lines() {
        let clean = strip_ansi(line);
        let mut words = clean.split_whitespace();
        let Some(provider) = words.next() else {
            continue;
        };
        if !provider.eq_ignore_ascii_case("opencode") {
            continue;
        }
        if let Some(email) = words.find(|word| word.contains('@')) {
            return Some(ProviderAccount {
                email: Some(
                    email
                        .trim_matches(|ch: char| matches!(ch, ',' | ';' | '(' | ')' | '<' | '>'))
                        .to_owned(),
                ),
                plan: None,
            });
        }
    }
    None
}

fn strip_ansi(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        clean.push(ch);
    }
    clean
}

fn title_word(word: &str) -> String {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().collect();
    out.push_str(&chars.as_str().to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use serde_json::json;

    use super::{
        account_from_opencode_auth_list, claude_account_from_config, codex_account_from_auth,
    };

    fn token(claims: &serde_json::Value) -> String {
        let payload =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes());
        format!("header.{payload}.signature")
    }

    #[test]
    fn claude_reads_email_and_plan() {
        let config = json!({
            "oauthAccount": {
                "emailAddress": "someone@example.com",
                "organizationType": "claude_pro"
            }
        });
        let account = claude_account_from_config(&config);
        assert_eq!(account.email.as_deref(), Some("someone@example.com"));
        assert_eq!(account.plan.as_deref(), Some("Claude Pro"));
    }

    #[test]
    fn codex_reads_email_and_plan_from_id_token() {
        let auth = json!({
            "tokens": {
                "id_token": token(&json!({
                    "email": "dev@example.com",
                    "https://api.openai.com/auth": { "chatgpt_plan_type": "plus" }
                }))
            }
        });
        let account = codex_account_from_auth(&auth);
        assert_eq!(account.email.as_deref(), Some("dev@example.com"));
        assert_eq!(account.plan.as_deref(), Some("ChatGPT Plus"));
    }

    #[test]
    fn opencode_reads_the_email_from_auth_list() {
        let output = "\u{1b}[32mOpenCode\u{1b}[0m  dev@example.com    stored\n";
        let account = account_from_opencode_auth_list(output).expect("account");
        assert_eq!(account.email.as_deref(), Some("dev@example.com"));
        assert_eq!(account.plan, None);
        assert!(account_from_opencode_auth_list("nothing here").is_none());
    }
}
