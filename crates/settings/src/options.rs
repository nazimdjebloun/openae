//! The choices behind single settings.

use serde::{Deserialize, Serialize};

/// Which palette the app wears.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePref {
    /// The dark glass palette.
    #[default]
    Dark,
    /// The light glass palette.
    Light,
    /// Follow the operating system's appearance.
    System,
}

impl ThemePref {
    /// The appearance this comes to, given the operating system's.
    pub fn appearance(self, system_light: bool) -> Appearance {
        match self {
            Self::Dark => Appearance::Dark,
            Self::Light => Appearance::Light,
            Self::System if system_light => Appearance::Light,
            Self::System => Appearance::Dark,
        }
    }
}

/// One half of a theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Appearance {
    /// Light text on dark surfaces.
    #[default]
    Dark,
    /// Dark text on light surfaces.
    Light,
}

/// What material sits behind the window's glass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropPref {
    /// Acrylic blur.
    #[default]
    Acrylic,
    /// Mica backdrop.
    Mica,
    /// No backdrop; the window is opaque.
    Solid,
}

/// Which side of the window the rail and the sidebar beside it sit on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarSide {
    /// On the left edge.
    #[default]
    Left,
    /// On the right edge.
    Right,
}

/// Which edge the icon rail sits on. `Match` follows the sidebar's side.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailSide {
    /// On the left edge.
    Left,
    /// On the right edge.
    Right,
    /// Follow the sidebar's side.
    #[default]
    Match,
}

impl RailSide {
    /// The side the rail actually takes for `sidebar`.
    pub fn resolve(self, sidebar: SidebarSide) -> SidebarSide {
        match self {
            Self::Left => SidebarSide::Left,
            Self::Right => SidebarSide::Right,
            Self::Match => sidebar,
        }
    }
}

/// How tightly rows, tabs and spacing are packed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    /// Tight rows and gaps.
    Compact,
    /// The standard spacing.
    #[default]
    Default,
    /// Looser rows and gaps.
    Roomy,
}

impl Density {
    /// The multiplier applied to spacing and row heights.
    pub fn scale(self) -> f32 {
        match self {
            Self::Compact => 0.85,
            Self::Default => 1.0,
            Self::Roomy => 1.18,
        }
    }
}

/// The space between the sidebar and the content.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarGap {
    /// The two cards touch.
    None,
    /// A hairline of daylight.
    Small,
    /// The standard gap.
    #[default]
    Medium,
    /// The cards stand well apart.
    Large,
}

impl SidebarGap {
    /// The gap in pixels.
    pub fn pixels(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Small => 4,
            Self::Medium => 8,
            Self::Large => 16,
        }
    }

    /// The step nearest a gap of `pixels`, for files that kept a number.
    pub fn from_pixels(pixels: u64) -> Self {
        match pixels {
            0 => Self::None,
            1..=5 => Self::Small,
            6..=12 => Self::Medium,
            _ => Self::Large,
        }
    }
}

/// Reads a [`SidebarGap`] from its name, or from the pixel count that
/// files written before the steps existed keep.
pub(crate) fn sidebar_gap<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<SidebarGap, D::Error> {
    struct Gap;

    impl<'de> serde::de::Visitor<'de> for Gap {
        type Value = SidebarGap;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("none, small, medium or large")
        }

        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<SidebarGap, E> {
            match value {
                "none" => Ok(SidebarGap::None),
                "small" => Ok(SidebarGap::Small),
                "medium" => Ok(SidebarGap::Medium),
                "large" => Ok(SidebarGap::Large),
                _ => Err(E::unknown_variant(
                    value,
                    &["none", "small", "medium", "large"],
                )),
            }
        }

        fn visit_u64<E>(self, pixels: u64) -> Result<SidebarGap, E> {
            Ok(SidebarGap::from_pixels(pixels))
        }
    }

    deserializer.deserialize_any(Gap)
}

/// How often the app fetches from git remotes on its own, so the upstream
/// counts stay current without anyone pressing Fetch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoFetchPref {
    /// Never fetch on a timer. Manual fetch/pull still work.
    Off,
    /// Every three minutes (the original hardcoded cadence).
    #[default]
    Every3Min,
    /// Every ten minutes.
    Every10Min,
    /// Every thirty minutes.
    Every30Min,
}

impl AutoFetchPref {
    /// The interval in minutes, or `None` when off.
    pub fn minutes(self) -> Option<u16> {
        match self {
            Self::Off => None,
            Self::Every3Min => Some(3),
            Self::Every10Min => Some(10),
            Self::Every30Min => Some(30),
        }
    }
}

/// How many lines a terminal keeps above its screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scrollback {
    /// 1,000 lines.
    Short,
    /// 5,000 lines.
    #[default]
    Usual,
    /// 10,000 lines.
    Long,
    /// 50,000 lines.
    Longest,
}

impl Scrollback {
    /// Every choice, shortest first.
    pub const ALL: [Self; 4] = [Self::Short, Self::Usual, Self::Long, Self::Longest];

    /// The number of lines.
    pub fn lines(self) -> usize {
        match self {
            Self::Short => 1_000,
            Self::Usual => 5_000,
            Self::Long => 10_000,
            Self::Longest => 50_000,
        }
    }

    /// What to call it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Short => "1,000 lines",
            Self::Usual => "5,000 lines",
            Self::Long => "10,000 lines",
            Self::Longest => "50,000 lines",
        }
    }
}

/// How the explorer orders each folder's entries. Folders always come
/// first; this chooses the order within each kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExplorerSort {
    /// Case-insensitive name.
    #[default]
    Name,
    /// Most recently changed first.
    RecentlyModified,
    /// By file extension, then name.
    Extension,
}

/// Whether clicking a file row opens it at once, or needs a second click.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenClick {
    /// One click opens.
    #[default]
    Single,
    /// Two clicks open; one only selects.
    Double,
}

/// The smallest and largest sidebar width, in pixels.
pub const SIDEBAR_WIDTH_RANGE: std::ops::RangeInclusive<u16> = 265..=480;

/// The sidebar width when the user has never set one.
pub const DEFAULT_SIDEBAR_WIDTH: u16 = 265;

/// When tabs show their close button.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabClose {
    /// Only while the pointer is over the tab.
    #[default]
    OnHover,
    /// Always.
    Always,
}

/// Which session list the sidebar shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionFilter {
    /// Only openAE's own chats.
    #[default]
    #[serde(rename = "openae")]
    OpenAeSessions,
    /// Those, and the sessions providers have that belong to none of them.
    #[serde(rename = "all")]
    AllProviderSessions,
}

/// The spacing between lines of code.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineHeight {
    /// Tight.
    Tight,
    /// Normal.
    #[default]
    Normal,
    /// Relaxed.
    Relaxed,
}

impl LineHeight {
    /// The line height as a multiple of the font size.
    pub fn factor(self) -> f32 {
        match self {
            Self::Tight => 1.3,
            Self::Normal => 1.5,
            Self::Relaxed => 1.75,
        }
    }
}
