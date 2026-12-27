//! The repository itself as GitHub sends it, and its releases.

use forge::{Release, Repository};
use serde::Deserialize;

use super::time;

#[derive(Deserialize, Default)]
pub(crate) struct Permissions {
    #[serde(default)]
    push: bool,
    #[serde(default)]
    admin: bool,
}

#[derive(Deserialize)]
pub(crate) struct Repo {
    id: u64,
    full_name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    default_branch: Option<String>,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    stargazers_count: u64,
    #[serde(default)]
    forks_count: u64,
    #[serde(default)]
    open_issues_count: u64,
    html_url: String,
    #[serde(default)]
    permissions: Option<Permissions>,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    topics: Vec<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    license: Option<License>,
    #[serde(default)]
    language: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct License {
    #[serde(default)]
    spdx_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

impl From<Repo> for Repository {
    fn from(repo: Repo) -> Self {
        let permissions = repo.permissions.unwrap_or_default();
        Self {
            id: repo.id,
            full_name: repo.full_name,
            description: repo.description,
            default_branch: repo.default_branch.unwrap_or_else(|| "main".to_owned()),
            private: repo.private,
            stars: repo.stargazers_count,
            forks: repo.forks_count,
            open_issues: repo.open_issues_count,
            url: repo.html_url,
            can_push: permissions.push,
            is_admin: permissions.admin,
            archived: repo.archived,
            topics: repo.topics,
            homepage: repo.homepage.filter(|homepage| !homepage.trim().is_empty()),
            license: repo.license.and_then(|license| {
                license
                    .spdx_id
                    .filter(|id| id != "NOASSERTION")
                    .or(license.name)
            }),
            language: repo.language,
        }
    }
}

/// A user, as lists of them come.
#[derive(Deserialize)]
pub(crate) struct Login {
    pub(crate) login: String,
}

/// A milestone, as its list comes.
#[derive(Deserialize)]
pub(crate) struct WireMilestone {
    pub(crate) number: u64,
    pub(crate) title: String,
}
/// A file from the contents API.
#[derive(Deserialize)]
pub(crate) struct Contents {
    #[serde(default)]
    pub(crate) content: String,
    #[serde(default)]
    pub(crate) encoding: String,
    pub(crate) sha: String,
}

/// The README from the readme endpoint.
#[derive(Deserialize)]
pub(crate) struct WireReadme {
    #[serde(default)]
    pub(crate) content: String,
    #[serde(default)]
    pub(crate) encoding: String,
    #[serde(default)]
    pub(crate) path: String,
}
#[derive(Deserialize)]
pub(crate) struct WireRelease {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: String,
}

impl From<WireRelease> for Release {
    fn from(release: WireRelease) -> Self {
        Self {
            name: release
                .name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| release.tag_name.clone()),
            tag: release.tag_name,
            prerelease: release.prerelease,
            published_at: time(&release.published_at),
            url: release.html_url,
        }
    }
}
