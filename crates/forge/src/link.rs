//! What an address on a forge's site leads to, when it is something openAE
//! has a tab for.

use crate::remote::{RemoteRepo, parse_remote};

/// Something on a forge with a page of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WebItem {
    /// A pull request, by number.
    Pull(u64),
    /// An issue, by number.
    Issue(u64),
    /// A CI run, by id. A link to one of its jobs leads here too.
    Run(u64),
}

/// A pull request, issue or CI run, and the repo it is in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WebLink {
    /// The repo.
    pub repo: RemoteRepo,
    /// What in it.
    pub item: WebItem,
}

impl WebItem {
    /// What people call it, such as `PR #12`.
    pub fn label(self) -> String {
        match self {
            Self::Pull(number) => format!("PR #{number}"),
            Self::Issue(number) => format!("issue #{number}"),
            Self::Run(_) => "CI run".to_owned(),
        }
    }
}

impl WebLink {
    /// Its page.
    pub fn url(&self) -> String {
        let repo = self.repo.web_url();
        match self.item {
            WebItem::Pull(number) => format!("{repo}/pull/{number}"),
            WebItem::Issue(number) => format!("{repo}/issues/{number}"),
            WebItem::Run(id) => format!("{repo}/actions/runs/{id}"),
        }
    }

    /// What `address` leads to. `None` for any other page, and for an address
    /// of a comment or a file inside one: those say more than the tab would.
    pub fn parse(address: &str) -> Option<Self> {
        let rest = address
            .strip_prefix("https://")
            .or_else(|| address.strip_prefix("http://"))?;
        if rest.contains('#') {
            return None;
        }
        let rest = rest.split('?').next()?.trim_end_matches('/');
        let mut parts = rest.split('/');
        let (host, owner, name) = (parts.next()?, parts.next()?, parts.next()?);
        // Somebody's name in front of the host, or a port, is no forge's.
        if host.contains(['@', ':']) {
            return None;
        }
        let repo = parse_remote(host, &format!("{owner}/{name}"))?;
        if !repo
            .host
            .eq_ignore_ascii_case(host.trim_start_matches("www."))
        {
            return None;
        }
        let rest: Vec<&str> = parts.collect();
        let item = match rest.as_slice() {
            ["pull", number] => WebItem::Pull(number.parse().ok()?),
            ["issues", number] => WebItem::Issue(number.parse().ok()?),
            ["actions", "runs", id] | ["actions", "runs", id, "job" | "attempts", _] => {
                WebItem::Run(id.parse().ok()?)
            }
            _ => return None,
        };
        Some(Self { repo, item })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_for_what_it_leads_to() {
        let item = |address: &str| WebLink::parse(address).map(|link| link.item);
        let repo = "https://github.com/octo/app";
        assert_eq!(item(&format!("{repo}/pull/12")), Some(WebItem::Pull(12)));
        assert_eq!(item(&format!("{repo}/pull/12/")), Some(WebItem::Pull(12)));
        assert_eq!(item(&format!("{repo}/issues/3")), Some(WebItem::Issue(3)));
        assert_eq!(
            item(&format!("{repo}/actions/runs/77/job/8")),
            Some(WebItem::Run(77))
        );
        for other in [
            repo.to_owned(),
            format!("{repo}/pull/12/files"),
            format!("{repo}/pull/12#issuecomment-1"),
            format!("{repo}/pull/x"),
            "https://github.com.evil.example/octo/app/pull/1".to_owned(),
            "https://me@github.com/octo/app/pull/1".to_owned(),
            "file:///octo/app/pull/1".to_owned(),
        ] {
            assert_eq!(item(&other), None, "{other}");
        }
    }

    #[test]
    fn a_link_gives_its_address_back() {
        for address in [
            "https://github.com/octo/app/pull/12",
            "https://github.com/octo/app/issues/3",
            "https://github.com/octo/app/actions/runs/77",
        ] {
            assert_eq!(WebLink::parse(address).expect("a link").url(), address);
        }
    }
}
