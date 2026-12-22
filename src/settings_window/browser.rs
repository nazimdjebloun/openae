//! The Browser page: whether agents may use the user's pages, and the
//! Chromium the pages run in.

use browser::install;
use gpui_kit::prelude::*;
use gpui_kit::{Div, Window, div};
use settings::Settings;

use super::SettingsWindow;
use super::controls::{group, row};
use crate::browser::engine::{Setup, browser};
use crate::browser::list;
use crate::ui::{self, Button, color, text};

impl SettingsWindow {
    pub(super) fn browser_page(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let current = self.current(cx);
        let defaults = Settings::default();
        vec![
            group(
                "Agents",
                vec![row(
                    "Agents can use my browser tabs",
                    "Lets an agent see and work the pages you open, signed in as you are there. The menu in a tab's toolbar chooses for that tab alone. Agents can always use the pages they open themselves, and ask before they visit a site that isn't on this computer.",
                    self.with_reset(
                        "reset-agents-use-browser",
                        current.agents_use_browser != defaults.agents_use_browser,
                        self.switch(
                            "agents-use-browser",
                            current.agents_use_browser,
                            |settings: &mut Settings, on| settings.agents_use_browser = on,
                            cx,
                        ),
                        |settings: &mut Settings| settings.agents_use_browser = false,
                        cx,
                    ),
                )],
            ),
            group(
                "Chromium",
                vec![row(
                    "Chromium",
                    "What browser tabs run in. openAE downloads it once from Google's servers and keeps it to itself. It takes about 290 MB.",
                    Self::chromium(cx),
                )],
            ),
        ]
    }

    fn chromium(cx: &mut Context<Self>) -> Div {
        let setup = browser(cx).read(cx).setup().clone();
        let megabytes = install::build().map(|build| build.size / 1_000_000);
        match (setup, megabytes) {
            (_, None) => note("Not made for this computer"),
            (Setup::Downloading(came), Some(whole)) => {
                note(format!("{} of {whole} MB", came / 1_000_000))
            }
            (Setup::Ready(_), _) => {
                let used = list::any(cx);
                div().child(
                    Button::new("remove-chromium")
                        .label("Remove")
                        .small()
                        .secondary()
                        .disabled(used)
                        .when(used, |button| {
                            button.tooltip("Close your browser tabs first")
                        })
                        .on_click(|_, window, cx| {
                            ui::confirm(
                                window,
                                cx,
                                "Remove Chromium?",
                                "Browser tabs, yours and your agents', need it downloaded again.",
                                "Remove",
                                true,
                                |_, cx| browser(cx).update(cx, |browser, cx| browser.remove(cx)),
                            );
                        }),
                )
            }
            (Setup::Missing | Setup::Failed(_), Some(whole)) => div().child(
                Button::new("get-chromium")
                    .label(format!("Download {whole} MB"))
                    .small()
                    .secondary()
                    .on_click(cx.listener(|_, _, _, cx| {
                        browser(cx).update(cx, |browser, cx| browser.download(cx));
                    })),
            ),
        }
    }
}

fn note(words: impl Into<gpui_kit::SharedString>) -> Div {
    div()
        .text_size(text::sm())
        .text_color(color::text_tertiary())
        .child(words.into())
}
