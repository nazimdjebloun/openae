//! The Terminal page: which shell terminals run, where their icons come from,
//! and whether agents may use the user's own.

use std::path::Path;

use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, Div, SharedString, Window};
use settings::{Scrollback, Settings};
use terminal::Launch;

use super::controls::{group, row, searching};
use super::{Category, SettingsWindow};
use crate::ui::{Button, fonts, size};

/// Shells people use, by their label and program. Those on this machine are
/// offered.
const SHELLS: &[(&str, &str)] = &[
    ("PowerShell 7", "pwsh"),
    ("Windows PowerShell", "powershell"),
    ("Command Prompt", "cmd"),
    ("WSL", "wsl"),
    ("zsh", "zsh"),
    ("bash", "bash"),
    ("fish", "fish"),
    ("Nushell", "nu"),
];

/// A shell found on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Shell {
    label: SharedString,
    program: String,
}

/// A shell's name for people, from its program's.
fn label(program: &str) -> SharedString {
    SHELLS
        .iter()
        .find(|(_, name)| *name == program)
        .map_or_else(|| program.to_owned().into(), |(label, _)| (*label).into())
}

/// `name`, told apart when it is what openAE uses unless asked otherwise.
fn named(name: &str, default: &str) -> SharedString {
    if name == default {
        format!("{name} (default)").into()
    } else {
        name.to_owned().into()
    }
}

/// The shells on this machine, the user's own first. Reads the disk: not for
/// the UI thread.
pub(super) fn installed_shells() -> Vec<Shell> {
    let own = Launch::default().shell_name();
    let mut found = vec![Shell {
        label: format!("{} (default)", label(&own)).into(),
        program: String::new(),
    }];
    let others = SHELLS
        .iter()
        .filter(|(_, program)| *program != own)
        // On Windows a plain `bash` is WSL's, which is listed as itself.
        .filter(|(_, program)| !(cfg!(windows) && *program == "bash"))
        .filter_map(|(label, program)| {
            Some(Shell {
                label: (*label).into(),
                program: host::process::find_program(program)?
                    .to_string_lossy()
                    .into_owned(),
            })
        });
    found.extend(others);
    if let Some(program) = git_bash() {
        found.push(Shell {
            label: "Git Bash".into(),
            program,
        });
    }
    found
}

/// The bash that comes with Git for Windows, which isn't on `PATH`.
fn git_bash() -> Option<String> {
    if cfg!(not(windows)) {
        return None;
    }
    // `git` is in `cmd`, `bin` or `mingw64\bin` of its own folder.
    let git = host::process::find_program("git")?;
    git.ancestors()
        .skip(1)
        .take(3)
        .map(|folder| folder.join("bin").join("bash.exe"))
        .find(|bash| bash.is_file())
        .map(|bash| bash.to_string_lossy().into_owned())
}

