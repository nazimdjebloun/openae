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
    /// A readable subscription label (for example `Claude Pro`), when known
    /// and still active.
    pub plan: Option<String>,
    /// The paid subscription behind this login has ended. The CLI can still be
    /// signed in, so its files keep the last plan, but models aren't usable
    /// until a subscription is active again.
    pub plan_ended: bool,
    /// A sign-in was found: an account identity, a saved token, or an API key
    /// the CLI or environment carries.
    pub logged_in: bool,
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
    let mut account = candidates
        .into_iter()
        .find_map(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(|config| claude_account_from_config(&config))
        .unwrap_or_default();
    if !account.logged_in {
        account.logged_in = claude_credentials_logged_in()
            || env_nonempty("ANTHROPIC_API_KEY")
            || env_nonempty("CLAUDE_CODE_OAUTH_TOKEN");
    }
    account
}

fn claude_credentials_logged_in() -> bool {
    let mut paths = Vec::new();
    if let Some(path) = host::user_env::var_os("CLAUDE_CREDENTIALS_PATH") {
        paths.push(PathBuf::from(path));
    }
    if let Some(dir) = host::user_env::var_os("CLAUDE_CONFIG_DIR") {
        paths.push(PathBuf::from(dir).join(".credentials.json"));
    }
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".claude").join(".credentials.json"));
    }
    paths.into_iter().any(|path| {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| {
                value
                    .pointer("/claudeAiOauth/accessToken")
                    .and_then(Value::as_str)
                    .map(|token| !token.trim().is_empty())
            })
            .unwrap_or(false)
    })
}

fn env_nonempty(name: &str) -> bool {
    host::user_env::var_os(name).is_some_and(|value| !value.is_empty())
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

/// Reads the account Antigravity reports through `agy login --status`.
pub fn antigravity_account() -> ProviderAccount {
    let output = host::process::command("agy")
        .args(["login", "--status"])
        .output();
    let Ok(output) = output else {
        return ProviderAccount::default();
    };
    if !output.status.success() {
        return ProviderAccount::default();
    }
    antigravity_account_from_status(&String::from_utf8_lossy(&output.stdout))
}

fn antigravity_account_from_status(text: &str) -> ProviderAccount {
    let email = text.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("Signed in as ")?;
        let email = rest.split_whitespace().next()?;
        let email = email.trim_matches(|ch: char| matches!(ch, ',' | ';' | '.' | '(' | ')'));
        (!email.is_empty()).then(|| email.to_owned())
    });
    ProviderAccount {
        logged_in: email.is_some() || text.to_ascii_lowercase().contains("signed in as"),
        email,
        plan: None,
        plan_ended: false,
    }
}

/// Reads the account Grok Build reports through `grok about --json`.
pub fn grok_account() -> ProviderAccount {
    let output = host::process::command("grok")
        .args(["--no-auto-update", "about", "--json"])
        .output();
    let Ok(output) = output else {
        return ProviderAccount::default();
    };
    if !output.status.success() {
        return ProviderAccount::default();
    }
    serde_json::from_slice::<Value>(&output.stdout)
        .ok()
        .map(|about| grok_account_from_about(&about))
        .unwrap_or_default()
}

fn grok_account_from_about(about: &Value) -> ProviderAccount {
    let email = about
        .get("userEmail")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_owned);
    let reported_plan = about
        .get("subscriptionTier")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|tier| !tier.is_empty() && !tier.eq_ignore_ascii_case("unknown"));
    let logged_in = email.is_some() || reported_plan.is_some();
    let plan = reported_plan.map(|tier| {
        if tier.to_ascii_lowercase().starts_with("grok") {
            tier.to_owned()
        } else {
            format!("Grok {tier}")
        }
    });
    ProviderAccount {
        email,
        plan,
        plan_ended: false,
        logged_in,
    }
}

