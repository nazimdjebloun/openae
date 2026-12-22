//! Addresses: what the user types, and which ones are on this computer.

use std::path::Path;

use url::{Host, Url};

/// The empty page.
pub const BLANK: &str = "about:blank";

/// Reads what was typed into the address bar or given by an agent:
/// `localhost:3000`, `3000`, `example.com`, a whole address, or a page of
/// the project such as `docs/index.html`. There is no search.
pub fn read(typed: &str, project: &Path) -> Result<Url, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err("Type an address, such as localhost:3000.".to_owned());
    }
    if typed == BLANK {
        return Url::parse(typed).map_err(|error| error.to_string());
    }
    // A bare port is the dev server's.
    let port = typed.strip_prefix(':').unwrap_or(typed);
    if port.parse::<u16>().is_ok_and(|port| port > 0) {
        return whole(&format!("http://localhost:{port}"), project);
    }
    if let Some((scheme, _)) = typed.split_once("://")
        && scheme.chars().all(|ch| ch.is_ascii_alphanumeric())
    {
        return whole(typed, project);
    }
    let path = typed.split(['?', '#']).next().unwrap_or(typed);
    if let Some(file) = in_project(&project.join(path), project) {
        return Url::from_file_path(file).map_err(|()| format!("{typed} can't be opened."));
    }
    let guess = format!("https://{typed}");
    let not_an_address = || format!("\"{typed}\" is not an address.");
    if typed.contains(char::is_whitespace) {
        return Err(not_an_address());
    }
    let url = Url::parse(&guess).map_err(|_| not_an_address())?;
    if is_local(&url) {
        return whole(&format!("http://{typed}"), project);
    }
    // `file` alone is a word, not a website.
    match url.host() {
        Some(Host::Domain(name)) if !name.contains('.') || name.starts_with('.') => {
            Err(not_an_address())
        }
        Some(_) => whole(&guess, project),
        None => Err(not_an_address()),
    }
}

fn whole(address: &str, project: &Path) -> Result<Url, String> {
    let url = Url::parse(address).map_err(|error| format!("{address}: {error}"))?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        "file" => url
            .to_file_path()
            .ok()
            .and_then(|file| in_project(&file, project))
            .map(|_| url)
            .ok_or_else(|| "Only files of this project can be opened.".to_owned()),
        scheme => Err(format!("{scheme}: addresses can't be opened.")),
    }
}

/// `file` when it is a file inside the project, links followed.
pub fn in_project(file: &Path, project: &Path) -> Option<std::path::PathBuf> {
    // Only looking at a network path already signs in to that computer.
    if cfg!(windows) && file.to_string_lossy().starts_with(r"\\") {
        return None;
    }
    let (real, project_real) = (file.canonicalize().ok()?, project.canonicalize().ok()?);
    (real.is_file() && real.starts_with(project_real)).then(|| file.to_path_buf())
}

/// `url` as the address field shows it: a page of the project by its path in
/// the project, as [`read`] takes it.
pub fn shown(url: &Url, project: &Path) -> String {
    let file = (url.scheme() == "file")
        .then(|| url.to_file_path().ok())
        .flatten();
    match file
        .as_deref()
        .and_then(|file| file.strip_prefix(project).ok())
    {
        Some(inside) => inside.to_string_lossy().replace('\\', "/"),
        None => url.to_string(),
    }
}

/// Whether `url` leads to this computer, or nowhere: a dev server, a file of
/// the project or an empty page.
pub fn is_local(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        None => matches!(url.scheme(), "file" | "about"),
    }
}

