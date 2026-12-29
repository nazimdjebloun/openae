//! Every user action as a command: a GPUI action with a label, a palette group
//! and default keys. [`init`] binds the keys; it is the only place in the app
//! that declares one. Later tasks add their commands to [`COMMANDS`].

use std::rc::Rc;

use gpui_kit::component::command::{CommandGroup, CommandItem};
use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate, NoAction, actions};

/// The key context the workspace sets on its root. Every binding is scoped to it.
pub const CONTEXT: &str = "Workspace";

actions!(
    openae,
    [
        /// Open or close the command palette.
        CommandPalette,
        /// Go to a file in the project by typing its name.
        GoToFile,
        /// Show or hide the sidebar.
        ToggleSidebar,
        /// Show the file explorer in the sidebar.
        ShowExplorer,
        /// Show the Source Control panel in the sidebar.
        ShowSourceControl,
        /// Show the GitHub panel in the sidebar.
        ShowGitHub,
        /// Show the GitHub panel on its CI runs.
        ShowGitHubCi,
        /// Open the design-system tab.
        OpenDesignSystem,
        /// Show the chat list in the sidebar.
        ShowChats,
        /// Open the tab with the project's worktrees.
        ShowWorktrees,
        /// Start a new chat session.
        NewChat,
        /// Open a terminal in the project's folder.
        NewTerminal,
        /// Open an empty browser tab.
        NewBrowserTab,
        /// Open the newest CI run on the checked-out branch.
        OpenLatestRun,
        /// Open the repository overview tab.
        OpenRepositoryOverview,
        /// Read the repo's state again, in case a change was missed.
        RefreshSourceControl,
        /// Open the History tab, or turn to it.
        ShowHistory,
        /// Open the active file's history, or turn to it.
        ShowFileHistory,
        /// Show the commit that last changed the caret's line.
        ShowLineCommit,
        /// Turn the caret line's blame on or off in every file tab.
        ToggleInlineBlame,
        /// Turn the active file between its text and its preview.
        TogglePreview,
        /// Stage every change in the repo.
        StageAll,
        /// Unstage everything that is staged.
        UnstageAll,
        /// Collapse every folder in the explorer.
        CollapseFolders,
        /// Close every open tab in the workspace.
        CloseAllTabs,
        /// Pick a folder and switch this window to it.
        OpenFolder,
        /// Open the settings window.
        OpenSettings,
        /// Open the agent usage meter window.
        OpenUsage,
        /// Close the active pane's displayed tab.
        CloseTab,
        /// Reopen the tab closed last.
        ReopenClosedTab,
        /// Put the caret on a line of the active file tab.
        GoToLine,
        /// Show the active file in the explorer.
        RevealActiveFile,
        /// In the active pane, focus the tab to the right of the displayed one.
        NextTab,
        /// In the active pane, focus the tab to the left of the displayed one.
        PreviousTab,
        /// Open the active tab again in a new pane to the right.
        SplitRight,
        /// Open the active tab again in a new pane below.
        SplitDown,
        /// Move the active tab into the next pane.
        MoveTabToNextPane,
        /// Focus the first pane.
        FocusPane1,
        /// Focus the second pane.
        FocusPane2,
        /// Focus the third pane.
        FocusPane3,
        /// Open the active file tab's file against `HEAD` in a diff tab.
        OpenDiff,
        /// Switch the active diff tab between side by side and inline.
        ToggleDiffMode,
        /// Turn word wrap on or off in the active diff tab.
        ToggleDiffWrap,
    ]
);

actions!(
    command_palette,
    [
        /// Close the command palette, whatever its query holds.
        DismissCommandPalette,
    ]
);

