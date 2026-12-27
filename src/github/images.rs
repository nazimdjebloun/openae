//! Pictures in GitHub text: a README's or a comment's images, read from
//! GitHub with the signed-in client and nothing from other sites.

use std::sync::Arc;

use forge::{Forge, RemoteRepo};
use gpui_kit::{App, ImageSource, SharedUri};

use super::forge_store::ForgeStore;
use crate::ui::pictures;

/// Where a piece of GitHub Markdown's pictures come from.
#[derive(Clone)]
pub(crate) struct Images {
    inner: Option<Arc<Inner>>,
}

struct Inner {
    forge: Arc<dyn Forge>,
    repo: RemoteRepo,
    /// The folder a relative link resolves from: the README's path, or
    /// empty for a comment at the repo's root.
    base_path: String,
    /// The branch a relative link reads, or `None` for the default branch.
    branch: Option<String>,
    version: u32,
}

impl Images {
    pub(crate) fn new(
        forge: Arc<dyn Forge>,
        repo: RemoteRepo,
        base_path: String,
        branch: Option<String>,
        version: u32,
    ) -> Self {
        Self {
            inner: Some(Arc::new(Inner {
                forge,
                repo,
                base_path,
                branch,
                version,
            })),
        }
    }

    /// The repo's GitHub client for a panel's comments or README.
    pub(crate) fn from_store(store: &ForgeStore, version: u32, cx: &App) -> Self {
        match store.client(cx) {
            Ok((repo, forge)) => Self::new(forge, repo, String::new(), None, version),
            Err(_) => Self { inner: None },
        }
    }

    /// The image source for one Markdown picture.
    pub(crate) fn source(&self, address: &SharedUri) -> ImageSource {
        let raw: &str = address;
        if raw
            .get(.."data:".len())
            .is_some_and(|kind| kind.eq_ignore_ascii_case("data:"))
        {
            return pictures::in_text(address);
        }
        let Some(inner) = &self.inner else {
            return pictures::unavailable();
        };
        if raw.starts_with("https://") || raw.starts_with("http://") {
            if !allowed_image_url(raw, &inner.repo.host) {
                return pictures::unavailable();
            }
            let (forge, url, version) = (inner.forge.clone(), raw.to_owned(), inner.version);
            return pictures::remote(format!("url:{url}"), version, move || {
                forge.image_bytes(&url).ok()
            });
        }
        let Some(path) = repo_relative(raw, &inner.base_path) else {
            return pictures::unavailable();
        };
        let (forge, repo, branch) = (
            inner.forge.clone(),
            inner.repo.clone(),
            inner.branch.clone(),
        );
        let key = format!(
            "github:{}/{}/{}@{}:{}",
            repo.host,
            repo.owner,
            repo.name,
            branch.as_deref().unwrap_or(""),
            path
        );
        let fetched_path = path;
        pictures::remote(key, inner.version, move || {
            forge
                .file_bytes(&repo, &fetched_path, branch.as_deref())
                .ok()
        })
    }
}

/// Whether `url` is a picture openAE will ask GitHub for: GitHub's own image
/// hosts only, never an arbitrary site.
pub(crate) fn allowed_image_url(url: &str, host: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host_part = authority.split(':').next().unwrap_or(authority);
    if host_part.eq_ignore_ascii_case(host) {
        return true;
    }
    host.eq_ignore_ascii_case("github.com")
        && matches!(
            host_part.to_ascii_lowercase().as_str(),
            "github.com"
                | "www.github.com"
                | "raw.githubusercontent.com"
                | "user-images.githubusercontent.com"
                | "private-user-images.githubusercontent.com"
        )
}

