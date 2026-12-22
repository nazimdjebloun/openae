//! The Terminal page: which shell terminals run, where their icons come from,
//! and whether agents may use the user's own.

use std::path::Path;

use gpui_kit::component::h_flex;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, Div, SharedString, Window, div};
use settings::Settings;

use super::SettingsWindow;
use super::controls::{group, row};
use crate::ui::{Button, color, fonts, size, space, text};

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

/// The shells on this machine. Reads the disk: not for the UI thread.
pub(super) fn installed_shells() -> Vec<Shell> {
    let mut found: Vec<Shell> = SHELLS
        .iter()
        // On Windows a plain `bash` is WSL's, which is listed as itself.
        .filter(|(_, program)| !(cfg!(windows) && *program == "bash"))
        .filter_map(|(label, program)| {
            Some(Shell {
                label: (*label).into(),
                program: host::process::find_program(program)?
                    .to_string_lossy()
                    .into_owned(),
            })
        })
        .collect();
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
    pub(super) fn terminal_page(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let current = self.current(cx);
        let defaults = Settings::default();
        vec![
            group(
                "Shell",
                vec![row(
                    "Shell",
                    "What a new terminal runs. Open ones keep theirs.",
                    self.with_reset(
                        "reset-terminal-shell",
                        current.terminal_shell != defaults.terminal_shell,
                        self.shell_menu(&current.terminal_shell),
                        |settings: &mut Settings| settings.terminal_shell = String::new(),
                        cx,
                    ),
                )],
            ),
            group(
                "Icons",
                vec![row(
                    "Icon font",
                    "Where the icons in terminals come from. Letters keep your code font. openAE brings its own icons; those of any Nerd Font you have installed work too.",
                    self.with_reset(
                        "reset-terminal-icon-font",
                        current.terminal_icon_font != defaults.terminal_icon_font,
                        self.icon_menu(),
                        |settings: &mut Settings| settings.terminal_icon_font = String::new(),
                        cx,
                    ),
                )],
            ),
            group(
                "Agents",
                vec![row(
                    "Agents can use my terminals",
                    "Lets an agent read the terminals you open, and ask to type in them. Right-click a terminal to choose for that one alone. Agents can always use the terminals they open themselves.",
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
                )],
            ),
        ]
    }

    /// Where icons come from, with a few of the chosen font's.
    fn icon_menu(&self) -> Div {
        // A folder, a branch, a clock and a terminal.
        const SAMPLE: &str = "\u{f07b} \u{e0a0} \u{f017} \u{f489}";
        const OWN: &str = "Built in";
        let chosen = fonts::icons();
        let own = chosen == fonts::DEFAULT_ICON_FONT;
        let settings = self.settings.clone();
        let choose = move |font: &'static str| {
            let settings = settings.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                settings.update(cx, |store, cx| {
                    store.update_settings(cx, |settings| {
                        settings.terminal_icon_font = font.to_owned();
                    });
                });
            }
        };
        h_flex()
            .gap(space::s3())
            .child(
                div()
                    .font_family(chosen)
                    .text_size(text::base())
                    .text_color(color::text_secondary())
                    .child(SAMPLE),
            )
            .child(
                Button::new("terminal-icon-font")
                    .label(if own { OWN } else { chosen })
                    .small()
                    .secondary()
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        let menu = menu
                            .scrollable(true)
                            .max_h(size::palette_list())
                            .item(PopupMenuItem::new(OWN).checked(own).on_click(choose("")));
                        let installed = fonts::installed_icons();
                        if installed.is_empty() {
                            return menu;
                        }
                        let menu = menu.separator().label("Icons from an installed font");
                        installed.into_iter().fold(menu, |menu, font| {
                            menu.item(
                                PopupMenuItem::new(font)
                                    .checked(font == chosen)
                                    .on_click(choose(font)),
                            )
                        })
                    }),
            )
    }

    fn shell_menu(&self, chosen: &str) -> Div {
        let mut offered = vec![Shell {
            label: "Your default".into(),
            program: String::new(),
        }];
        offered.extend(self.shells.iter().cloned());
        let label = offered
            .iter()
            .find(|shell| shell.program == chosen)
            .map_or_else(
                // Set by hand, or no longer installed.
                || {
                    Path::new(chosen).file_stem().map_or_else(
                        || chosen.to_owned().into(),
                        |name| name.to_string_lossy().into_owned().into(),
                    )
                },
                |shell| shell.label.clone(),
            );
        let (settings, chosen) = (self.settings.clone(), chosen.to_owned());
        h_flex().child(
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
                }),
        )
    }
}