/// One command: what it runs, how it is listed, and its default keys.
pub struct CommandSpec {
    /// Builds the action the command dispatches.
    pub action: fn() -> Box<dyn Action>,
    /// The name shown in the palette.
    pub label: &'static str,
    /// The palette group it is listed under.
    pub group: &'static str,
    /// Keystrokes in GPUI's syntax (`ctrl-shift-p`), the first being the main
    /// one, as they are on Windows and Linux. See [`CommandSpec::keys`].
    pub default_keys: &'static [&'static str],
}

impl CommandSpec {
    /// Its keystrokes on this system.
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = String> + use<> {
        let mac = cfg!(target_os = "macos");
        self.default_keys.iter().map(move |keys| keys_on(mac, keys))
    }
}

/// `keys` as a Mac has them: Command where others have Ctrl. Turning to the
/// next tab stays on Ctrl, as Command and Tab turn to the next app. Modifiers
/// are written in GPUI's canonical order so key hints match the bound keys.
pub(crate) fn keys_on(mac: bool, keys: &str) -> String {
    if !mac {
        return keys.to_owned();
    }
    let Some((modifiers, key)) = keys.rsplit_once('-') else {
        return keys.to_owned();
    };
    let (mut control, mut alt, mut platform, mut shift) = (false, false, false, false);
    let keep_ctrl = key.ends_with("tab");
    for modifier in modifiers.split('-') {
        match modifier {
            "ctrl" if keep_ctrl => control = true,
            "ctrl" => platform = true,
            "alt" => alt = true,
            "shift" => shift = true,
            _ => return keys.to_owned(),
        }
    }
    let mut result = String::new();
    if control {
        result.push_str("ctrl-");
    }
    if alt {
        result.push_str("alt-");
    }
    if platform {
        result.push_str("cmd-");
    }
    if shift {
        result.push_str("shift-");
    }
    result.push_str(key);
    result
}

fn boxed<A: Action + Default>() -> Box<dyn Action> {
    Box::new(A::default())
}

