use super::{App, Entity, ProjectId, ProjectStore, Window, ui};

/// Asks before removing project `id` from openAE, then removes it.
pub(super) fn confirm_remove(
    projects: Entity<ProjectStore>,
    id: ProjectId,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    ui::confirm(
        window,
        cx,
        "Remove project?",
        format!(
            "Remove {name} from openAE? Its folder and files stay untouched; openAE forgets the \
             project's saved tabs and layout."
        ),
        "Remove",
        true,
        move |_, cx| {
            projects.update(cx, |store, cx| store.remove(&id, cx));
        },
    );
}
