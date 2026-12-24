//! Reading a file for the viewer: size limit, BOM and UTF-16 detection,
//! binary detection, lossy UTF-8, line endings, and the highlighter language
//! for its name.

use std::borrow::Cow;
use std::fs;
use std::io;
use std::path::Path;

/// Files above this size are not opened in the viewer.
pub const MAX_PREVIEW_BYTES: u64 = 8 * 1024 * 1024;

/// How many leading bytes are searched for a NUL to call a file binary.
pub const BINARY_SNIFF_BYTES: usize = 8000;

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
const UTF16_LE_BOM: &[u8] = &[0xFF, 0xFE];
const UTF16_BE_BOM: &[u8] = &[0xFE, 0xFF];

/// Why a file can't be shown as text. `Display` is the message the viewer shows.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// The file is over the size limit.
    #[error("File is too large to preview ({:.1} MB)", mebibytes(.bytes))]
    TooLarge {
        /// The file's size.
        bytes: u64,
    },
    /// A NUL byte appeared in the first [`BINARY_SNIFF_BYTES`] bytes.
    #[error("Binary file — no preview")]
    Binary,
    /// The file is gone: deleted, or renamed away.
    #[error("File deleted")]
    Deleted,
    /// Git LFS keeps this version, and it isn't on this computer.
    #[error("Kept in Git LFS, and not downloaded")]
    NotDownloaded,
    /// The file couldn't be read.
    #[error("{0}")]
    Io(#[from] io::Error),
}

fn mebibytes(bytes: &u64) -> f64 {
    *bytes as f64 / (1024.0 * 1024.0)
}

/// How a file's bytes were turned into text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    /// UTF-8 without a BOM (also the fallback for anything undetected).
    Utf8,
    /// UTF-8 with a leading BOM.
    Utf8Bom,
    /// UTF-16 little endian, with a BOM.
    Utf16Le,
    /// UTF-16 big endian, with a BOM.
    Utf16Be,
}

/// The line ending most lines of a file use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineEnding {
    /// `\n`.
    #[default]
    Lf,
    /// `\r\n`.
    CrLf,
}

/// File contents decoded for display. `text` always uses `\n` line endings;
/// `line_ending` records what the file had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    /// The text, with `\r\n` turned into `\n`.
    pub text: String,
    /// The encoding that was detected.
    pub encoding: TextEncoding,
    /// The line ending most lines used.
    pub line_ending: LineEnding,
}

/// Reads `path` as text for the viewer, refusing files over `max_bytes`.
pub fn load_text(path: &Path, max_bytes: u64) -> Result<Decoded, LoadError> {
    decode_text(load_bytes(path, max_bytes)?)
}

/// Reads `path` as it is, refusing files over `max_bytes`.
pub fn load_bytes(path: &Path, max_bytes: u64) -> Result<Vec<u8>, LoadError> {
    let gone = |err: io::Error| match err.kind() {
        io::ErrorKind::NotFound => LoadError::Deleted,
        _ => LoadError::Io(err),
    };
    let bytes = fs::metadata(path).map_err(gone)?.len();
    if bytes > max_bytes {
        return Err(LoadError::TooLarge { bytes });
    }
    fs::read(path).map_err(gone)
}

/// Turns file contents into display text.
///
/// A BOM decides the encoding first. Without one, a NUL near the start means
/// binary; otherwise the bytes are read as UTF-8, with invalid sequences
/// replaced by U+FFFD. A trailing odd byte in UTF-16 becomes U+FFFD.
pub fn decode_text(bytes: Vec<u8>) -> Result<Decoded, LoadError> {
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(UTF8_BOM) {
        (
            String::from_utf8_lossy(rest).into_owned(),
            TextEncoding::Utf8Bom,
        )
    } else if let Some(rest) = bytes.strip_prefix(UTF16_LE_BOM) {
        (utf16_lossy(rest, u16::from_le_bytes), TextEncoding::Utf16Le)
    } else if let Some(rest) = bytes.strip_prefix(UTF16_BE_BOM) {
        (utf16_lossy(rest, u16::from_be_bytes), TextEncoding::Utf16Be)
    } else {
        let sniffed = &bytes[..bytes.len().min(BINARY_SNIFF_BYTES)];
        if sniffed.contains(&0) {
            return Err(LoadError::Binary);
        }
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
        };
        (text, TextEncoding::Utf8)
    };
    let line_ending = line_ending(&text);
    let text = if text.contains("\r\n") {
        text.replace("\r\n", "\n")
    } else {
        text
    };
    Ok(Decoded {
        text,
        encoding,
        line_ending,
    })
}