/// Every command, in palette order.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        action: boxed::<CommandPalette>,
        label: "Command palette",
        group: "General",
        default_keys: &["ctrl-shift-p"],
    },
    CommandSpec {
        action: boxed::<GoToFile>,
        label: "Go to file…",
        group: "General",
        default_keys: &["ctrl-p"],
    },
    CommandSpec {
        action: boxed::<ToggleSidebar>,
        label: "Toggle sidebar",
        group: "View",
        default_keys: &["ctrl-b"],
    },
    CommandSpec {
        action: boxed::<ShowExplorer>,
        label: "Show explorer",
        group: "View",
        default_keys: &["ctrl-shift-e"],
    },
    CommandSpec {
        action: boxed::<ShowSourceControl>,
        label: "Show source control",
        group: "View",
        default_keys: &["ctrl-shift-g"],
    },
    CommandSpec {
        action: boxed::<OpenDesignSystem>,
        label: "Open design system",
        group: "View",
        default_keys: &["ctrl-shift-d"],
    },
    CommandSpec {
        action: boxed::<ShowChats>,
        label: "Show chats",
        group: "View",
        default_keys: &["ctrl-shift-c"],
    },
    CommandSpec {
        action: boxed::<ShowWorktrees>,
        label: "Show worktrees",
        group: "View",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<NewChat>,
        label: "New chat",
        group: "Chats",
        default_keys: &["ctrl-n", "ctrl-shift-n"],
    },
    CommandSpec {
        action: boxed::<NewTerminal>,
        label: "New terminal",
        group: "Terminal",
        default_keys: &["ctrl-shift-`"],
    },
    CommandSpec {
        action: boxed::<NewBrowserTab>,
        label: "New browser tab",
        group: "Browser",
        default_keys: &["ctrl-shift-b"],
    },
    CommandSpec {
        action: boxed::<ShowGitHub>,
        label: "Show GitHub",
        group: "GitHub",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<ShowGitHubCi>,
        label: "Show GitHub CI",
        group: "GitHub",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<OpenLatestRun>,
        label: "Open latest CI run on this branch",
        group: "GitHub",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<OpenRepositoryOverview>,
        label: "Open repository overview",
        group: "GitHub",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<OpenFolder>,
        label: "Open folder…",
        group: "General",
        default_keys: &["ctrl-o"],
    },
    CommandSpec {
        action: boxed::<OpenSettings>,
        label: "Open settings",
        group: "General",
        default_keys: &["ctrl-,"],
    },
    CommandSpec {
        action: boxed::<OpenUsage>,
        label: "Open usage meter",
        group: "General",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<CollapseFolders>,
        label: "Collapse folders",
        group: "Explorer",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<CloseAllTabs>,
        label: "Close all tabs",
        group: "Tabs",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<CloseTab>,
        label: "Close tab",
        group: "Tabs",
        default_keys: &["ctrl-w", "ctrl-f4"],
    },
    CommandSpec {
        action: boxed::<ReopenClosedTab>,
        label: "Reopen closed tab",
        group: "Tabs",
        default_keys: &["ctrl-shift-t"],
    },
    CommandSpec {
        action: boxed::<GoToLine>,
        label: "Go to line…",
        group: "View",
        default_keys: &["ctrl-g"],
    },
    CommandSpec {
        action: boxed::<RevealActiveFile>,
        label: "Reveal active file in explorer",
        group: "Explorer",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<NextTab>,
        label: "Next tab",
        group: "Tabs",
        default_keys: &["ctrl-tab", "ctrl-pagedown"],
    },
    CommandSpec {
        action: boxed::<PreviousTab>,
        label: "Previous tab",
        group: "Tabs",
        default_keys: &["ctrl-shift-tab", "ctrl-pageup"],
    },
    CommandSpec {
        action: boxed::<SplitRight>,
        label: "Split right",
        group: "Panes",
        default_keys: &["ctrl-\\"],
    },
    CommandSpec {
        action: boxed::<SplitDown>,
        label: "Split down",
        group: "Panes",
        default_keys: &["ctrl-alt-\\"],
    },
    CommandSpec {
        action: boxed::<MoveTabToNextPane>,
        label: "Move tab to next pane",
        group: "Panes",
        default_keys: &["ctrl-alt-shift-t"],
    },
    CommandSpec {
        action: boxed::<FocusPane1>,
        label: "Focus pane 1",
        group: "Panes",
        default_keys: &["ctrl-1"],
    },
    CommandSpec {
        action: boxed::<FocusPane2>,
        label: "Focus pane 2",
        group: "Panes",
        default_keys: &["ctrl-2"],
    },
    CommandSpec {
        action: boxed::<FocusPane3>,
        label: "Focus pane 3",
        group: "Panes",
        default_keys: &["ctrl-3"],
    },
    CommandSpec {
        action: boxed::<OpenDiff>,
        label: "Open diff for current file",
        group: "Git",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<RefreshSourceControl>,
        label: "Refresh source control",
        group: "Git",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<ShowHistory>,
        label: "Show history",
        group: "Git",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<ShowFileHistory>,
        label: "Show file history",
        group: "Git",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<ShowLineCommit>,
        label: "Show commit for this line",
        group: "Git",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<ToggleInlineBlame>,
        label: "Toggle inline blame",
        group: "Git",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<TogglePreview>,
        label: "Toggle file preview",
        group: "View",
        default_keys: &["ctrl-shift-v"],
    },
    CommandSpec {
        action: boxed::<StageAll>,
        label: "Stage all changes",
        group: "Git",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<UnstageAll>,
        label: "Unstage all changes",
        group: "Git",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<ToggleDiffMode>,
        label: "Toggle inline / side by side",
        group: "Git",
        default_keys: &[],
    },
    CommandSpec {
        action: boxed::<ToggleDiffWrap>,
        label: "Toggle word wrap in diff",
        group: "Git",
        default_keys: &[],
    },
];

