//! Agent versions on the Providers page: whether openAE looks for newer ones,
//! and what each provider's card says about its own.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, SharedString};
use settings::Settings;

use super::SettingsWindow;
use super::controls::{group, row};
use crate::chat::store::HarnessKind;
use crate::provider_updates::{Step, menu};
use crate::ui::Button;
use crate::ui::tokens::space;

impl SettingsWindow {
    /// Whether openAE asks for newer versions, and asking now.
    pub(super) fn updates_group(&self, cx: &mut Context<Self>) -> Div {
        let on = self.current(cx).check_agent_updates;
        let updates = self.updates.clone();
        let checking = HarnessKind::ALL
            .into_iter()
            .any(|kind| updates.read(cx).program(kind).step == Step::Checking);
        let now = Button::new("check-agent-updates-now")
            .label("Check now")
            .small()
            .primary()
            .loading(checking)
            .disabled(checking)
            .on_click(move |_, _, cx| {
                updates.update(cx, |updates, cx| updates.check(cx));
            });
        let switch = self.switch(
            "check-agent-updates",
            on,
            |settings: &mut Settings, on| settings.check_agent_updates = on,
            cx,
        );
        group(
            "Updates",
            vec![row(
                "Check for agent updates",
                "On by default. Asks npm at launch and once a day.",
                self.with_reset(
                    "reset-check-agent-updates",
                    !on,
                    h_flex()
                        .gap(space::s3())
                        .items_center()
                        .child(now)
                        .child(switch),
                    |settings: &mut Settings| settings.check_agent_updates = true,
                    cx,
                ),
            )],
        )
    }

    /// The version of one provider's program, for its card's second line, and
    /// where that program is.
    pub(super) fn version_words(
        &self,
        kind: HarnessKind,
        cx: &App,
    ) -> (Option<SharedString>, Option<SharedString>) {
        let store = self.updates.read(cx);
        let program = store.program(kind);
        let Some(installed) = &program.installed else {
            let missing = program.read && program.step == Step::Idle && program.note.is_none();
            return (missing.then(|| "Not installed".into()), None);
        };
        let version = &installed.version;
        let words = match program.step {
            Step::Waiting => format!("{version} · {}", store.waiting_for()),
            Step::Idle if program.latest.is_some() && program.newer().is_none() => {
                format!("{version} · Up to date")
            }
            _ => version.to_string(),
        };
        (
            Some(words.into()),
            Some(installed.path.display().to_string().into()),
        )
    }

    /// The button that updates one provider, when there is something to do.
    pub(super) fn update_action(&self, kind: HarnessKind, cx: &App) -> Option<AnyElement> {
        let label = match self.updates.read(cx).program(kind).newer() {
            Some(newer) => format!("Update to {newer}"),
            None => "Update".to_owned(),
        };
        menu::action(&self.updates, kind, label, cx)
    }
}
