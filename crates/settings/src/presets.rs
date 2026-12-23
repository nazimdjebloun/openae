//! The built-in themes. Each one is a pair, dark and light, and the Dark,
//! Light and System setting picks the half on show.
//!
//! Both halves are built the same way. The card (code, chat) is the end of
//! the scale: darkest in dark, whitest in light. The window around it is a
//! step toward the middle, and controls another. Added is green and removed
//! is red. `ui::runtime` checks in its tests that every half stays readable,
//! in a diff and over glass too.

use crate::code_theme::{GitThemeColors, SyntaxThemeColors};
use crate::theme::CustomThemeColors;
use crate::{Appearance, ColorRole};

/// A built-in theme.
#[derive(Debug)]
pub struct Preset {
    /// What `settings.json` calls it. Never changes.
    pub id: &'static str,
    /// The name shown.
    pub name: &'static str,
    /// A few words on its look.
    pub subtitle: &'static str,
    dark: Shades,
    light: Shades,
}

/// One half of a [`Preset`], as `#rrggbb`. The lines and fills of the
/// interface are made from its text color.
#[derive(Debug)]
struct Shades {
    accent: &'static str,
    window: &'static str,
    card: &'static str,
    panel: &'static str,
    raised: &'static str,
    overlay: &'static str,
    /// Primary, secondary and muted.
    text: [&'static str; 3],
    /// The text cursor, when it isn't the accent.
    cursor: Option<&'static str>,
    line_number: &'static str,
    /// Success, warning, danger and info. Git's added, modified, deleted and
    /// renamed are these too.
    status: [&'static str; 4],
    untracked: &'static str,
    conflicted: &'static str,
    /// In the order of [`crate::SyntaxRole::ALL`].
    syntax: [&'static str; 12],
}

/// How strongly the lines and fills of a half are drawn, as the two hex
/// digits of their alpha.
struct Strengths {
    border: &'static str,
    border_subtle: &'static str,
    hover: &'static str,
    selected: &'static str,
    /// Percent; full washes drown the code on them.
    diff_wash: u8,
}

const DARK: Strengths = Strengths {
    border: "2e",
    border_subtle: "1f",
    hover: "12",
    selected: "21",
    diff_wash: 62,
};

const LIGHT: Strengths = Strengths {
    border: "33",
    border_subtle: "21",
    hover: "0f",
    selected: "1c",
    diff_wash: 80,
};

impl Preset {
    /// The theme worn when none was picked. Its accent is the user's accent
    /// setting.
    pub fn default_theme() -> &'static Self {
        &PRESETS[0]
    }

    /// The theme called `id` in the settings, if there is one.
    pub fn by_id(id: &str) -> Option<&'static Self> {
        PRESETS.iter().find(|preset| preset.id == id)
    }

    /// Whether this is [`Preset::default_theme`].
    pub fn is_default(&self) -> bool {
        self.id == Self::default_theme().id
    }

    /// The colors of the half for `appearance`.
    pub fn colors(&self, appearance: Appearance) -> CustomThemeColors {
        let (shades, strengths) = match appearance {
            Appearance::Dark => (&self.dark, DARK),
            Appearance::Light => (&self.light, LIGHT),
        };
        let own = |hex: &str| Some(hex.to_owned());
        let [text, text_secondary, text_tertiary] = shades.text;
        let [success, warning, danger, info] = shades.status;
        let ink = |alpha: &str| Some(format!("{text}{alpha}"));
        let [
            keyword,
            declaration,
            type_,
            function,
            string,
            number,
            constant,
            variable,
            parameter,
            attribute,
            punctuation,
            comment,
        ] = shades.syntax;
        CustomThemeColors {
            accent: (!self.is_default()).then(|| shades.accent.to_owned()),
            window: own(shades.window),
            sunken: own(shades.card),
            panel: own(shades.panel),
            raised: own(shades.raised),
            overlay: own(shades.overlay),
            text: own(text),
            text_secondary: own(text_secondary),
            text_tertiary: own(text_tertiary),
            border: ink(strengths.border),
            border_subtle: ink(strengths.border_subtle),
            hover: ink(strengths.hover),
            selected: ink(strengths.selected),
            success: own(success),
            warning: own(warning),
            danger: own(danger),
            info: own(info),
            cursor: shades.cursor.map(str::to_owned),
            // Follows the accent.
            selection: None,
            line_number: own(shades.line_number),
            git: GitThemeColors {
                modified: own(warning),
                added: own(success),
                deleted: own(danger),
                renamed: own(info),
                untracked: own(shades.untracked),
                conflicted: own(shades.conflicted),
            },
            syntax: SyntaxThemeColors {
                keyword: own(keyword),
                declaration: own(declaration),
                type_: own(type_),
                function: own(function),
                string: own(string),
                number: own(number),
                constant: own(constant),
                variable: own(variable),
                parameter: own(parameter),
                attribute: own(attribute),
                punctuation: own(punctuation),
                comment: own(comment),
            },
            card_glass: None,
            diff_wash: Some(strengths.diff_wash),
        }
    }

    /// The preset `colors` came from, when an openAE that kept a preset as
    /// loose dark colors wrote them, and what the user had changed since.
    pub(crate) fn from_loose_colors(
        colors: &CustomThemeColors,
    ) -> Option<(&'static Self, CustomThemeColors)> {
        let (id, old) = LOOSE.iter().find(|(_, old)| {
            colors.accent.as_deref() == Some(old[0]) && colors.window.as_deref() == Some(old[1])
        })?;
        let mut edits = CustomThemeColors::default();
        for (role, old) in ColorRole::ALL.into_iter().zip(old) {
            let now = colors.get(role);
            if now.is_some_and(|now| now != *old) {
                edits.set(role, now);
            }
        }
        Some((Self::by_id(id)?, edits))
    }
}

/// The built-in themes, in the order they are offered.
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "default",
        name: "Default",
        subtitle: "Neutral grey",
        dark: Shades {
            accent: "#d4d4d8",
            window: "#161618",
            card: "#0b0b0d",
            panel: "#121214",
            raised: "#242427",
            overlay: "#1d1d20",
            text: ["#e4e4e7", "#b0b0b6", "#8f8f96"],
            cursor: None,
            line_number: "#8f8f96",
            status: ["#53bd8a", "#e9b44c", "#ec7a72", "#6db3e8"],
            untracked: "#5fc0c0",
            conflicted: "#f0927a",
            syntax: [
                "#6db3e8", "#5fc0c0", "#9cc0f0", "#b9d6f2", "#7fcf9f", "#e9b44c", "#f0927a",
                "#e4e4e7", "#e6b8b0", "#d8b98a", "#b0b0b6", "#8f8f96",
            ],
        },
        light: Shades {
            accent: "#3f3f46",
            window: "#ebebee",
            card: "#fdfdfe",
            panel: "#f5f5f7",
            raised: "#f0f0f3",
            overlay: "#ffffff",
            text: ["#18181b", "#43434a", "#5f5f68"],
            cursor: None,
            line_number: "#5f5f68",
            status: ["#177a4c", "#8f5a00", "#c4272e", "#1f63ad"],
            untracked: "#0f7480",
            conflicted: "#b8372c",
            syntax: [
                "#1d5fae", "#0b6b77", "#5a48b0", "#1b4f91", "#066f40", "#905205", "#b23127",
                "#18181b", "#7a3f38", "#7c5a1e", "#43434a", "#606069",
            ],
        },
    },
    Preset {
        id: "storm",
        name: "Storm",
        subtitle: "Slate blue & bright code",
        dark: Shades {
            accent: "#9fb0c8",
            window: "#262f3f",
            card: "#181e29",
            panel: "#1e2532",
            raised: "#323e53",
            overlay: "#2b3548",
            text: ["#dae0ea", "#b6c0d2", "#97a3b9"],
            cursor: Some("#e8cb66"),
            line_number: "#8c98ae",
            status: ["#45e88c", "#e8cb66", "#fe866f", "#6cc2fa"],
            untracked: "#2fe3d4",
            conflicted: "#fc876f",
            syntax: [
                "#e8cb66", "#2fe3d4", "#b993fd", "#6cc2fa", "#45e88c", "#f99761", "#f9846d",
                "#fc7e96", "#ee8ee8", "#e8cb66", "#b6c0d2", "#98a6c4",
            ],
        },
        light: Shades {
            accent: "#475a78",
            window: "#dfe5ee",
            card: "#fafbfd",
            panel: "#f0f3f8",
            raised: "#e9eef5",
            overlay: "#ffffff",
            text: ["#1c2534", "#43506a", "#55627b"],
            cursor: None,
            line_number: "#5d6a83",
            status: ["#057b47", "#8a6100", "#c23a22", "#1668ad"],
            untracked: "#067974",
            conflicted: "#b83a26",
            syntax: [
                "#835c00", "#006f6a", "#6d3fc4", "#1064a9", "#057140", "#a44605", "#b43622",
                "#b52f50", "#9d3797", "#7e5e07", "#43506a", "#56637b",
            ],
        },
    },
    Preset {
        id: "midnight",
        name: "Midnight",
        subtitle: "Deep slate & sky",
        dark: Shades {
            accent: "#38bdf8",
            window: "#131d31",
            card: "#080d18",
            panel: "#0e1626",
            raised: "#1f2c44",
            overlay: "#18243a",
            text: ["#e6edf5", "#a3b2c8", "#8494ae"],
            cursor: None,
            line_number: "#7d8da6",
            status: ["#4cc795", "#e8ba55", "#f0817a", "#38bdf8"],
            untracked: "#45cdc4",
            conflicted: "#f58f86",
            syntax: [
                "#5cb8f5", "#45cdc4", "#9db4fa", "#8bd4fb", "#5fd3a0", "#f0b866", "#f58f86",
                "#e6edf5", "#f2b3c4", "#d9bd86", "#a3b2c8", "#8191aa",
            ],
        },
        light: Shades {
            accent: "#0369a1",
            window: "#dfe8f4",
            card: "#f9fbfe",
            panel: "#eef4fb",
            raised: "#e6eef8",
            overlay: "#ffffff",
            text: ["#0f1c30", "#3b4d68", "#516481"],
            cursor: None,
            line_number: "#586b88",
            status: ["#0b7a55", "#8c5a00", "#c22f35", "#0369a1"],
            untracked: "#0b757c",
            conflicted: "#b83a34",
            syntax: [
                "#0760a8", "#076c73", "#4a4fc4", "#0b5c94", "#0a6e4c", "#974e00", "#b1332e",
                "#0f1c30", "#963a5c", "#7a5c1c", "#3b4d68", "#50627d",
            ],
        },
    },
    Preset {
        id: "catppuccin",
        name: "Catppuccin",
        subtitle: "Mocha, Latte & mauve",
        dark: Shades {
            accent: "#cba6f7",
            window: "#24243a",
            card: "#15151f",
            panel: "#1c1c2b",
            raised: "#34354a",
            overlay: "#2b2b40",
            text: ["#cdd6f4", "#b4bbd6", "#9399b4"],
            cursor: None,
            line_number: "#8b90ab",
            status: ["#a6e3a1", "#f9e2af", "#f38ba8", "#89b4fa"],
            untracked: "#94e2d5",
            conflicted: "#f5a3b8",
            syntax: [
                "#cba6f7", "#94e2d5", "#f9e2af", "#89b4fa", "#a6e3a1", "#fab387", "#f5a3b8",
                "#cdd6f4", "#eba0ac", "#f5d0a0", "#b4bbd6", "#9ca1bd",
            ],
        },
        light: Shades {
            accent: "#8839ef",
            window: "#dfe2ea",
            card: "#f7f8fb",
            panel: "#eceef3",
            raised: "#e6e9ef",
            overlay: "#ffffff",
            text: ["#343751", "#4f536d", "#5c6078"],
            cursor: None,
            line_number: "#676b84",
            status: ["#217906", "#955c06", "#d10b38", "#145deb"],
            untracked: "#03747a",
            conflicted: "#d10b38",
            syntax: [
                "#7a23de", "#05666c", "#825004", "#014edc", "#1a6b01", "#9f3c04", "#b9012f",
                "#343751", "#b8072f", "#825104", "#50546e", "#575a6d",
            ],
        },
    },
    Preset {
        id: "tokyo-night",
        name: "Tokyo Night",
        subtitle: "Indigo & blue",
        dark: Shades {
            accent: "#7aa2f7",
            window: "#21243a",
            card: "#13141d",
            panel: "#1a1b28",
            raised: "#2d3249",
            overlay: "#262a40",
            text: ["#c0caf5", "#a3add6", "#8d98cb"],
            cursor: None,
            line_number: "#7983b5",
            status: ["#9ece6a", "#e0af68", "#f7768e", "#7dcfff"],
            untracked: "#7dcfff",
            conflicted: "#f7768e",
            syntax: [
                "#bb9af7", "#7dcfff", "#2ac3de", "#7aa2f7", "#9ece6a", "#ff9e64", "#f7768e",
                "#c0caf5", "#e0af68", "#e0af68", "#a3add6", "#8d98cb",
            ],
        },
        light: Shades {
            accent: "#2e5fd0",
            window: "#dadeea",
            card: "#f8f9fc",
            panel: "#eceef5",
            raised: "#e5e8f2",
            overlay: "#ffffff",
            text: ["#2a3158", "#464f7a", "#545d87"],
            cursor: None,
            line_number: "#606a94",
            status: ["#497412", "#826335", "#cc194d", "#087192"],
            untracked: "#007197",
            conflicted: "#cc194d",
            syntax: [
                "#7543b9", "#036688", "#0a6873", "#2656c6", "#4a662a", "#924c05", "#bc0042",
                "#2a3158", "#78592a", "#78592a", "#464f7a", "#545c83",
            ],
        },
    },
    Preset {
        id: "nord",
        name: "Nord",
        subtitle: "Arctic frost",
        dark: Shades {
            accent: "#88c0d0",
            window: "#323a48",
            card: "#22272f",
            panel: "#2a303b",
            raised: "#3d4657",
            overlay: "#373f4e",
            text: ["#e6ebf2", "#bdc8d9", "#9faec5"],
            cursor: None,
            line_number: "#93a2b8",
            status: ["#a3be8c", "#ebcb8b", "#f49ba2", "#8cb8dc"],
            untracked: "#8fbcbb",
            conflicted: "#f49ba2",
            syntax: [
                "#8babcb", "#8fbcbb", "#8fbcbb", "#88c0d0", "#a3be8c", "#c9a0c0", "#e89097",
                "#e6ebf2", "#d8b8b0", "#ebcb8b", "#bcc7d8", "#9aa9c3",
            ],
        },
        light: Shades {
            accent: "#3f6d8c",
            window: "#dfe4ec",
            card: "#fafbfc",
            panel: "#eff2f6",
            raised: "#e8ecf2",
            overlay: "#ffffff",
            text: ["#2e3440", "#485268", "#576277"],
            cursor: None,
            line_number: "#606b80",
            status: ["#487530", "#8e630e", "#b3404b", "#396da4"],
            untracked: "#247573",
            conflicted: "#b3404b",
            syntax: [
                "#32669c", "#1a6e6c", "#186d74", "#296986", "#426e29", "#8a4a80", "#ae3b47",
                "#2e3440", "#8f4f40", "#845b07", "#485268", "#596477",
            ],
        },
    },
    Preset {
        id: "gruvbox",
        name: "Gruvbox",
        subtitle: "Warm espresso & cream",
        dark: Shades {
            accent: "#fabd2f",
            window: "#2a2827",
            card: "#171818",
            panel: "#201f1e",
            raised: "#3e3a37",
            overlay: "#353230",
            text: ["#ebdbb2", "#c9ba9b", "#af9c83"],
            cursor: None,
            line_number: "#a39077",
            status: ["#8ec07c", "#fabd2f", "#ff7e69", "#89ab9e"],
            untracked: "#fe8324",
            conflicted: "#dc8fa4",
            syntax: [
                "#fc6b56", "#fe8019", "#fabd2f", "#8ec07c", "#b8bb26", "#d3869b", "#d3869b",
                "#ebdbb2", "#83a598", "#fabd2f", "#c9ba9b", "#aa977e",
            ],
        },
        light: Shades {
            accent: "#9a5a08",
            window: "#ece0bd",
            card: "#fdf8e3",
            panel: "#f5edd0",
            raised: "#f1e6c4",
            overlay: "#fffbeb",
            text: ["#32302f", "#56504a", "#685e55"],
            cursor: None,
            line_number: "#6f655c",
            status: ["#477232", "#8f5c00", "#b01c10", "#076678"],
            untracked: "#af3a03",
            conflicted: "#8f3f71",
            syntax: [
                "#9d0006", "#a43603", "#7f5100", "#2d6644", "#5e5e05", "#8f3f71", "#8f3f71",
                "#32302f", "#046577", "#7f5100", "#56504a", "#66594f",
            ],
        },
    },
    Preset {
        id: "rose-pine",
        name: "Rosé Pine",
        subtitle: "Muted plum & rose",
        dark: Shades {
            accent: "#ebbcba",
            window: "#242138",
            card: "#14121d",
            panel: "#1c1a29",
            raised: "#322e4a",
            overlay: "#2a2640",
            text: ["#e0def4", "#b3aecb", "#9a94b3"],
            cursor: None,
            line_number: "#8d87a5",
            status: ["#7fc8a0", "#f6c177", "#ec7093", "#7cb8d4"],
            untracked: "#9ccfd8",
            conflicted: "#ec7093",
            syntax: [
                "#5fa8c4", "#9ccfd8", "#9ccfd8", "#ebbcba", "#f6c177", "#ebbcba", "#eb6f92",
                "#e0def4", "#c4a7e7", "#c4a7e7", "#b3aecb", "#9993b2",
            ],
        },
        light: Shades {
            accent: "#a3576d",
            window: "#eee4dc",
            card: "#fffcf8",
            panel: "#f7f0ea",
            raised: "#f4ebe4",
            overlay: "#fffdfa",
            text: ["#3d3858", "#554f6d", "#665f7c"],
            cursor: None,
            line_number: "#716a88",
            status: ["#297852", "#975e0a", "#b14768", "#286983"],
            untracked: "#2e7481",
            conflicted: "#b14768",
            syntax: [
                "#286983", "#266d7a", "#266d7a", "#9f4a47", "#8e5805", "#9f4a47", "#a93f61",
                "#3d3858", "#735895", "#735895", "#5b5575", "#66617b",
            ],
        },
    },
    Preset {
        id: "everforest",
        name: "Everforest",
        subtitle: "Forest & sage",
        dark: Shades {
            accent: "#a7c080",
            window: "#2a3237",
            card: "#171b1d",
            panel: "#21272a",
            raised: "#353f43",
            overlay: "#30393d",
            text: ["#d3c6aa", "#b6beab", "#96a792"],
            cursor: None,
            line_number: "#8fa08b",
            status: ["#a7c080", "#dbbc7f", "#ef8b8d", "#7fbbb3"],
            untracked: "#e69875",
            conflicted: "#d699b6",
            syntax: [
                "#ee8a8c", "#e69875", "#dbbc7f", "#a7c080", "#83c092", "#d699b6", "#d699b6",
                "#d3c6aa", "#7fbbb3", "#dbbc7f", "#b3bba9", "#92a394",
            ],
        },
        light: Shades {
            accent: "#5a7810",
            window: "#ebe6d0",
            card: "#fefbf1",
            panel: "#f5f1e0",
            raised: "#f1ecd9",
            overlay: "#fffdf5",
            text: ["#364147", "#4c585e", "#5a655e"],
            cursor: None,
            line_number: "#6b766f",
            status: ["#577407", "#8e6206", "#c73131", "#1e709e"],
            untracked: "#b44900",
            conflicted: "#a9448a",
            syntax: [
                "#bc2427", "#a44406", "#825a09", "#4f6a06", "#05704c", "#a03b81", "#a03b81",
                "#3a454b", "#116895", "#825a09", "#566268", "#5a655b",
            ],
        },
    },
];