/// The key context of a terminal, inside the workspace's.
pub const TERMINAL_CONTEXT: &str = "Terminal";

actions!(
    terminal,
    [
        /// Copy the selected text.
        TerminalCopy,
        /// Copy the selected text, or with none send Ctrl+C.
        TerminalCopyOrInterrupt,
        /// Paste the clipboard.
        TerminalPaste,
        /// Select everything the terminal holds.
        TerminalSelectAll,
        /// Clear the terminal and what scrolled off it.
        TerminalClear,
    ]
);

/// App shortcuts that shells and their programs need for themselves, so a
/// focused terminal gets them: delete a word, previous command, and so on.
const TERMINAL_KEEPS: &[&str] = &["ctrl-b", "ctrl-n", "ctrl-o", "ctrl-p", "ctrl-w", "ctrl-\\"];

/// The keys a terminal has in place of the app's.
fn terminal_bindings() -> Vec<KeyBinding> {
    let context = Some(TERMINAL_CONTEXT);
    let mut bindings: Vec<KeyBinding> = TERMINAL_KEEPS
        .iter()
        .map(|keys| KeyBinding::new(keys, NoAction, context))
        .collect();
    if cfg!(target_os = "macos") {
        bindings.extend([
            KeyBinding::new("cmd-c", TerminalCopy, context),
            KeyBinding::new("cmd-v", TerminalPaste, context),
            KeyBinding::new("cmd-a", TerminalSelectAll, context),
            KeyBinding::new("cmd-k", TerminalClear, context),
            KeyBinding::new("cmd-w", CloseTab, context),
        ]);
    } else {
        bindings.extend([
            KeyBinding::new("ctrl-shift-c", TerminalCopy, context),
            KeyBinding::new("ctrl-insert", TerminalCopy, context),
            KeyBinding::new("ctrl-shift-v", TerminalPaste, context),
            KeyBinding::new("shift-insert", TerminalPaste, context),
            KeyBinding::new("ctrl-shift-a", TerminalSelectAll, context),
            KeyBinding::new("ctrl-shift-k", TerminalClear, context),
            KeyBinding::new("ctrl-shift-w", CloseTab, context),
        ]);
    }
    if cfg!(windows) {
        // What Windows' own terminal does.
        bindings.extend([
            KeyBinding::new("ctrl-c", TerminalCopyOrInterrupt, context),
            KeyBinding::new("ctrl-v", TerminalPaste, context),
        ]);
    }
    bindings
}

/// The key context of a browser tab, inside the workspace's.
pub const BROWSER_CONTEXT: &str = "Browser";

actions!(
    browser,
    [
        /// Go to the address field.
        BrowserAddress,
        /// Load the page again.
        BrowserReload,
        /// Go back.
        BrowserBack,
        /// Go forward.
        BrowserForward,
        /// Show or hide the page's console.
        BrowserConsole,
        /// Copy what is selected on the page.
        BrowserCopy,
        /// Cut what is selected on the page.
        BrowserCut,
        /// Paste into the page.
        BrowserPaste,
    ]
);

/// The keys a browser tab has in place of the app's.
fn browser_bindings() -> Vec<KeyBinding> {
    let context = Some(BROWSER_CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("f5", BrowserReload, context),
        KeyBinding::new("f12", BrowserConsole, context),
    ];
    if cfg!(target_os = "macos") {
        bindings.extend([
            KeyBinding::new("cmd-l", BrowserAddress, context),
            KeyBinding::new("cmd-r", BrowserReload, context),
            KeyBinding::new("cmd-[", BrowserBack, context),
            KeyBinding::new("cmd-]", BrowserForward, context),
            KeyBinding::new("cmd-c", BrowserCopy, context),
            KeyBinding::new("cmd-x", BrowserCut, context),
            KeyBinding::new("cmd-v", BrowserPaste, context),
            KeyBinding::new("cmd-w", CloseTab, context),
        ]);
    } else {
        bindings.extend([
            KeyBinding::new("ctrl-l", BrowserAddress, context),
            KeyBinding::new("ctrl-r", BrowserReload, context),
            KeyBinding::new("alt-left", BrowserBack, context),
            KeyBinding::new("alt-right", BrowserForward, context),
            KeyBinding::new("ctrl-c", BrowserCopy, context),
            KeyBinding::new("ctrl-x", BrowserCut, context),
            KeyBinding::new("ctrl-v", BrowserPaste, context),
        ]);
    }
    bindings
}