/// `from` as a path inside the repo, from the folder holding `readme`.
/// `None` for links that leave the repo or point at another site.
pub(crate) fn repo_relative(from: &str, readme: &str) -> Option<String> {
    let from = from.split(['?', '#']).next()?;
    if from.is_empty() || from.contains('\\') || from.starts_with("//") {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(from)
        .decode_utf8()
        .ok()?;
    let base = readme.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut parts: Vec<&str> = if decoded.starts_with('/') {
        Vec::new()
    } else {
        base.split('/').filter(|part| !part.is_empty()).collect()
    };
    for part in decoded.trim_start_matches('/').split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => {
                if other.contains(':') || other.contains('\0') {
                    return None;
                }
                parts.push(other);
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The styles a GitHub Markdown body needs before the text renderer sees it:
/// `<picture>` picked for the theme, and single images inside aligned HTML
/// kept centered (the renderer's aligned image-only paragraphs need an
/// inline run to line them up).
pub(crate) fn prepare_markdown(markdown: &str, dark: bool) -> String {
    let pictures = prepare_pictures(markdown, dark);
    prepare_aligned_image_paragraphs(&pictures)
}

fn prepare_pictures(markdown: &str, dark: bool) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some(start) = find_ci(rest, "<picture") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(open) = after.find('>') else {
            out.push_str(after);
            return out;
        };
        let Some(close) = find_ci(&after[open + 1..], "</picture>") else {
            out.push_str(after);
            return out;
        };
        let inner = &after[open + 1..open + 1 + close];
        let end = open + 1 + close + "</picture>".len();
        match picture_image(inner, dark) {
            Some(image) => out.push_str(&image),
            None => out.push_str(&after[..end]),
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// Turns an aligned HTML paragraph holding a picture into Markdown inside
/// an aligned `<div>`, with an invisible zero-width run in its paragraph.
/// The text renderer draws a lone HTML image as an unaligned block; in an
/// inline flow the picture takes the paragraph's alignment.
fn prepare_aligned_image_paragraphs(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some(start) = find_tag_start(rest, "p") {
        let after = &rest[start..];
        let Some(open_end) = after.find('>') else {
            out.push_str(after);
            return out;
        };
        let open = &after[..=open_end];
        let align = attr(open, "align").and_then(|align| {
            let align = align.trim().to_ascii_lowercase();
            matches!(align.as_str(), "center" | "right").then_some(align)
        });
        if let Some(align) = align
            && !open.ends_with("/>")
            && let Some(close) = find_ci(&after[open_end + 1..], "</p>")
        {
            let content_end = open_end + 1 + close;
            let content = after[open_end + 1..content_end].trim();
            if find_tag(content, "img").is_some() {
                out.push_str("<div align=\"");
                out.push_str(&align);
                out.push_str("\">\n\n&#8203;");
                out.push_str(content);
                out.push_str("\n\n</div>");
                rest = &after[content_end + "</p>".len()..];
                continue;
            }
        }
        out.push_str(&after[..=open_end]);
        rest = &after[open_end + 1..];
    }
    out.push_str(rest);
    out
}

fn picture_image(inner: &str, dark: bool) -> Option<String> {
    let image = find_tag(inner, "img")?;
    let source = find_sources(inner).into_iter().find(|source| {
        let media = attr(source, "media")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let scheme = if dark { "dark" } else { "light" };
        media.contains("prefers-color-scheme") && media.contains(scheme)
    });
    let chosen = source
        .and_then(|source| attr(source, "srcset"))
        .and_then(|set| set.split(',').next())
        .and_then(|first| first.split_whitespace().next());
    match chosen {
        Some(src) => Some(rewrite_img_src(image, src)),
        None => Some(image.to_owned()),
    }
}

fn rewrite_img_src(image: &str, src: &str) -> String {
    let escaped = src.replace('"', "&quot;");
    let mut out = format!("<img src=\"{escaped}\"");
    for (name, value) in attrs(image) {
        if name.eq_ignore_ascii_case("src") {
            continue;
        }
        let value = value.replace('"', "&quot;");
        out.push_str(&format!(" {name}=\"{value}\""));
    }
    out.push('>');
    out
}

/// Where an opening tag such as `<img ...>` starts in `text`.
fn find_tag_start(text: &str, name: &str) -> Option<usize> {
    let mut rest = text;
    let mut offset = 0;
    loop {
        let start = find_ci(rest, &format!("<{name}"))?;
        let after = &rest[start..];
        let next = after[name.len() + 1..].chars().next()?;
        if next.is_whitespace() || next == '>' || next == '/' {
            return Some(offset + start);
        }
        offset += start + 1;
        rest = &rest[start + 1..];
    }
}

/// The `name` opening tag (e.g. `<img ...>`) in `text`, with its `>`.
fn find_tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = find_tag_start(text, name)?;
    let end = text[start..].find('>')?;
    text.get(start..start + end + 1)
}

fn find_sources(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    let mut offset = 0;
    while let Some(start) = find_ci(rest, "<source") {
        let after = &rest[start..];
        let Some(end) = after.find('>') else {
            break;
        };
        if let Some(tag) = text.get(offset + start..offset + start + end + 1) {
            found.push(tag);
        }
        offset += start + end + 1;
        rest = &after[end + 1..];
    }
    found
}

fn attr<'a>(tag: &'a str, wanted: &str) -> Option<&'a str> {
    attrs(tag)
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
        .map(|(_, value)| value)
}

/// The attributes of an opening tag, in order.
fn attrs(tag: &str) -> Vec<(&str, &str)> {
    let mut found = Vec::new();
    let bytes = tag.as_bytes();
    let mut ix = bytes
        .iter()
        .position(|byte| byte.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    while ix < bytes.len() {
        while ix < bytes.len() && bytes[ix].is_ascii_whitespace() {
            ix += 1;
        }
        if ix >= bytes.len() || bytes[ix] == b'/' || bytes[ix] == b'>' {
            break;
        }
        let name_start = ix;
        while ix < bytes.len()
            && !bytes[ix].is_ascii_whitespace()
            && bytes[ix] != b'='
            && bytes[ix] != b'>'
        {
            ix += 1;
        }
        let name = &tag[name_start..ix];
        while ix < bytes.len() && bytes[ix].is_ascii_whitespace() {
            ix += 1;
        }
        if ix >= bytes.len() || bytes[ix] != b'=' {
            continue;
        }
        ix += 1;
        while ix < bytes.len() && bytes[ix].is_ascii_whitespace() {
            ix += 1;
        }
        if ix >= bytes.len() {
            break;
        }
        let value = if matches!(bytes[ix], b'"' | b'\'') {
            let quote = bytes[ix];
            ix += 1;
            let start = ix;
            while ix < bytes.len() && bytes[ix] != quote {
                ix += 1;
            }
            let value = &tag[start..ix];
            ix += usize::from(ix < bytes.len());
            value
        } else {
            let start = ix;
            while ix < bytes.len() && !bytes[ix].is_ascii_whitespace() && bytes[ix] != b'>' {
                ix += 1;
            }
            &tag[start..ix]
        };
        found.push((name, value));
    }
    found
}

fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    let hay = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() {
        return Some(0);
    }
    hay.windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::{allowed_image_url, prepare_markdown, repo_relative};

    #[test]
    fn relative_image_links_resolve_from_the_readme_folder() {
        assert_eq!(
            repo_relative("brand/icon.svg", "README.md").as_deref(),
            Some("brand/icon.svg")
        );
        assert_eq!(
            repo_relative("./images/image.png?raw=true#top", "docs/README.md").as_deref(),
            Some("docs/images/image.png")
        );
        assert_eq!(
            repo_relative("/assets/logo.svg", "docs/README.md").as_deref(),
            Some("assets/logo.svg")
        );
        assert_eq!(
            repo_relative("../brand/logo.svg", "docs/README.md").as_deref(),
            Some("brand/logo.svg")
        );
        assert_eq!(repo_relative("../../logo.svg", "docs/README.md"), None);
        assert_eq!(
            repo_relative("https://example.com/logo.svg", "README.md"),
            None
        );
        assert_eq!(repo_relative("//example.com/logo.svg", "README.md"), None);
        assert_eq!(repo_relative("", "README.md"), None);
    }

    #[test]
    fn image_urls_must_be_on_github() {
        assert!(allowed_image_url(
            "https://github.com/openae-samples/harbor/assets/1",
            "github.com"
        ));
        assert!(allowed_image_url(
            "https://raw.githubusercontent.com/openae-samples/harbor/main/logo.svg",
            "github.com"
        ));
        assert!(allowed_image_url(
            "https://user-images.githubusercontent.com/1/2.png",
            "github.com"
        ));
        assert!(!allowed_image_url("http://github.com/x.png", "github.com"));
        assert!(!allowed_image_url(
            "https://example.com/x.png",
            "github.com"
        ));
        assert!(!allowed_image_url(
            "https://github.com.evil.example/x.png",
            "github.com"
        ));
        assert!(allowed_image_url(
            "https://github.example.com/owner/repo/logo.png",
            "github.example.com"
        ));
    }

    #[test]
    fn picture_picks_the_dark_wordmark_in_the_dark_theme() {
        let readme = "<p align=\"center\">\n<picture>\n  <source media=\"(prefers-color-scheme: dark)\" srcset=\"brand/wordmark-dark.svg\">\n  <img src=\"brand/wordmark-light.svg\" height=\"60\" alt=\"openAE\">\n</picture>\n</p>";
        let dark = prepare_markdown(readme, true);
        assert!(
            dark.contains("<img src=\"brand/wordmark-dark.svg\" height=\"60\" alt=\"openAE\">"),
            "{dark}"
        );
        assert!(!dark.contains("<picture"), "{dark}");
        let light = prepare_markdown(readme, false);
        assert!(
            light.contains("<img src=\"brand/wordmark-light.svg\" height=\"60\" alt=\"openAE\">"),
            "{light}"
        );
        assert!(!light.contains("<picture"), "{light}");
    }

    #[test]
    fn aligned_single_images_get_an_inline_run() {
        let readme =
            "<p align=\"center\">\n  <img src=\"brand/icon.svg\" width=\"120\" alt=\"\">\n</p>";
        let prepared = prepare_markdown(readme, true);
        assert_eq!(
            prepared,
            "<div align=\"center\">\n\n&#8203;<img src=\"brand/icon.svg\" width=\"120\" alt=\"\">\n\n</div>"
        );
    }

    #[test]
    fn markdown_images_are_left_for_the_image_source() {
        let readme = "![logo](brand/icon.svg)\n\n[![badge](docs/badge.svg)](https://example.com)";
        assert_eq!(prepare_markdown(readme, true), readme);
    }

    #[test]
    fn this_readme_keeps_its_centered_logos() {
        let prepared = prepare_markdown(include_str!("../../README.md"), true);
        assert!(prepared.contains(
            "<div align=\"center\">\n\n&#8203;<img src=\"brand/wordmark-dark.svg\" height=\"60\" alt=\"openAE\">"
        ));
        assert!(prepared.contains(
            "<div align=\"center\">\n\n&#8203;<img src=\"brand/icon.svg\" width=\"120\" alt=\"\">"
        ));
        assert!(!prepared.contains("<picture"));
    }
}
