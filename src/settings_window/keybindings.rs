//! The Keybindings page: every command and the keys that run it, read from
//! the same registry the command palette uses. Read-only for now — the
//! bindings themselves are openAE's defaults, listed so they can be found.
//!
//! One compact row per command: the name on the left, its keys as keycap
//! chips on the right (`Ctrl` `Shift` `P`, alternatives joined by "or").
//! The settings search box filters by command name, group or keys —
//! typing `ctrl+shift+p` (or `ctrl shift p`) finds that binding.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, FontWeight, TestSupportExt as _, div};

use super::SettingsWindow;
use super::controls::{group_any, row_label};
use crate::commands::{COMMANDS, CommandSpec};
use crate::ui::tokens::radius;
use crate::ui::{color, size, space, text};

/// One key part in display form: `ctrl` reads "Ctrl", `pagedown` "Page Down".
fn part_display(part: &str) -> String {
    match part {
        "ctrl" => "Ctrl".to_owned(),
        "shift" => "Shift".to_owned(),
        "alt" => "Alt".to_owned(),
        "cmd" | "super" => "Cmd".to_owned(),
        "pageup" => "Page Up".to_owned(),
        "pagedown" => "Page Down".to_owned(),
        "escape" => "Esc".to_owned(),
        "tab" => "Tab".to_owned(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

/// One keycap: a lifted face with a deeper bottom edge, like a key.
fn keycap(label: String) -> Div {
    div()
        .h(size::keycap())
        .min_w(size::keycap())
        .px(space::s2())
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(radius::SM)
        .bg(color::control_hover())
        .border_1()
        .border_b(size::keycap_edge())
        .border_color(color::keycap_edge())
        .text_size(text::xs())
        .font_weight(FontWeight::MEDIUM)
        .text_color(color::text())
        .child(label)
}

/// A command's keys as keycaps, alternatives joined by a muted "or";
/// "—" when the command has no binding.
fn keys_chips(keys: &[&str]) -> AnyElement {
    if keys.is_empty() {
        return div()
            .text_size(text::sm())
            .text_color(color::text_tertiary())
            .child("\u{2014}")
            .into_any_element();
    }
    let mut chips = h_flex().gap(space::s1()).items_center().flex_shrink_0();
    for (alt, keystroke) in keys.iter().enumerate() {
        if alt > 0 {
            chips = chips.child(
                div()
                    .px(space::s1())
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child("or"),
            );
        }
        // GPUI keystroke syntax joins parts with hyphens: `ctrl-shift-p`.
        for (part_ix, part) in keystroke.split('-').enumerate() {
            if part_ix > 0 {
                chips = chips.child(
                    div()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child("+"),
                );
            }
            chips = chips.child(keycap(part_display(part)));
        }
    }
    chips.into_any_element()
}

/// Normalizes a search query so keys can be typed naturally: casefolded,
/// with spaces and hyphens read as `+` (so `ctrl shift p`, `ctrl-shift-p`
/// and `ctrl+shift+p` all mean the same thing).
fn normalize_query(query: &str) -> String {
    query
        .trim()
        .to_lowercase()
        .replace([' ', '-'], "+")
        .split('+')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("+")
}

/// Whether `spec` matches the (already normalized) query: by label, group
/// or any of its keys with separators normalized the same way.
fn spec_matches(spec: &CommandSpec, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    spec.label.to_lowercase().contains(query)
        || spec.group.to_lowercase().contains(query)
        || spec
            .default_keys
            .iter()
            .any(|keys| keys.replace('-', "+").contains(query))
}

impl SettingsWindow {
    pub(super) fn keybindings_page(&self, query: &str) -> Vec<Div> {
        let query = normalize_query(query);
        let mut groups: Vec<(&'static str, Vec<AnyElement>)> = Vec::new();
        let mut any_visible = false;
        for (ix, spec) in COMMANDS.iter().enumerate() {
            if !spec_matches(spec, &query) {
                continue;
            }
            any_visible = true;
            let row = h_flex()
                .id(format!("keybinding-{ix}"))
                .px(space::s4())
                .py(space::s2())
                .gap(space::s6())
                .items_center()
                .child(row_label(spec.label, ""))
                .child(keys_chips(spec.default_keys))
                .test_support()
                .into_any_element();
            match groups.iter_mut().find(|(group, _)| *group == spec.group) {
                Some((_, rows)) => rows.push(row),
                None => groups.push((spec.group, vec![row])),
            }
        }
        if !any_visible {
            return vec![div()
                .text_size(text::sm())
                .text_color(color::text_tertiary())
                .child(format!(
                    "No shortcuts match \u{201c}{query}\u{201d}. Try a command name or keys like `ctrl+p`."
                ))];
        }
        groups
            .into_iter()
            .map(|(title, rows)| group_any(title, rows))
            .collect()
    }
}
