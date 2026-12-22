use std::ops::Range;
use std::time::Instant;

use settings::SyntaxRole;
use syntect::parsing::{ScopeStack, SyntaxReference};

use super::rules::{Paint, Painter};
use super::styles::Inks;
use super::{
    Highlights, LONG_LINE_BYTES, Resume, find_syntax, look_ahead, parse_slice, resolve_styles,
};

const FN: Paint = Paint::Role(SyntaxRole::Declaration);

fn rust() -> &'static SyntaxReference {
    find_syntax("rs").expect("syntect knows Rust")
}

/// The text each highlight covers, with its paint.
fn named(text: &str, highlights: &Highlights) -> Vec<(Paint, String)> {
    highlights
        .iter()
        .map(|(range, name)| (*name, text[range.clone()].to_owned()))
        .collect()
}

#[test]
fn parsing_in_slices_gives_the_colors_of_one_parse() {
    let text: String = (0..400)
        .map(|n| {
            format!(
                "/* note {n}\n   still a comment */ fn f{n}() -> u32 {{ \"s\".len() as u32 }}\n"
            )
        })
        .collect();
    let whole = parse_slice(&text, &mut Resume::start(rust()), None);

    let mut resume = Resume::start(rust());
    let mut sliced = Highlights::new();
    while resume.offset < text.len() {
        // A deadline already past: one check's worth of lines per slice.
        let slice = parse_slice(&text, &mut resume, Some(Instant::now()));
        for (range, name) in slice {
            match sliced.last_mut() {
                Some((last, last_name)) if last.end == range.start && *last_name == name => {
                    last.end = range.end;
                }
                _ => sliced.push((range, name)),
            }
        }
    }
    assert_eq!(sliced, whole);
    assert!(named(&text, &whole).contains(&(FN, "fn".into())));
}

#[test]
fn long_lines_are_skipped_and_the_lines_after_still_color() {
    let long = format!("let x = \"{}\";\n", "a".repeat(LONG_LINE_BYTES + 1));
    let text = format!("{long}fn after() {{}}\n");
    let highlights = parse_slice(&text, &mut Resume::start(rust()), None);
    assert!(
        highlights
            .iter()
            .all(|(range, _)| range.start >= long.len())
    );
    assert!(named(&text, &highlights).contains(&(FN, "fn".into())));
}

#[test]
fn a_look_ahead_starts_on_a_line_and_covers_the_view() {
    let text: String = (0..5000).map(|n| format!("fn f{n}() {{}}\n")).collect();
    let view = text.len() / 2 + 3;
    let (range, highlights) = look_ahead(rust(), &text, view);
    assert!(range.contains(&view));
    assert!(range.start == 0 || text.as_bytes()[range.start - 1] == b'\n');
    assert!(!highlights.is_empty());
    assert!(
        highlights
            .iter()
            .all(|(r, _)| range.start <= r.start && r.end <= range.end)
    );
}

#[test]
fn styles_cover_the_range_without_gaps() {
    let highlights = vec![(2..4, FN), (6..9, Paint::Role(SyntaxRole::String))];
    let runs = resolve_styles(&highlights, &(3..8), &Inks::now());
    let covered: Vec<Range<usize>> = runs.into_iter().map(|(range, _)| range).collect();
    assert_eq!(covered, vec![3..4, 4..6, 6..8]);
}

#[test]
fn scopes_take_the_paint_of_the_innermost_rule() {
    let role = |role| Some(Paint::Role(role));
    for (scopes, expected) in [
        (
            "source.ts meta.function-call.ts entity.name.function.ts",
            role(SyntaxRole::Function),
        ),
        (
            "source.json meta.mapping.key.json string.quoted.double.json",
            role(SyntaxRole::Attribute),
        ),
        (
            "source.json meta.mapping.value.json string.quoted.double.json",
            role(SyntaxRole::String),
        ),
        // A container of its own is no color of anything.
        ("source.json meta.structure.dictionary.json", None),
        ("source.js", None),
    ] {
        let scopes: ScopeStack = scopes.parse().expect("valid scopes");
        let mut found = None;
        Painter::default().paint("word", 0..4, &scopes, |_, paint| found = Some(paint));
        assert_eq!(found, expected, "{scopes:?}");
    }
}

#[test]
fn aliases_find_their_syntax() {
    // Extensions syntect's tokens don't name resolve to a real syntax, so
    // these files get highlighting rather than plain white code.
    assert_eq!(
        find_syntax("jsx").map(|s| s.name.as_str()),
        Some("TypeScriptReact")
    );
    assert_eq!(
        find_syntax("mjs").map(|s| s.name.as_str()),
        Some("JavaScript (Babel)")
    );
    assert_eq!(
        find_syntax("cjs").map(|s| s.name.as_str()),
        Some("JavaScript (Babel)")
    );
    assert_eq!(find_syntax("jsonc").map(|s| s.name.as_str()), Some("JSON"));
    assert_eq!(find_syntax("csproj").map(|s| s.name.as_str()), Some("XML"));
}

#[test]
fn header_inset_is_whole_pixels() {
    // A fractional strip rasterizes the top and right gaps of a header
    // action unevenly, so the inset derives from a whole-pixel strip.
    use crate::ui::tokens::size;
    let strip = size::tab_strip();
    let inset = size::header_action_inset();
    assert_eq!(
        strip % gpui_kit::px(1.),
        gpui_kit::px(0.),
        "tab strip {strip:?}"
    );
    assert_eq!(
        inset % gpui_kit::px(1.),
        gpui_kit::px(0.),
        "inset {inset:?}"
    );
    assert_eq!(strip, inset * 2. + gpui_kit::px(20.));
}

#[test]
fn extensions_and_odd_names_find_their_syntax() {
    for token in [
        "rs",
        "toml",
        "json",
        "ts",
        "py",
        "makefile",
        "dockerfile",
        "md",
    ] {
        assert!(find_syntax(token).is_some(), "{token}");
    }
    assert!(find_syntax("text").is_none());
}
