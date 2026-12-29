//! The agent harnesses the chat can drive, and the effort levels the
//! setup picker offers.
//!
//! This is presentation data only: models come from the live catalog in
//! [`crate::chat::store::ChatStore`], and nothing here starts a harness.
//!
//! Each harness's official mark lives under `assets/brands/` and is drawn
//! as a full-color SVG, so each keeps its owner's own palette (Claude's
//! coral, OpenCode's grey/white glyph, OpenAI's black or white blossom)
//! instead of being repainted. The marks are sized optically to match.

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{Div, Img, Pixels, div, px};

use crate::chat::store::HarnessKind;
use crate::ui::components::svg_image;
use crate::ui::runtime::{self, Appearance};
use crate::ui::tokens;

/// The smallest OpenCode's mark is drawn.
const OPENCODE_MIN: f32 = 14.;

/// An agent harness the chat can run on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Harness {
    Claude,
    OpenCode,
    Codex,
    Grok,
    Antigravity,
}

impl From<HarnessKind> for Harness {
    fn from(kind: HarnessKind) -> Self {
        match kind {
            HarnessKind::Claude => Self::Claude,
            HarnessKind::OpenCode => Self::OpenCode,
            HarnessKind::Codex => Self::Codex,
            HarnessKind::Grok => Self::Grok,
            HarnessKind::Antigravity => Self::Antigravity,
        }
    }
}

impl Harness {
    /// Every harness, in the order the picker shows them.
    pub const ALL: [Self; 5] = [
        Self::Claude,
        Self::OpenCode,
        Self::Codex,
        Self::Grok,
        Self::Antigravity,
    ];

    /// The harness's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::OpenCode => "OpenCode",
            Self::Codex => "Codex",
            Self::Grok => "Grok",
            Self::Antigravity => "Antigravity",
        }
    }

    /// Who makes it, under its name.
    pub fn maker(self) -> &'static str {
        match self {
            Self::Claude => "Anthropic",
            Self::OpenCode => "OpenCode",
            Self::Codex => "OpenAI",
            Self::Grok => "SpaceXSI",
            Self::Antigravity => "Google",
        }
    }

    /// The official brand mark for `appearance`: the official dark/light
    /// variant where the brand supplies one, otherwise the brand's full-color
    /// mark (Claude's coral symbol).
    pub fn logo_path(self, appearance: Appearance) -> &'static str {
        match (self, appearance) {
            (Self::Claude, Appearance::Dark) => "brands/claude-dark.svg",
            (Self::Claude, Appearance::Light) => "brands/claude-light.svg",
            (Self::OpenCode, Appearance::Dark) => "brands/opencode-dark.svg",
            (Self::OpenCode, Appearance::Light) => "brands/opencode-light.svg",
            (Self::Codex, Appearance::Dark) => "brands/codex-dark.svg",
            (Self::Codex, Appearance::Light) => "brands/codex-light.svg",
            (Self::Grok, Appearance::Dark) => "brands/grok-dark.svg",
            (Self::Grok, Appearance::Light) => "brands/grok-light.svg",
            (Self::Antigravity, Appearance::Dark) => "brands/antigravity-dark.svg",
            (Self::Antigravity, Appearance::Light) => "brands/antigravity-light.svg",
        }
    }

    /// The harness's official mark at `size`, in its own colors, rasterized
    /// at its drawn size so it stays sharp and readable even at small sizes.
    /// The marks' boxes differ, so each is scaled so its *inked* height
    /// lands on `size` — otherwise the three read at different sizes and
    /// never line up in a row:
    ///
    /// - Claude's burst fills its 100×100 box, with a small margin for
    ///   its thin spikes to survive rasterization.
    /// - OpenCode's mark fills its tall 240×300 box edge to edge, so it
    ///   is drawn at size (fit into the square box by height), but never
    ///   under [`OPENCODE_MIN`], where its hollow frame reads as a missing
    ///   glyph.
    /// - OpenAI's blossom glyph occupies only the middle half of its
    ///   716×716 canvas, so it is drawn about twice size to compensate.
    pub fn logo(self, size: Pixels) -> Img {
        let size = match self {
            Self::Claude => size * 1.05,
            Self::OpenCode => size.max(px(OPENCODE_MIN)),
            Self::Codex => size * 1.95,
            Self::Grok => size * 1.02,
            Self::Antigravity => size * 1.0,
        };
        svg_image(self.logo_path(runtime::palette().appearance), size)
    }

    /// The mark in a square every harness fills alike, for lists where the
    /// names line up beside it.
    pub fn mark(self) -> Div {
        div()
            .size(tokens::chat::PROVIDER_MARK)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(self.logo(tokens::chat::PROVIDER_LOGO))
    }
}

/// The mark of a chat whose agent isn't picked yet.
pub fn no_agent(size: Pixels) -> Icon {
    Icon::new(IconName::MessageSquare)
        .size(size)
        .flex_shrink_0()
        .text_color(tokens::color::text_tertiary())
}

/// The model's own display name with any provider/brand prefix removed, so
/// rows say "Big Pickle" rather than "OpenCode Big Pickle".
pub fn display_model_name(name: &str) -> String {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["opencode", "open code"] {
        if lower.starts_with(prefix) {
            let after = trimmed[prefix.len()..].trim_start_matches([' ', '-', '/', ':', '|']);
            if !after.is_empty() {
                return after.to_owned();
            }
        }
    }
    trimmed.to_owned()
}