fn claude_account_from_config(config: &Value) -> ProviderAccount {
    let account = config.get("oauthAccount");
    let email = account
        .and_then(|account| account.get("emailAddress"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_owned);
    // Claude Code refreshes the profile behind `oauthAccount`, but keeps the
    // last plan tier after a subscription lapses. A paying login says
    // `stripe_subscription`; one with no billing left says `none`. Files that
    // don't say are treated as before.
    let plan_ended = account
        .and_then(|account| account.get("billingType"))
        .and_then(Value::as_str)
        .is_some_and(|billing| billing.trim().eq_ignore_ascii_case("none"));
    let plan = (!plan_ended)
        .then(|| {
            account
                .and_then(|account| account.get("organizationType"))
                .and_then(Value::as_str)
                .and_then(claude_plan)
        })
        .flatten();
    ProviderAccount {
        email,
        plan,
        plan_ended,
        logged_in: account.is_some_and(Value::is_object),
    }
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
    let tokens = auth.get("tokens");
    let present = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
    };
    let logged_in = present(tokens.and_then(|tokens| tokens.get("id_token")))
        || present(tokens.and_then(|tokens| tokens.get("access_token")))
        || present(auth.get("OPENAI_API_KEY"))
        || present(auth.get("CODEX_API_KEY"));
    let Some(claims) = tokens
        .and_then(|tokens| tokens.get("id_token"))
        .and_then(Value::as_str)
        .and_then(jwt_claims)
    else {
        return ProviderAccount {
            logged_in,
            ..ProviderAccount::default()
        };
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
    ProviderAccount {
        email,
        plan,
        plan_ended: false,
        logged_in,
    }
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
        let rest: Vec<&str> = words.collect();
        if rest.is_empty() {
            continue;
        }
        let email = rest.iter().find(|word| word.contains('@')).map(|email| {
            email
                .trim_matches(|ch: char| matches!(ch, ',' | ';' | '(' | ')' | '<' | '>'))
                .to_owned()
        });
        let stored = email.is_some() || rest.iter().any(|word| word.eq_ignore_ascii_case("stored"));
        if stored {
            return Some(ProviderAccount {
                email,
                plan: None,
                plan_ended: false,
                logged_in: true,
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
        account_from_opencode_auth_list, antigravity_account_from_status,
        claude_account_from_config, codex_account_from_auth, grok_account_from_about,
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
        assert!(!account.plan_ended);
        assert!(account.logged_in);
    }

    #[test]
    fn claude_marks_an_ended_subscription_instead_of_keeping_the_old_plan() {
        let config = json!({
            "oauthAccount": {
                "emailAddress": "someone@example.com",
                "organizationType": "claude_pro",
                "billingType": "none"
            }
        });
        let account = claude_account_from_config(&config);
        assert_eq!(account.email.as_deref(), Some("someone@example.com"));
        assert_eq!(account.plan, None);
        assert!(account.plan_ended);
        assert!(account.logged_in);
    }

    #[test]
    fn claude_without_an_account_is_not_logged_in() {
        let account = claude_account_from_config(&json!({}));
        assert_eq!(account.email, None);
        assert_eq!(account.plan, None);
        assert!(!account.plan_ended);
        assert!(!account.logged_in);
    }

    #[test]
    fn grok_reads_email_and_plan_from_about() {
        let about = serde_json::json!({
            "userEmail": "dev@example.com",
            "subscriptionTier": "SuperGrok"
        });
        let account = grok_account_from_about(&about);
        assert_eq!(account.email.as_deref(), Some("dev@example.com"));
        assert_eq!(account.plan.as_deref(), Some("Grok SuperGrok"));
        assert!(account.logged_in);
        assert!(!account.plan_ended);
    }

    #[test]
    fn antigravity_reads_email_from_login_status() {
        let account =
            antigravity_account_from_status("Signed in as dev@example.com (Google OAuth).\n");
        assert_eq!(account.email.as_deref(), Some("dev@example.com"));
        assert!(account.logged_in);
        assert!(!antigravity_account_from_status("Not signed in").logged_in);
    }

    #[test]
    fn grok_without_account_is_not_logged_in() {
        let account = grok_account_from_about(&serde_json::json!({}));
        assert_eq!(account.email, None);
        assert!(!account.logged_in);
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
        assert!(!account.plan_ended);
        assert!(account.logged_in);
    }

    #[test]
    fn codex_with_only_an_api_key_is_logged_in_without_an_email() {
        let account = codex_account_from_auth(&json!({ "OPENAI_API_KEY": "sk-test" }));
        assert_eq!(account.email, None);
        assert_eq!(account.plan, None);
        assert!(account.logged_in);
        assert!(!codex_account_from_auth(&json!({})).logged_in);
    }

    #[test]
    fn opencode_reads_the_email_from_auth_list() {
        let output = "\u{1b}[32mOpenCode\u{1b}[0m  dev@example.com    stored\n";
        let account = account_from_opencode_auth_list(output).expect("account");
        assert_eq!(account.email.as_deref(), Some("dev@example.com"));
        assert_eq!(account.plan, None);
        assert!(!account.plan_ended);
        assert!(account.logged_in);
        assert!(account_from_opencode_auth_list("nothing here").is_none());
    }
}