actions!(
    system,
    [
        /// Close every window and quit, asking first when that loses something.
        Quit,
        /// Hide openAE's windows.
        Hide,
        /// Hide the windows of every other program.
        HideOthers,
        /// Put the window in the Dock.
        Minimize,
        /// Make the window as large as it needs to be, or as it was.
        Zoom,
    ]
);

/// What every program on a Mac answers to, whatever has the keyboard. The menu
/// bar has them too ([`crate::menu_bar`]).
fn mac_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]
}

/// Binds every command's default keys in the [`CONTEXT`] key context, the
/// terminal's own in [`TERMINAL_CONTEXT`] and a browser tab's in
/// [`BROWSER_CONTEXT`].
pub fn init(cx: &mut App) {
    let context: Rc<KeyBindingContextPredicate> = KeyBindingContextPredicate::parse(CONTEXT)
        .expect("the workspace context is a valid predicate")
        .into();
    let bindings: Vec<KeyBinding> = COMMANDS
        .iter()
        .flat_map(|spec| {
            // GPUI shows the binding added last, so add the main keys last.
            spec.keys().rev().map(|keys| {
                KeyBinding::load(
                    &keys,
                    (spec.action)(),
                    Some(context.clone()),
                    false,
                    None,
                    cx,
                )
                .expect("default keys parse")
            })
        })
        .collect();
    cx.bind_keys(bindings);
    cx.bind_keys(terminal_bindings());
    cx.bind_keys(browser_bindings());
    // Escape closes the palette in one press, also while a query is typed;
    // gpui-component's own Escape binding only clears the query first.
    cx.bind_keys([KeyBinding::new(
        "escape",
        DismissCommandPalette,
        Some("Command"),
    )]);
    if cfg!(target_os = "macos") {
        cx.bind_keys(mac_bindings());
    }
}

/// The registry as palette groups, in [`COMMANDS`] order. Each row shows its
/// action's key binding.
pub fn palette_groups() -> Vec<CommandGroup> {
    let mut groups: Vec<(&str, Vec<CommandItem>)> = Vec::new();
    for spec in COMMANDS {
        let item = CommandItem::new().label(spec.label).action((spec.action)());
        match groups.iter_mut().find(|(group, _)| *group == spec.group) {
            Some((_, items)) => items.push(item),
            None => groups.push((spec.group, vec![item])),
        }
    }
    groups
        .into_iter()
        .map(|(label, items)| CommandGroup::new().label(label).items(items))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_has_command_where_others_have_ctrl() {
        assert_eq!(keys_on(true, "ctrl-shift-p"), "cmd-shift-p");
        assert_eq!(keys_on(true, "ctrl-shift-tab"), "ctrl-shift-tab");
        assert_eq!(keys_on(true, "ctrl-alt-\\"), "alt-cmd-\\");
        assert_eq!(keys_on(true, "ctrl-alt-shift-t"), "alt-cmd-shift-t");
        assert_eq!(keys_on(false, "ctrl-shift-p"), "ctrl-shift-p");
        // Two commands on one key would be one command lost.
        for mac in [false, true] {
            let mut seen = std::collections::HashSet::new();
            for keys in COMMANDS.iter().flat_map(|spec| spec.default_keys) {
                assert!(seen.insert(keys_on(mac, keys)), "{keys}");
            }
        }
    }
}