/// The presets as they were while each was a set of dark colors copied into
/// the settings, in the order of [`ColorRole::ALL`]; empty where one set
/// nothing. Only for [`Preset::from_loose_colors`].
const LOOSE: &[(&str, [&str; ColorRole::ALL.len()])] = &[
    (
        "storm",
        [
            "#9fb0c8",
            "#232b39",
            "#1a202b",
            "#1f2632",
            "#283142",
            "#2d3749",
            "#dae0ea",
            "#b6c0d2",
            "#8c98ae",
            "#9fb0c833",
            "#9fb0c81f",
            "#43526c4d",
            "#43526c73",
            "#45e88c",
            "#e8cb66",
            "#e5634a",
            "#6cc2fa",
        ],
    ),
    (
        "midnight",
        [
            "#38bdf8",
            "#0b1120",
            "#070c16",
            "#111827",
            "#1e293b",
            "#162033",
            "#e6edf5",
            "#94a3b8",
            "#7d8da6",
            "#334155cc",
            "#94a3b81a",
            "",
            "",
            "#5bb98a",
            "#e5b54a",
            "#e5736b",
            "#38bdf8",
        ],
    ),
    (
        "catppuccin",
        [
            "#cba6f7",
            "#1e1e2e",
            "#11111b",
            "#181825",
            "#313244",
            "#232336",
            "#cdd6f4",
            "#a6adc8",
            "#7f849c",
            "#45475acc",
            "#cdd6f414",
            "",
            "",
            "#a6e3a1",
            "#f9e2af",
            "#f38ba8",
            "#89b4fa",
        ],
    ),
    (
        "tokyo-night",
        [
            "#7aa2f7",
            "#1a1b26",
            "#13141c",
            "#16161e",
            "#24283b",
            "#1f2335",
            "#c0caf5",
            "#9aa5ce",
            "#7983b5",
            "#3b4261cc",
            "#c0caf514",
            "",
            "",
            "#9ece6a",
            "#e0af68",
            "#f7768e",
            "#7dcfff",
        ],
    ),
    (
        "nord",
        [
            "#88c0d0",
            "#2e3440",
            "#242933",
            "#272c36",
            "#3b4252",
            "#323946",
            "#e6ebf2",
            "#b3bfd2",
            "#93a2b8",
            "#4c566acc",
            "#d8dee91a",
            "",
            "",
            "#a3be8c",
            "#ebcb8b",
            "#bf616a",
            "#81a1c1",
        ],
    ),
    (
        "gruvbox",
        [
            "#fabd2f",
            "#1d2021",
            "#161819",
            "#282828",
            "#3c3836",
            "#32302f",
            "#ebdbb2",
            "#bdae93",
            "#a68f76",
            "#504945cc",
            "#ebdbb214",
            "",
            "",
            "#b8bb26",
            "#dd7a3f",
            "#e05a4e",
            "#83a598",
        ],
    ),
    (
        "rose-pine",
        [
            "#ebbcba",
            "#191724",
            "#14121d",
            "#1f1d2e",
            "#2a273f",
            "#26233a",
            "#e0def4",
            "#9d94b4",
            "#8d87a5",
            "#403d52cc",
            "#e0def414",
            "",
            "",
            "#9ccfd8",
            "#f6c177",
            "#eb6f92",
            "#4f93a8",
        ],
    ),
    (
        "everforest",
        [
            "#a7c080",
            "#1e2326",
            "#191d20",
            "#272e33",
            "#374145",
            "#2e383c",
            "#d3c6aa",
            "#9da9a0",
            "#8fa08b",
            "#495156cc",
            "#d3c6aa14",
            "",
            "",
            "#a7c080",
            "#dbbc7f",
            "#e67e80",
            "#7fbbb3",
        ],
    ),
];
