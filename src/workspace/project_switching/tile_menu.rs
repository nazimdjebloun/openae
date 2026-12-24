use super::avatar::project_color;
use super::util::reveal_in_file_manager;
use super::*;

/// What a tile's right-click menu acts on.
pub(super) struct TileMenu {
    pub(super) this: WeakEntity<Workspace>,
    pub(super) projects: Entity<ProjectStore>,
    pub(super) settings: Entity<crate::settings_store::SettingsStore>,
    pub(super) sessions: crate::chat::Database,
    pub(super) project: Project,
    /// Its folder isn't there, or doesn't answer.
    pub(super) missing: bool,
}

impl TileMenu {
    pub(super) fn build(
        &self,
        menu: gpui_kit::component::menu::PopupMenu,
    ) -> gpui_kit::component::menu::PopupMenu {
        let id = self.project.id.clone();
        let pinned = self.project.pinned;
        let color_next = (self.project.color_index() + 1) % COLOR_COUNT;
        let open = {
            let (this, id) = (self.this.clone(), id.clone());
            PopupMenuItem::new("Open")
                .icon(IconName::FolderOpen)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.open_project(id.clone(), window, cx))
                        .ok();
                })
        };
        let new_window = {
            let (settings, projects, sessions, id) = (
                self.settings.clone(),
                self.projects.clone(),
                self.sessions.clone(),
                id.clone(),
            );
            PopupMenuItem::new("Open in new window")
                .icon(IconName::ExternalLink)
                .on_click(move |_, _, cx| {
                    // Already on show somewhere (this window included):
                    // bring that window forward rather than open it twice.
                    if let Some(shown) = crate::windows::window_showing(&id, None, cx) {
                        crate::windows::focus(shown, cx);
                        return;
                    }
                    projects.update(cx, |store, cx| store.touch_opened(&id, cx));
                    crate::app::open_project_window(
                        settings.clone(),
                        projects.clone(),
                        sessions.clone(),
                        Some(id.clone()),
                        cx,
                    )
                    .detach_and_log_err(cx);
                })
        };
        let pin = {
            let (projects, id) = (self.projects.clone(), id.clone());
            PopupMenuItem::new(if pinned { "Unpin" } else { "Pin to top" })
                .icon(if pinned {
                    IconName::PinOff
                } else {
                    IconName::Pin
                })
                .on_click(move |_, _, cx| {
                    projects.update(cx, |store, cx| {
                        store.update_project(&id, cx, |project| project.pinned = !project.pinned);
                    });
                })
        };
        let rename = {
            let (projects, id, name) =
                (self.projects.clone(), id.clone(), self.project.name.clone());
            PopupMenuItem::new("Rename…")
                .icon(IconName::Pencil)
                .on_click(move |_, window, cx| {
                    let (projects, id) = (projects.clone(), id.clone());
                    ui::text_prompt(
                        window,
                        cx,
                        "Rename project",
                        "Rename",
                        vec![PromptField::new("Name").value(name.clone())],
                        move |values, _, cx| {
                            let Some(new_name) = values.first().map(|name| name.trim().to_owned())
                            else {
                                return;
                            };
                            if new_name.is_empty() {
                                return;
                            }
                            projects.update(cx, |store, cx| {
                                store.update_project(&id, cx, |project| project.name = new_name);
                            });
                        },
                    );
                })
        };
        let recolor = {
            let (projects, id) = (self.projects.clone(), id.clone());
            PopupMenuItem::element(move |_, _| {
                h_flex()
                    .gap(space::s2())
                    .items_center()
                    .child(
                        div()
                            .size(size::color_dot())
                            .rounded(radius::DOT)
                            .bg(project_color(color_next)),
                    )
                    .child("Change color")
            })
            .on_click(move |_, _, cx| {
                projects.update(cx, |store, cx| {
                    store.update_project(&id, cx, |project| project.color = Some(color_next));
                });
            })
        };
        let choose_icon = {
            let (this, id) = (self.this.clone(), id.clone());
            PopupMenuItem::new("Choose icon…")
                .icon(IconName::Image)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.choose_icon(id.clone(), window, cx))
                        .ok();
                })
        };
        let auto_icon = matches!(self.project.icon, ProjectIcon::Custom(_)).then(|| {
            let (projects, id) = (self.projects.clone(), id.clone());
            PopupMenuItem::new("Use automatic icon")
                .icon(IconName::RefreshCw)
                .on_click(move |_, _, cx| {
                    projects.update(cx, |store, cx| {
                        store.update_project(&id, cx, |project| project.icon = ProjectIcon::Auto);
                    });
                })
        });
        let relink = {
            let (this, id) = (self.this.clone(), id.clone());
            PopupMenuItem::new("Relink folder…")
                .icon(IconName::FolderSymlink)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.prompt_relink(id.clone(), window, cx))
                        .ok();
                })
        };
        let reveal = {
            let path = self.project.path.clone();
            PopupMenuItem::new("Reveal in file manager")
                .icon(IconName::ExternalLink)
                .disabled(self.missing)
                .on_click(move |_, _, _| reveal_in_file_manager(&path))
        };
        let remove = {
            let (projects, id, name) =
                (self.projects.clone(), id.clone(), self.project.name.clone());
            PopupMenuItem::new("Remove project…")
                .icon(IconName::Trash)
                .on_click(move |_, window, cx| {
                    confirm_remove(projects.clone(), id.clone(), &name, window, cx);
                })
        };
        let mut menu = menu
            .item(open)
            .item(new_window)
            .separator()
            .item(pin)
            .item(rename)
            .item(recolor)
            .item(choose_icon);
        if let Some(auto_icon) = auto_icon {
            menu = menu.item(auto_icon);
        }
        menu.separator()
            .item(relink)
            .item(reveal)
            .separator()
            .item(remove)
    }
}
