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
            Self::General => "Appearance, layout, fonts, privacy and what openAE does at startup.",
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

    /// Whether this page has anything matching `query` (lower-cased): its
    /// name, its summary, or any setting on it.
    pub(super) fn matches(self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        self.label().to_lowercase().contains(query)
            || self.summary().to_lowercase().contains(query)
            || self.search_terms().contains(query)
    }

    /// The settings on the page, lower-cased, for the search box. Keybindings
    /// are matched by command and keys in their own page instead.
    fn search_terms(self) -> &'static str {
        match self {
            Self::General => {
                "appearance theme dark light system accent color colors custom theme colors \
                 window opacity glass solid backdrop material usage invert usage values layout \
                 privacy hide email addresses blur account email \
                 sidebar position icon rail position rail side density sidebar gap card gap tab close button status bar \
                 reduce motion typography interface font interface font size code font code font \
                 size line height font ligatures startup reopen the last project restore tabs \
                 layout chats default chat model send messages while the agent works sum up long \
                 chats switching agents show the agent's steps unfolded warn when a usage limit \
                 is near mark openae chats in other apps"
            }
            Self::Providers => {
                "agent harnesses versions accounts default models usage access check for agent \
                 updates check now reset all refresh claude codex opencode provider enabled sign \
                 in not installed default model default permissions allow fetching usage \
                 usage limits background service stop service models effort"
            }
            Self::Themes => {
                "appearance saved themes presets every color midnight catppuccin tokyo night nord \
                 gruvbox rose pine everforest theme"
            }
            Self::Files => {
                "sidebar explorer resizable sidebar sidebar width show ignored files ignored \
                 gitignore show build folders build folders target node_modules sort folders by \
                 name recently modified extension open files on single click double click"
            }
            Self::SourceControl => {
                "local git fetching auto-fetch auto fetch every 3 min every 10 min every 30 min \
                 diff default diff view inline side by side wrap long lines inline blame blame \
                 ask before discarding discard confirm discard"
            }
            Self::Worktrees => {
                "worktrees new worktrees folder for worktrees worktree folder current place disk \
                 space"
            }
            Self::GitHub => {
                "github account accounts sign in personal access token token repositories issues \
                 pull requests"
            }
            Self::Terminal => {
                "terminal shell fonts text font icon font symbols nerd font scrollback history \
                 agents can use my terminals terminal"
            }
            Self::Browser => {
                "browser agents can use my browser tabs chromium download browser disk"
            }
            Self::Keybindings => "shortcuts keybindings keys",
            Self::About => {
                "version credits developer options licenses design system in the sidebar about"
            }
        }
    }
}
