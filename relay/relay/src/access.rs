//! Who may watch which repo. The relay never trusts the client's word: it
//! asks GitHub, as the GitHub App, whether the app is installed on the repo
//! and whether the account may read it, and keeps the answer a few minutes.
//! Access changes from webhooks (a member removed, the app uninstalled, a
//! repo made private) drop the kept answers; the hub then checks every
//! watcher of that repo again.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use relay_protocol::{DenyReason, RepoRef};

use crate::crypto::now;
use crate::github::GitHub;
use crate::storage::User;

/// How long a yes is kept.
const ALLOWED_FOR: u64 = 10 * 60;
/// How long a no is kept.
const DENIED_FOR: u64 = 2 * 60;

/// A kept answer and until when it holds.
type Answer = (Result<(), DenyReason>, u64);

/// Checks and remembers access.
pub struct Access {
    github: Arc<GitHub>,
    host: String,
    /// Dev mode: everything may be watched.
    allow_all: bool,
    /// Answers by account and repo, with until when they hold.
    answers: Mutex<HashMap<(u64, u64), Answer>>,
    /// The installation serving each repo, once found.
    installations: Mutex<HashMap<u64, u64>>,
}

impl Access {
    /// Access checks against `github` for `host`.
    pub fn new(github: Arc<GitHub>, host: String, allow_all: bool) -> Self {
        Self {
            github,
            host,
            allow_all,
            answers: Mutex::new(HashMap::new()),
            installations: Mutex::new(HashMap::new()),
        }
    }

    /// Whether `user` may watch `repo`.
    pub async fn check(self: &Arc<Self>, user: &User, repo: &RepoRef) -> Result<(), DenyReason> {
        if repo.host != self.host {
            return Err(DenyReason::WrongHost);
        }
        if self.allow_all {
            return Ok(());
        }
        let key = (user.id, repo.id);
        if let Some((answer, until)) = self.answers.lock().get(&key)
            && *until > now()
        {
            return *answer;
        }
        let this = self.clone();
        let (user, repo_id) = (user.clone(), repo.id);
        let answer = tokio::task::spawn_blocking(move || this.ask(&user, repo_id))
            .await
            .unwrap_or(Err(DenyReason::Unavailable));
        let keep = match answer {
            Ok(()) => Some(ALLOWED_FOR),
            Err(DenyReason::Unavailable) => None,
            Err(_) => Some(DENIED_FOR),
        };
        if let Some(keep) = keep {
            let mut answers = self.answers.lock();
            // A full table is cleared rather than grown: answers are cheap
            // to ask for again.
            if answers.len() > 100_000 {
                answers.clear();
            }
            answers.insert(key, (answer, now() + keep));
        }
        answer
    }

    fn ask(&self, user: &User, repo_id: u64) -> Result<(), DenyReason> {
        let known = self.installations.lock().get(&repo_id).copied();
        let installation = match known {
            Some(installation) => installation,
            None => match self.github.installation(repo_id) {
                Ok(Some(installation)) => {
                    self.installations.lock().insert(repo_id, installation);
                    installation
                }
                Ok(None) => return Err(DenyReason::NotInstalled),
                Err(error) => {
                    tracing::warn!(%error, repo_id, "couldn't find the repo's installation");
                    return Err(DenyReason::Unavailable);
                }
            },
        };
        match self.github.can_read(installation, repo_id, user) {
            Ok(true) => Ok(()),
            Ok(false) => Err(DenyReason::NoAccess),
            Err(error) => {
                tracing::warn!(%error, repo_id, "couldn't check access");
                Err(DenyReason::Unavailable)
            }
        }
    }

    /// Drops what is known about `repo_id`.
    pub fn forget_repo(&self, repo_id: u64) {
        self.answers.lock().retain(|(_, repo), _| *repo != repo_id);
        self.installations.lock().remove(&repo_id);
    }

    /// Drops what is known about installation `installation` and its repos.
    pub fn forget_installation(&self, installation: u64) {
        let repos: Vec<u64> = {
            let mut installations = self.installations.lock();
            let repos = installations
                .iter()
                .filter(|(_, id)| **id == installation)
                .map(|(repo, _)| *repo)
                .collect();
            installations.retain(|_, id| *id != installation);
            repos
        };
        self.answers
            .lock()
            .retain(|(_, repo), _| !repos.contains(repo));
        self.github.forget_installation(installation);
    }

    /// Drops what is known about account `user_id`.
    pub fn forget_user(&self, user_id: u64) {
        self.answers.lock().retain(|(user, _), _| *user != user_id);
    }
}
