use super::{App, Entity, ProjectId, ProjectStore, SharedString, Window, ui};

/// Asks before removing project `id` from openAE, then removes it, with its
/// chats when the user ticks that.
pub(super) fn confirm_remove(
    projects: Entity<ProjectStore>,
    id: ProjectId,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let count = projects.read(cx).count_chats(&id);
    let title = SharedString::from(format!("Remove {name}?"));
    window
        .spawn(cx, async move |cx| {
            let chats = count.recv().await.ok().flatten().unwrap_or(0);
            cx.update(|window, cx| ask(projects, id, title, chats, window, cx))
                .ok();
        })
        .detach();
}

fn ask(
    projects: Entity<ProjectStore>,
    id: ProjectId,
    title: SharedString,
    chats: usize,
    window: &mut Window,
    cx: &mut App,
) {
    if chats == 0 {
        let body = "Its folder and files stay untouched, and its tabs come back when you add the \
                    folder again.";
        ui::confirm(window, cx, title, body, "Remove", true, move |_, cx| {
            projects.update(cx, |store, cx| store.remove(&id, cx));
        });
        return;
    }
    let (its_chats, them) = match chats {
        1 => ("its chat".to_owned(), "it"),
        _ => (format!("its {chats} chats"), "them"),
    };
    let choice = format!("Also delete {its_chats}");
    ui::confirm_with_choice(
        window,
        cx,
        title,
        move |delete| {
            if delete {
                format!(
                    "Its folder and files stay untouched. Agents at work in it are stopped, and \
                     {its_chats} can't be brought back. The agents keep their own copies of \
                     {them}."
                )
                .into()
            } else {
                "Its folder and files stay untouched, and its chats and tabs come back when you \
                 add the folder again."
                    .into()
            }
        },
        choice,
        "Remove",
        move |delete, _, cx| {
            if delete {
                remove_with_chats(&projects, &id, cx);
            } else {
                projects.update(cx, |store, cx| store.remove(&id, cx));
            }
        },
    );
}

/// Ends the agents of project `id` and removes it with its chats.
fn remove_with_chats(projects: &Entity<ProjectStore>, id: &ProjectId, cx: &mut App) {
    let Some(project) = projects.read(cx).project(id) else {
        return;
    };
    crate::chat::at_work::end_of(&project.path, cx);
    crate::chat::pool::forget(&project.path, cx);
    projects.update(cx, |store, cx| store.remove_with_chats(id, cx));
}
