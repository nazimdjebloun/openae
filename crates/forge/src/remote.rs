//! Which forge repo a git remote points at.

/// A repo on a forge, as a remote URL names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemoteRepo {
    /// The host, such as `github.com`, lowercased.
    pub host: String,
    /// The owner: a user or an organization.
    pub owner: String,
    /// The repo's name, without `.git`.
    pub name: String,
}

impl RemoteRepo {
    /// `owner/name`.
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// The repo's page.
    pub fn web_url(&self) -> String {
        format!("https://{}/{}/{}", self.host, self.owner, self.name)
    }
}

/// The repo a remote's host and path (as the `git` crate splits its URL) name,
/// if the path is `owner/name`. Any host is accepted: whether it is a forge
/// the app can talk to is the caller's choice.
///
/// `path` may end in `.git` or `/`, and SSH aliases' hosts (`github.com-work`
/// from an `~/.ssh/config` entry) are taken as the host they alias when
/// they start with a known one.
pub fn parse_remote(host: &str, path: &str) -> Option<RemoteRepo> {
    let host = host.to_ascii_lowercase();
    let host = if host.starts_with("github.com") {
        "github.com".to_owned()
    } else {
        host
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(RemoteRepo {
        host,
        owner: owner.to_owned(),
        name: name.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(host: &str, owner: &str, name: &str) -> RemoteRepo {
        RemoteRepo {
            host: host.to_owned(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn a_remote_path_names_host_owner_and_repo() {
        assert_eq!(
            parse_remote("GitHub.com", "octo/app"),
            Some(remote("github.com", "octo", "app"))
        );
        assert_eq!(
            parse_remote("github.com", "/octo/app.git/"),
            Some(remote("github.com", "octo", "app"))
        );
        assert_eq!(
            parse_remote("ghe.example.com", "org/team.repo"),
            Some(remote("ghe.example.com", "org", "team.repo"))
        );
    }

    #[test]
    fn ssh_aliases_of_github_are_github() {
        assert_eq!(
            parse_remote("github.com-work", "octo/app"),
            Some(remote("github.com", "octo", "app"))
        );
        assert_eq!(
            parse_remote("ghe.github.com", "octo/app"),
            Some(remote("ghe.github.com", "octo", "app"))
        );
    }

    #[test]
    fn paths_that_are_not_owner_and_repo_are_refused() {
        for path in [
            "",
            "/",
            "octo",
            "octo/",
            "/app",
            "octo/app/extra",
            "octo//app",
        ] {
            assert_eq!(parse_remote("github.com", path), None, "{path:?}");
        }
    }
}