/// The addresses on this computer that `lines` name, the last one first and
/// each once: where the dev server in a terminal says it listens.
pub fn local_in(lines: &[String]) -> Vec<Url> {
    let mut found: Vec<Url> = Vec::new();
    for line in lines.iter().rev() {
        for (at, _) in line.match_indices("http") {
            let rest = &line[at..];
            if !rest.starts_with("http://") && !rest.starts_with("https://") {
                continue;
            }
            let ends = |ch: char| ch.is_whitespace() || "\"'`<>()[]{},;|".contains(ch);
            // The brackets of `http://[::1]:3000` are part of it.
            let six = rest.starts_with("http://[") || rest.starts_with("https://[");
            let from = rest.find(']').filter(|_| six).map_or(0, |at| at + 1);
            let end = rest[from..].find(ends).map_or(rest.len(), |end| from + end);
            let Ok(mut url) = Url::parse(rest[..end].trim_end_matches(['.', ':'])) else {
                continue;
            };
            if !is_local(&url) {
                continue;
            }
            // "Every address of this computer" is not one to visit.
            if matches!(url.host_str(), Some("0.0.0.0" | "[::]")) {
                let _ = url.set_host(Some("localhost"));
            }
            if !found.contains(&url) {
                found.push(url);
            }
        }
    }
    found
}

/// The site `url` is on, as the user is asked about it: its host, and the
/// port when it isn't the usual one.
pub fn site(url: &Url) -> String {
    let host = url.host_str().unwrap_or(url.scheme());
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use assert_fs::prelude::*;

    use super::*;

    #[test]
    fn typed_addresses_become_whole_ones() {
        let project = assert_fs::TempDir::new().expect("temp dir");
        project.child("docs/index.html").touch().expect("a page");
        let read = |typed: &str| read(typed, project.path()).map(|url| url.to_string());
        assert_eq!(read("3000").as_deref(), Ok("http://localhost:3000/"));
        assert_eq!(read(":5173").as_deref(), Ok("http://localhost:5173/"));
        assert_eq!(
            read("localhost:3000/a?b=1").as_deref(),
            Ok("http://localhost:3000/a?b=1")
        );
        assert_eq!(read("127.0.0.1:80").as_deref(), Ok("http://127.0.0.1/"));
        assert_eq!(
            read("example.com/x").as_deref(),
            Ok("https://example.com/x")
        );
        assert_eq!(
            read("http://example.com").as_deref(),
            Ok("http://example.com/")
        );
        assert!(read("docs/index.html").is_ok_and(|url| url.starts_with("file:///")));
        let page = super::read("docs/index.html", project.path()).expect("a page");
        assert_eq!(shown(&page, project.path()), "docs/index.html");
        for wrong in [
            "",
            "how to center a div",
            "word",
            "javascript:alert(1)",
            "data:text/html,x",
            "chrome://settings",
        ] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_files_of_the_project_open() {
        let outside = assert_fs::NamedTempFile::new("secret.html").expect("temp file");
        outside.touch().expect("a file");
        let project = assert_fs::TempDir::new().expect("temp dir");
        let address = Url::from_file_path(outside.path()).expect("an address");
        assert!(read(address.as_str(), project.path()).is_err());
        assert!(read("../secret.html", project.path()).is_err());
    }

    #[test]
    fn dev_servers_are_found_in_what_they_print() {
        let lines = [
            "Listening on http://0.0.0.0:8000.",
            "  \u{279c}  Local:   http://localhost:5173/",
            "  \u{279c}  Network: http://192.168.1.4:5173/",
            "docs at https://vite.dev and [http://[::1]:3000/a](x)",
            "again http://localhost:5173/, thanks",
        ]
        .map(str::to_owned);
        let found: Vec<String> = local_in(&lines).iter().map(Url::to_string).collect();
        assert_eq!(
            found,
            [
                "http://localhost:5173/",
                "http://[::1]:3000/a",
                "http://localhost:8000/"
            ]
        );
    }

    #[test]
    fn this_computer_is_told_from_the_rest() {
        let local = |address: &str| is_local(&Url::parse(address).expect(address));
        for address in [
            "http://localhost:3000",
            "http://app.localhost",
            "http://127.0.0.2",
            "http://[::1]:8080",
            "about:blank",
        ] {
            assert!(local(address), "{address}");
        }
        for address in [
            "http://localhost.evil.com",
            "http://192.168.1.2",
            "https://example.com",
            "http://127.0.0.1.nip.io",
        ] {
            assert!(!local(address), "{address}");
        }
    }
}