impl SettingsWindow {
    pub(super) fn terminal_page(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let current = self.current(cx);
        let defaults = Settings::default();
        let mut page = Vec::new();
        if !searching() {
            page.push(crate::terminals::preview(window));
        }
        page.extend([
            group(
                "Look",
                vec![
                    row(
                        "Text font",
                        "The same as your code.",
                        Button::new("terminal-text-font")
                            .label(format!(
                                "{}, {} pt",
                                named(fonts::code(), fonts::DEFAULT_CODE_FONT),
                                current.code_font_size
                            ))
                            .small()
                            .secondary()
                            .tooltip("Change it in General")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.category = Category::General;
                                this.load_models(cx);
                                cx.notify();
                            })),
                    ),
                    row(
                        "Icon font",
                        "Only the icons in prompts.",
                        self.with_reset(
                            "reset-terminal-icon-font",
                            current.terminal_icon_font != defaults.terminal_icon_font,
                            self.icon_menu(),
                            |settings: &mut Settings| settings.terminal_icon_font = String::new(),
                            cx,
                        ),
                    ),
                ],
            ),
            group(
                "Behavior",
                vec![
                    row(
                        "Shell",
                        "For new terminals.",
                        self.with_reset(
                            "reset-terminal-shell",
                            current.terminal_shell != defaults.terminal_shell,
                            self.shell_menu(&current.terminal_shell),
                            |settings: &mut Settings| settings.terminal_shell = String::new(),
                            cx,
                        ),
                    ),
                    row(
                        "History",
                        "How far back new terminals scroll. More lines take more memory.",
                        self.with_reset(
                            "reset-terminal-scrollback",
                            current.terminal_scrollback != defaults.terminal_scrollback,
                            self.scrollback_menu(current.terminal_scrollback),
                            |settings: &mut Settings| {
                                settings.terminal_scrollback = Scrollback::default();
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Agents can use my terminals",
                        "They read freely. Whether they ask before typing is up to the chat's permissions.",
                        self.with_reset(
                            "reset-agents-use-terminals",
                            current.agents_use_terminals != defaults.agents_use_terminals,
                            self.switch(
                                "agents-use-terminals",
                                current.agents_use_terminals,
                                |settings: &mut Settings, on| settings.agents_use_terminals = on,
                                cx,
                            ),
                            |settings: &mut Settings| settings.agents_use_terminals = false,
                            cx,
                        ),
                    ),
                ],
            ),
        ]);
        page
    }

    /// The fonts icons can come from.
    fn icon_menu(&self) -> Button {
        let chosen = fonts::icons();
        let settings = self.settings.clone();
        let choose = move |font: &'static str| {
            let settings = settings.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| {
                        settings.terminal_icon_font = if font == fonts::DEFAULT_ICON_FONT {
                            String::new()
                        } else {
                            font.to_owned()
                        };
                    });
                });
            }
        };
        Button::new("terminal-icon-font")
            .label(named(chosen, fonts::DEFAULT_ICON_FONT))
            .small()
            .secondary()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let item = |font: &'static str| {
                    PopupMenuItem::new(named(font, fonts::DEFAULT_ICON_FONT))
                        .checked(font == chosen)
                        .on_click(choose(font))
                };
                let menu = menu
                    .scrollable(true)
                    .max_h(size::palette_list())
                    .item(item(fonts::DEFAULT_ICON_FONT));
                let installed = fonts::installed_icons();
                if installed.is_empty() {
                    return menu;
                }
                let menu = menu.separator().label("Installed");
                installed
                    .into_iter()
                    .fold(menu, |menu, font| menu.item(item(font)))
            })
    }

    fn scrollback_menu(&self, chosen: Scrollback) -> Button {
        let settings = self.settings.clone();
        Button::new("terminal-scrollback")
            .label(chosen.label())
            .small()
            .secondary()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                Scrollback::ALL.into_iter().fold(menu, |menu, length| {
                    let settings = settings.clone();
                    menu.item(
                        PopupMenuItem::new(length.label())
                            .checked(length == chosen)
                            .on_click(move |_, _, cx| {
                                settings.update(cx, |store, cx| {
                                    store.update_settings(cx, |settings| {
                                        settings.terminal_scrollback = length;
                                    });
                                });
                            }),
                    )
                })
            })
    }

    fn shell_menu(&self, chosen: &str) -> Button {
        let mut offered = self.shells.clone();
        if offered.is_empty() {
            // Still being looked for.
            offered.push(Shell {
                label: "Default".into(),
                program: String::new(),
            });
        }
        let label = offered
            .iter()
            .find(|shell| shell.program == chosen)
            .map_or_else(
                // Set by hand, or no longer installed.
                || {
                    let name = Path::new(chosen).file_stem();
                    name.map_or_else(|| chosen.into(), |name| label(&name.to_string_lossy()))
                },
                |shell| shell.label.clone(),
            );
        let (settings, chosen) = (self.settings.clone(), chosen.to_owned());
        Button::new("terminal-shell")
            .label(label)
            .small()
            .secondary()
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for shell in &offered {
                    let (settings, program) = (settings.clone(), shell.program.clone());
                    menu = menu.item(
                        PopupMenuItem::new(shell.label.clone())
                            .checked(shell.program == chosen)
                            .on_click(move |_, _, cx| {
                                settings.update(cx, |store, cx| {
                                    store.update_settings(cx, |settings| {
                                        settings.terminal_shell.clone_from(&program);
                                    });
                                });
                            }),
                    );
                }
                menu
            })
    }
}
