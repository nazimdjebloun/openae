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
            remove(&projects, &id, cx);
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
                remove(&projects, &id, cx);
            }
        },
    );
}

/// Takes project `id` off the list, with its terminals and pages: no window
/// shows them anymore.
fn remove(projects: &Entity<ProjectStore>, id: &ProjectId, cx: &mut App) {
    close_tabs(projects, id, cx);
    projects.update(cx, |store, cx| store.remove(id, cx));
}

/// Closes the terminals and pages of project `id` in all of its folders.
fn close_tabs(projects: &Entity<ProjectStore>, id: &ProjectId, cx: &mut App) {
    let folders = projects.read(cx).folders_of(id);
    crate::terminals::list::close_of(&folders, cx);
    crate::browser::list::close_of(&folders, cx);
}

/// Ends all that runs in project `id` and removes it with its chats.
fn remove_with_chats(projects: &Entity<ProjectStore>, id: &ProjectId, cx: &mut App) {
    let Some(project) = projects.read(cx).project(id) else {
        return;
    };
    crate::chat::at_work::end_of(&project.path, cx);
    crate::chat::pool::forget(&project.path, cx);
    // Its worktrees are forgotten with it, so before that.
    close_tabs(projects, id, cx);
    projects.update(cx, |store, cx| {
        store.stop_setups_of(id, cx);
        store.remove_with_chats(id, cx);
    });
}