fn utf16_lossy(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let (pairs, rest) = bytes.as_chunks::<2>();
    let units: Vec<u16> = pairs.iter().map(|&pair| unit(pair)).collect();
    let mut text = String::from_utf16_lossy(&units);
    if !rest.is_empty() {
        text.push(char::REPLACEMENT_CHARACTER);
    }
    text
}

/// The line ending used by most lines; `Lf` when there are none or it's a tie.
pub fn line_ending(text: &str) -> LineEnding {
    let newlines = text.matches('\n').count();
    let crlf = text.matches("\r\n").count();
    if crlf > newlines - crlf {
        LineEnding::CrLf
    } else {
        LineEnding::Lf
    }
}

/// Language token for the highlighter (syntect matches extensions and names):
/// a few well-known file names, else the lowercased extension, else `text`.
pub fn language_for(path: &Path) -> Cow<'static, str> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match name.as_str() {
        "dockerfile" => return Cow::Borrowed("dockerfile"),
        "makefile" | "gnumakefile" => return Cow::Borrowed("makefile"),
        "cargo.lock" => return Cow::Borrowed("toml"),
        _ => {}
    }
    match path.extension() {
        Some(ext) => Cow::Owned(ext.to_string_lossy().to_ascii_lowercase()),
        None => Cow::Borrowed("text"),
    }
}

/// The language's name as people say it, for the status bar: `Rust` for
/// `main.rs`, `Plain Text` for anything not known.
pub fn language_name(path: &Path) -> &'static str {
    match &*language_for(path) {
        "rs" => "Rust",
        "toml" => "TOML",
        "md" | "markdown" | "mdx" => "Markdown",
        "json" => "JSON",
        "jsonc" | "json5" => "JSON with Comments",
        "js" | "mjs" | "cjs" => "JavaScript",
        "jsx" => "JavaScript JSX",
        "ts" | "mts" | "cts" => "TypeScript",
        "tsx" => "TypeScript JSX",
        "py" | "pyi" => "Python",
        "go" => "Go",
        "c" | "h" => "C",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => "C++",
        "cs" => "C#",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "swift" => "Swift",
        "rb" => "Ruby",
        "php" => "PHP",
        "html" | "htm" => "HTML",
        "css" => "CSS",
        "scss" => "SCSS",
        "less" => "Less",
        "vue" => "Vue",
        "svelte" => "Svelte",
        "yaml" | "yml" => "YAML",
        "xml" | "svg" | "xaml" | "csproj" => "XML",
        "sh" | "bash" | "zsh" => "Shell Script",
        "ps1" | "psm1" | "psd1" => "PowerShell",
        "bat" | "cmd" => "Batch",
        "sql" => "SQL",
        "lua" => "Lua",
        "zig" => "Zig",
        "dart" => "Dart",
        "ex" | "exs" => "Elixir",
        "hs" => "Haskell",
        "scala" => "Scala",
        "r" => "R",
        "proto" => "Protocol Buffers",
        "graphql" | "gql" => "GraphQL",
        "nix" => "Nix",
        "tf" => "Terraform",
        "ini" | "cfg" => "INI",
        "csv" => "CSV",
        "log" => "Log",
        "dockerfile" => "Dockerfile",
        "makefile" => "Makefile",
        _ => "Plain Text",
    }
}

