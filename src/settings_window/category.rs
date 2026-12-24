//! The pages of the settings window.

use gpui_kit::ElementId;
use gpui_kit::assets::IconName;

/// A page of settings, listed in the window's sidebar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    General,
    Providers,
    Themes,
    Files,
    SourceControl,
    Worktrees,
    GitHub,
    Terminal,
    Browser,
    Keybindings,
    About,
}

impl Category {
    pub(super) const ALL: [Self; 11] = [
        Self::General,
        Self::Providers,
        Self::Themes,
        Self::Files,
        Self::SourceControl,
        Self::Worktrees,
        Self::GitHub,
        Self::Terminal,
        Self::Browser,
        Self::Keybindings,
        Self::About,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Providers => "Providers",
            Self::Themes => "Themes",
            Self::Files => "Files",
            Self::SourceControl => "Source control",
            Self::Worktrees => "Worktrees",
            Self::GitHub => "GitHub",
            Self::Terminal => "Terminal",
            Self::Browser => "Browser",
            Self::Keybindings => "Keybindings",
            Self::About => "About",
        }
    }

    pub(super) fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings2,
            Self::Providers => IconName::Bot,
            Self::Themes => IconName::Palette,
            Self::Files => IconName::Folder,
            Self::SourceControl => IconName::GitBranch,
            Self::Worktrees => IconName::FolderGit2,
            Self::GitHub => IconName::Github,
            Self::Terminal => IconName::SquareTerminal,
            Self::Browser => IconName::Globe,
            Self::Keybindings => IconName::Keyboard,
            Self::About => IconName::Info,
        }
    }

    /// The line under the page's title.
    pub(super) fn summary(self) -> &'static str {
        match self {
            Self::General => "Appearance, layout, fonts and what openAE does at startup.",
            Self::Providers => {
                "Agent harnesses, versions, accounts, default models and usage access."
            }
            Self::Themes => "Appearance, your saved themes, presets and every color.",
            Self::Files => {
                "The sidebar and explorer: size, build folders, sorting and opening files."
            }
            Self::SourceControl => {
                "Local Git: background fetching, diff defaults, blame and discarding safely."
            }
            Self::Worktrees => "Where new worktrees go, all there are, and the space they take.",
            Self::GitHub => "Accounts, repositories, issues and pull requests.",
            Self::Terminal => "Shell, fonts, icons, and agents in your terminals.",
            Self::Browser => "Agents in your browser tabs, and the Chromium they run in.",
            Self::Keybindings => "Every shortcut. Search above by command or keys, e.g. ctrl+p.",
            Self::About => "Version, credits and developer options.",
        }
    }

    pub(super) fn element_id(self) -> ElementId {
        ("settings-category", self as usize).into()
    }
}