/// How a file indents its lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indent {
    /// A tab per level.
    Tabs,
    /// This many spaces per level.
    Spaces(u8),
}

/// Guesses how `text` indents, from its first lines: tabs when more lines
/// start with a tab than with spaces, else the step most often taken
/// between one line's indent and the next. `None` when nothing is indented.
pub fn detect_indent(text: &str) -> Option<Indent> {
    /// Enough lines to tell; a huge file costs no more.
    const LINES: usize = 10_000;
    let mut tabs = 0usize;
    let mut spaced = 0usize;
    // How often each step (1 to 8 spaces) appears.
    let mut steps = [0usize; 9];
    let mut previous = 0usize;
    for line in text.lines().take(LINES) {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent > 0 {
            spaced += 1;
        }
        let step = indent.abs_diff(previous);
        if (1..steps.len()).contains(&step) {
            steps[step] += 1;
        }
        previous = indent;
    }
    if tabs == 0 && spaced == 0 {
        return None;
    }
    if tabs > spaced {
        return Some(Indent::Tabs);
    }
    // The most common step; a tie goes to the wider one.
    let (step, count) = steps
        .iter()
        .enumerate()
        .max_by_key(|&(step, count)| (*count, step))
        .expect("steps is not empty");
    let step = if *count == 0 { 4 } else { step };
    Some(Indent::Spaces(step as u8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::prelude::*;

    fn utf16(text: &str, bom: &[u8], unit: fn(u16) -> [u8; 2]) -> Vec<u8> {
        let mut bytes = bom.to_vec();
        bytes.extend(text.encode_utf16().flat_map(unit));
        bytes
    }

    #[test]
    fn plain_utf8() {
        let decoded = decode_text(b"fn main() {}\n".to_vec()).unwrap();
        assert_eq!(decoded.text, "fn main() {}\n");
        assert_eq!(decoded.encoding, TextEncoding::Utf8);
        assert_eq!(decoded.line_ending, LineEnding::Lf);
    }

    #[test]
    fn utf8_bom_is_stripped() {
        let decoded = decode_text(b"\xEF\xBB\xBFh\xC3\xA9llo".to_vec()).unwrap();
        assert_eq!(decoded.text, "héllo");
        assert_eq!(decoded.encoding, TextEncoding::Utf8Bom);
    }

    #[test]
    fn utf16_le() {
        let bytes = utf16("añb\r\nc", UTF16_LE_BOM, u16::to_le_bytes);
        let decoded = decode_text(bytes).unwrap();
        assert_eq!(decoded.text, "añb\nc");
        assert_eq!(decoded.encoding, TextEncoding::Utf16Le);
        assert_eq!(decoded.line_ending, LineEnding::CrLf);
    }

    #[test]
    fn utf16_be() {
        let bytes = utf16("x\u{1F600}y", UTF16_BE_BOM, u16::to_be_bytes);
        let decoded = decode_text(bytes).unwrap();
        assert_eq!(decoded.text, "x\u{1F600}y");
        assert_eq!(decoded.encoding, TextEncoding::Utf16Be);
    }

    #[test]
    fn utf16_odd_length_ends_in_replacement() {
        let mut bytes = utf16("ab", UTF16_LE_BOM, u16::to_le_bytes);
        bytes.push(b'c');
        let decoded = decode_text(bytes).unwrap();
        assert_eq!(decoded.text, "ab\u{FFFD}");
    }

    #[test]
    fn empty_file() {
        let decoded = decode_text(Vec::new()).unwrap();
        assert_eq!(decoded.text, "");
        assert_eq!(decoded.encoding, TextEncoding::Utf8);
        assert_eq!(decoded.line_ending, LineEnding::Lf);
    }

    #[test]
    fn only_a_bom() {
        for (bom, encoding) in [
            (UTF8_BOM, TextEncoding::Utf8Bom),
            (UTF16_LE_BOM, TextEncoding::Utf16Le),
            (UTF16_BE_BOM, TextEncoding::Utf16Be),
        ] {
            let decoded = decode_text(bom.to_vec()).unwrap();
            assert_eq!(decoded.text, "");
            assert_eq!(decoded.encoding, encoding);
        }
    }

    #[test]
    fn nul_without_bom_is_binary() {
        let err = decode_text(b"\x89PNG\r\n\x1a\n\0\0\0".to_vec()).unwrap_err();
        assert!(matches!(err, LoadError::Binary));
    }

    #[test]
    fn invalid_utf8_is_replaced() {
        let decoded = decode_text(b"a\xFFb".to_vec()).unwrap();
        assert_eq!(decoded.text, "a\u{FFFD}b");
    }

    #[test]
    fn crlf_is_normalized() {
        let decoded = decode_text(b"one\r\ntwo\r\nthree\n".to_vec()).unwrap();
        assert_eq!(decoded.text, "one\ntwo\nthree\n");
        assert_eq!(decoded.line_ending, LineEnding::CrLf);
    }

    #[test]
    fn mostly_lf_stays_lf() {
        assert_eq!(line_ending("a\nb\nc\r\n"), LineEnding::Lf);
        assert_eq!(line_ending("a\r\nb\n"), LineEnding::Lf);
        assert_eq!(line_ending("no newline"), LineEnding::Lf);
    }

    #[test]
    fn load_refuses_large_files() {
        let dir = assert_fs::TempDir::new().unwrap();
        let file = dir.child("big.txt");
        file.write_str("0123456789").unwrap();
        let err = load_text(file.path(), 4).unwrap_err();
        assert!(matches!(err, LoadError::TooLarge { bytes: 10 }));
        assert_eq!(load_text(file.path(), 10).unwrap().text, "0123456789");
    }

    #[test]
    fn a_missing_file_reads_as_deleted() {
        let dir = assert_fs::TempDir::new().unwrap();
        let err = load_text(&dir.path().join("gone.txt"), 10).unwrap_err();
        assert!(matches!(err, LoadError::Deleted));
        assert_eq!(err.to_string(), "File deleted");
    }

    #[test]
    fn language_tokens() {
        assert_eq!(language_for(Path::new("a/Dockerfile")), "dockerfile");
        assert_eq!(language_for(Path::new("Cargo.lock")), "toml");
        assert_eq!(language_for(Path::new("main.RS")), "rs");
        assert_eq!(language_for(Path::new("LICENSE")), "text");
    }

    #[test]
    fn language_names() {
        assert_eq!(language_name(Path::new("src/main.rs")), "Rust");
        assert_eq!(language_name(Path::new("App.TSX")), "TypeScript JSX");
        assert_eq!(language_name(Path::new("Cargo.lock")), "TOML");
        assert_eq!(language_name(Path::new("Makefile")), "Makefile");
        assert_eq!(language_name(Path::new("LICENSE")), "Plain Text");
        assert_eq!(language_name(Path::new("data.xyz")), "Plain Text");
    }

    #[test]
    fn indent_by_spaces_takes_the_usual_step() {
        let four = "fn a() {\n    if x {\n        y();\n    }\n}\n";
        assert_eq!(detect_indent(four), Some(Indent::Spaces(4)));
        let two = "a:\n  b:\n    c: 1\n  d: 2\n";
        assert_eq!(detect_indent(two), Some(Indent::Spaces(2)));
    }

    #[test]
    fn indent_by_tabs() {
        let text = "func a() {\n\tif x {\n\t\ty()\n\t}\n}\n";
        assert_eq!(detect_indent(text), Some(Indent::Tabs));
    }

    #[test]
    fn nothing_indented_has_no_indent() {
        assert_eq!(detect_indent("one\ntwo\n\n   \nthree\n"), None);
        assert_eq!(detect_indent(""), None);
    }

    #[test]
    fn blank_lines_do_not_count_as_steps() {
        let text = "a {\n    b\n\n    c\n        d\n}\n";
        assert_eq!(detect_indent(text), Some(Indent::Spaces(4)));
    }
}
