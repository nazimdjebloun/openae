//! Projects: switching in place, the rail's project tiles and their menu,
//! adding a folder, creating a new project, relinking, renaming, icons and
//! removal.
//!
//! Opening a project brings the window already showing it to the front. Only
//! its worktrees can be opened in windows of their own, each folder in one at
//! most (see [`crate::windows`]).

use std::cell::Cell;
use std::path::{Path, PathBuf};

use crate::ui::Button;
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AbsoluteLength, AnyElement, AnyWindowHandle, App, ClickEvent, Entity, Focusable, FontWeight,
    PathPromptOptions, Rgba, SharedString, Subscription, TestSupportExt as _, WeakEntity, Window,
    div,
};
use projects::{
    COLOR_COUNT, PROJECT_COLORS, Project, ProjectIcon, ProjectId, is_icon_file, normalize_path,
};

use crate::chat::at_work::AtWork;
use crate::chat::pool;
use crate::commands::OpenFolder;
use crate::git::repo_store::memory;
use crate::project_store::{Checkout, Folder, ProjectStore};
use crate::ui::tokens::{color, radius, size, space, text};
use crate::ui::{self, PromptField};

use super::Workspace;

mod ahead;
mod avatar;
mod confirm;
mod new_project;
mod tile_menu;
mod util;
pub(crate) use util::reveal_in_file_manager;

pub(in crate::workspace) use ahead::Ahead;
use ahead::{LONGEST, Wanted, shown_chats};
use avatar::project_avatar;
use confirm::confirm_remove;
use new_project::NewProjectForm;
use tile_menu::TileMenu;
use util::{default_parent, show_error};

/// A project tile being dragged along the rail, and what follows the pointer.
#[derive(Clone)]
struct DragProject {
    project: Project,
    icon: Option<PathBuf>,
    /// Where it is on the rail.
    ix: usize,
}

impl Render for DragProject {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size(size::rail_button())
            .flex()
            .items_center()
            .justify_center()
            .child(project_avatar(
                &self.project,
                self.icon.clone(),
                true,
                false,
                AtWork::default(),
                false,
            ))
    }
}

impl Workspace {
    /// Shows project `id`: brings the window already showing it to the
    /// front, or else opens it in this window, in the folder it showed last.
    pub(crate) fn open_project(
        &mut self,
        id: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_id.as_ref() == Some(&id) && self.missing.is_none() {
            self.switching_to = None;
            return;
        }
        let here = window.window_handle().window_id();
        if let Some(other) = crate::windows::window_showing(&id, Some(here), cx) {
            crate::windows::focus(other, cx);
            return;
        }
        self.switch_project(id, window, cx);
    }

    /// Opens the project `id` in this window: the current project is saved,
    /// `id` is marked opened, and its saved layout is put back. Agents at
    /// work carry on, and unfinished tabs wait. Callers outside this module
    /// go through [`Self::open_project`].
    pub fn switch_project(&mut self, id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_id.as_ref() == Some(&id) && self.missing.is_none() {
            return;
        }
        // A folder that isn't there is looked for no longer than it takes.
        let there = self.projects.read(cx).folder(&id) == Folder::There;
        let checkout = {
            let store = self.projects.read(cx);
            if there {
                store.last_checkout(&id)
            } else {
                store.main_checkout(&id)
            }
        };
        if let Some(checkout) = checkout {
            self.read_then_show(checkout, window, cx);
        }
    }

    /// Shows the project folder or the worktree `checkout`: in the window
    /// that shows it, or else this one if it has the same project on show, or
    /// else the one that does, or else here.
    pub(crate) fn open_checkout(
        &mut self,
        checkout: Checkout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.missing.is_none()
            && self.checkout.as_ref().map(|shown| shown.id) == Some(checkout.id)
        {
            self.switching_to = None;
            return;
        }
        let here = window.window_handle().window_id();
        if let Some(other) = crate::windows::window_on(checkout.id, Some(here), cx) {
            self.switching_to = None;
            // It is a tab over there from now on.
            self.take_chat_out(&checkout, window, cx);
            self.hand_chat_to(other, cx);
            crate::windows::focus(other, cx);
            return;
        }
        let same = self.missing.is_none() && self.project_id.as_ref() == Some(&checkout.project);
        let other = (!same)
            .then(|| crate::windows::window_showing(&checkout.project, Some(here), cx))
            .flatten();
        if let Some(other) = other {
            let workspace = crate::windows::workspace_in(other, cx);
            let chat = self.chat_to_open.take();
            other
                .update(cx, |_, window, cx| {
                    window.activate_window();
                    if let Some(workspace) = workspace {
                        workspace
                            .update(cx, |this, cx| {
                                this.chat_to_open = chat;
                                this.open_checkout(checkout, window, cx);
                            })
                            .ok();
                    }
                })
                .ok();
            return;
        }
        self.read_then_show(checkout, window, cx);
    }

    /// The chat that was to be opened here is in a folder `other` shows, so
    /// it opens there.
    pub(super) fn hand_chat_to(&mut self, other: AnyWindowHandle, cx: &mut Context<Self>) {
        let Some((_, chat)) = self.chat_to_open.take() else {
            return;
        };
        let title = self
            .chats
            .read(cx)
            .title_of(&chat)
            .unwrap_or_default()
            .to_owned();
        let Some(workspace) = crate::windows::workspace_in(other, cx) else {
            return;
        };
        other
            .update(cx, |_, window, cx| {
                workspace
                    .update(cx, |this, cx| this.open_chat_tab(chat, title, window, cx))
                    .ok();
            })
            .ok();
    }

    /// Shows `checkout` once its chats, its files and its branch are read.
    /// That is a moment, but one this window needn't stand still for.
    fn read_then_show(&mut self, checkout: Checkout, window: &mut Window, cx: &mut Context<Self>) {
        let id = checkout.project.clone();
        let there = self.projects.read(cx).folder(&id) == Folder::There;
        if !there || cfg!(test) {
            return self.show(&checkout, window, cx);
        }
        let main = self.projects.read(cx).project(&id).map(|main| main.path);
        let saved = self.projects.read(cx).load_checkout(&checkout);
        // Chats still in memory need no reading.
        let in_memory =
            self.project_id.as_ref() == Some(&id) || main.is_none_or(|main| pool::has(&main, cx));
        let chats = (!in_memory).then(|| {
            let shown = saved.as_ref().map(shown_chats).unwrap_or_default();
            self.projects
                .read(cx)
                .database()
                .read_ahead(id.clone(), shown)
        });
        let root = checkout.path.clone();
        let wanted = Wanted {
            settings: self.settings.read(cx).settings().clone(),
            expanded: saved.map(|saved| saved.layout.expanded).unwrap_or_default(),
            branch: !memory::knows(&root, cx),
            root: root.clone(),
        };
        let files = cx.background_spawn(async move { wanted.read() });
        let too_long = cx.background_executor().timer(LONGEST);
        self.switching_to = Some(checkout.id);
        cx.spawn_in(window, async move |this, cx| {
            let files = smol::future::or(async { Some(files.await) }, async {
                too_long.await;
                None
            });
            let chats = async {
                if let Some(chats) = chats {
                    chats.recv().await.ok();
                }
            };
            let (files, ()) = smol::future::zip(files, chats).await;
            this.update_in(cx, |this, window, cx| {
                // Unless another was picked meanwhile.
                if this.switching_to == Some(checkout.id) {
                    let mut ahead = files.unwrap_or_default();
                    if let Some(branch) = ahead.branch.take() {
                        memory::expect_branch(root, branch, cx);
                    }
                    this.ahead = Some(ahead);
                    this.show(&checkout, window, cx);
                    // Out of date by the time it is shown after all.
                    this.ahead = None;
                }
                this.projects.read(cx).database().forget_ahead();
            })
            .ok();
        })
        .detach();
    }

    pub(in crate::workspace) fn show(
        &mut self,
        checkout: &Checkout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.carry_chat(checkout, window, cx);
        self.save(cx);
        let saved = self.projects.update(cx, |store, cx| {
            store.touch_opened(&checkout.project, cx);
            store.load_checkout(checkout)
        });
        self.rebuild_with(Some(checkout.project.clone()), saved, window, cx);
    }

    /// Opens the folder at `path`: a worktree as part of its project, any
    /// other as a project, which is added to the list if needed.
    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = normalize_path(&path);
        if self.projects.read(cx).knows_folder(&path) {
            return self.open_found(&path, &[], window, cx);
        }
        let folder = path.clone();
        let repo = cx.background_spawn(async move { git::folders_of_worktree(&folder) });
        cx.spawn_in(window, async move |this, cx| {
            let repo = repo.await;
            this.update_in(cx, |this, window, cx| {
                this.open_found(&path, &repo, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Opens the folder at `path`, which is a worktree of `repo` if of any.
    fn open_found(
        &mut self,
        path: &Path,
        repo: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opened = self
            .projects
            .update(cx, |store, cx| store.open_folder(path, repo, cx));
        match opened {
            Ok(checkout) => self.open_checkout(checkout, window, cx),
            Err(message) => show_error(window, cx, "Couldn't open folder", message),
        }
    }

    /// Asks for a folder, then opens it as a project.
    pub(super) fn open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add project folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(folder) = paths.into_iter().next()
            {
                this.update_in(cx, |this, window, cx| {
                    this.open_path(folder, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Asks for the current project's new folder and relinks it.
    pub(super) fn prompt_relink_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.project_id.clone() {
            self.prompt_relink(id, window, cx);
        }
    }

    /// Asks for `id`'s new folder and relinks it, keeping its saved tabs and
    /// state. A refusal (the folder is another project's) is shown.
    fn prompt_relink(&mut self, id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Relink project folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(folder) = paths.into_iter().next()
            {
                this.update_in(cx, |this, window, cx| {
                    let result = this
                        .projects
                        .update(cx, |store, cx| store.relink(&id, &folder, cx));
                    if let Err(message) = result {
                        show_error(window, cx, "Couldn't relink project", message);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Asks for an image, then makes it `id`'s avatar.
    fn choose_icon(&mut self, id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose project icon".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                this.update_in(cx, |this, window, cx| {
                    if !is_icon_file(&path) {
                        show_error(
                            window,
                            cx,
                            "Not an image",
                            "Pick a PNG, JPEG, GIF, WebP, BMP, ICO or SVG file.",
                        );
                        return;
                    }
                    this.projects.update(cx, |store, cx| {
                        store.update_project(&id, cx, |project| {
                            project.icon = ProjectIcon::Custom(path);
                        });
                    });
                })
                .ok();
            }
        })
        .detach();
    }

    /// Confirms, then removes the current project and its saved layout.
    pub(super) fn confirm_remove_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            confirm_remove(self.projects.clone(), project.id, &project.name, window, cx);
        }
    }

    /// The title bar's project menu: every project, then adding or creating
    /// one.
    pub(super) fn project_switcher(&self, project: String, cx: &Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let store = self.projects.read(cx);
        let listed: Vec<(Project, Folder)> = store
            .ordered()
            .into_iter()
            .map(|project| {
                let folder = store.folder(&project.id);
                (project, folder)
            })
            .collect();
        let current = self.project_id.clone();
        Button::new("project-switcher")
            .label(project)
            .ghost()
            .xsmall()
            .dropdown_caret(true)
            .tooltip("Switch project")
            .dropdown_menu(move |mut menu, _, _| {
                for (item, folder) in &listed {
                    let name = match folder {
                        Folder::There => item.name.clone(),
                        Folder::Gone => format!("{} (missing)", item.name),
                        Folder::Silent => format!("{} (not answering)", item.name),
                    };
                    let parent = item.path.display().to_string();
                    let is_current = current.as_ref() == Some(&item.id);
                    let (this, id) = (this.clone(), item.id.clone());
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            v_flex().child(name.clone()).child(
                                div()
                                    .text_size(text::xs())
                                    .text_color(color::text_tertiary())
                                    .child(parent.clone()),
                            )
                        })
                        .checked(is_current)
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.open_project(id.clone(), window, cx))
                                .ok();
                        }),
                    );
                }
                if !listed.is_empty() {
                    menu = menu.separator();
                }
                let this_new = this.clone();
                menu.menu("Add project…", Box::new(OpenFolder)).item(
                    PopupMenuItem::new("New project…").on_click(move |_, window, cx| {
                        this_new
                            .update(cx, |this, cx| this.new_project_dialog(window, cx))
                            .ok();
                    }),
                )
            })
    }

    /// The rail's project tiles under the navigation icons, in rail order,
    /// a gap between the pinned ones and the rest, with the add button
    /// closing the list. The list scrolls when there are
    /// more than fit, so Settings never leaves the rail.
    pub(super) fn project_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let listed = self.projects.read(cx).ordered();
        let this = cx.entity().downgrade();
        let add = Button::new("rail-project-add")
            .icon(Icon::new(IconName::Plus).size(size::icon()))
            .ghost()
            .w(size::rail_button())
            .h(size::rail_button())
            .rounded(radius::MD)
            .text_color(color::text_tertiary())
            .tooltip("Add project")
            .dropdown_menu(move |menu, _, _| {
                let (add_this, new_this) = (this.clone(), this.clone());
                menu.item(
                    PopupMenuItem::new("Add existing folder…")
                        .icon(IconName::FolderOpen)
                        .on_click(move |_, window, cx| {
                            add_this
                                .update(cx, |this, cx| this.open_folder(window, cx))
                                .ok();
                        }),
                )
                .item(
                    PopupMenuItem::new("New project…")
                        .icon(IconName::FolderPlus)
                        .on_click(move |_, window, cx| {
                            new_this
                                .update(cx, |this, cx| this.new_project_dialog(window, cx))
                                .ok();
                        }),
                )
            });
        div().w_full().flex_1().min_h_0().child(
            v_flex()
                .w_full()
                .items_center()
                .gap(space::s1())
                .children(listed.iter().enumerate().flat_map(|(ix, project)| {
                    let active = self.project_id.as_ref() == Some(&project.id);
                    let first_unpinned = ix > 0 && listed[ix - 1].pinned && !project.pinned;
                    let gap = first_unpinned
                        .then(|| div().h(space::s1()).flex_shrink_0().into_any_element());
                    let tile = self
                        .project_tile(project, ix, active, cx)
                        .into_any_element();
                    gap.into_iter().chain([tile])
                }))
                .child(add)
                .overflow_y_scrollbar(),
        )
    }

    /// One project on the rail: the same square as the navigation buttons,
    /// with the project's avatar inside. The open one is at full strength
    /// beside the bar at the rail's edge, with no box around it: a filled
    /// square is a panel's. Dragging a tile onto another puts it there.
    fn project_tile(
        &self,
        project: &Project,
        ix: usize,
        active: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let folder = self.projects.read(cx).folder(&project.id);
        let missing = folder != Folder::There;
        let agents = self.agents_at_work.read(cx).of(&project.path);
        // The open project's list says it itself.
        let unsent = !active && self.unsent_projects.read(cx).contains(&project.id);
        let mut tooltip = match agents {
            _ if folder == Folder::Gone => format!("{} (folder missing)", project.name),
            _ if missing => format!("{} (folder not answering)", project.name),
            AtWork { waiting: 1, .. } => format!("{} · 1 chat is waiting for you", project.name),
            AtWork { waiting, .. } if waiting > 1 => {
                format!("{} · {waiting} chats are waiting for you", project.name)
            }
            AtWork { working: true, .. } => format!("{} · an agent is working", project.name),
            AtWork { .. } => project.name.clone(),
        };
        if unsent && !missing {
            tooltip.push_str(" · unsent message");
        }
        let icon = self.projects.read(cx).icon_for(&project.id);
        let avatar = project_avatar(project, icon.clone(), active, missing, agents, unsent);
        let tile_id: SharedString = format!("rail-project-{}", project.id.as_str()).into();
        let this = cx.entity().downgrade();
        let click_id = project.id.clone();
        let menu = TileMenu {
            this: this.clone(),
            projects: self.projects.clone(),
            settings: self.settings.clone(),
            project: project.clone(),
            missing,
        };
        let drag = DragProject {
            project: project.clone(),
            icon,
            ix,
        };
        let (projects, target) = (self.projects.clone(), project.id.clone());
        ui::rail_slot(
            tile_id,
            ui::RailTip::new(tooltip, self.rail_tooltip_key),
            ui::RailState::Rest,
            avatar,
        )
        .when(active, |tile| tile.child(ui::rail_mark()))
        .on_drag(drag, |drag, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| drag.clone())
        })
        .drag_over::<DragProject>(move |mut tile, drag, _, _| {
            // The edge it lands at: the dragged tile takes this one's place,
            // and this one moves toward where that came from.
            let edge = Some(AbsoluteLength::from(size::drop_edge()));
            if drag.ix < ix {
                tile.border_widths.bottom = edge;
            } else if drag.ix > ix {
                tile.border_widths.top = edge;
            }
            tile.border_color(color::drop_edge())
        })
        .on_drop(move |drag: &DragProject, _, cx| {
            projects.update(cx, |store, cx| {
                store.move_project(&drag.project.id, &target, cx);
            });
        })
        .on_click(move |_: &ClickEvent, window, cx| {
            this.update(cx, |this, cx| {
                this.open_project(click_id.clone(), window, cx);
            })
            .ok();
        })
        .test_support()
        .context_menu(move |menu_builder, _, _| menu.build(menu_builder))
        .occlude(true)
    }

    /// Asks for a name and location (and whether to run `git init`), then
    /// creates the folder and opens it as a project.
    pub(super) fn new_project_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self
            .project(cx)
            .and_then(|project| project.path.parent().map(Path::to_path_buf))
            .filter(|parent| parent.is_dir())
            .or_else(default_parent)
            .unwrap_or_default();
        let weak = cx.entity().downgrade();
        let form =
            cx.new(|cx| NewProjectForm::new(weak, self.projects.clone(), parent, window, cx));
        let dialog_form = form.clone();
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                let focus = dialog_form.read(cx).name.focus_handle(cx);
                focus.focus(window, cx);
            }
            let create_form = dialog_form.clone();
            let footer = h_flex()
                .w_full()
                .items_center()
                .justify_end()
                .gap(space::s2())
                .child(ui::dialog_secondary_button(
                    "new-project-cancel",
                    "Cancel",
                    |_, window, cx| window.close_dialog(cx),
                ))
                .child(ui::dialog_primary_button(
                    "new-project-create",
                    "Create",
                    move |_, window, cx| {
                        create_form.update(cx, |form, cx| form.submit(window, cx));
                    },
                ));
            ui::styled_dialog(dialog, 440.).child(ui::dialog_frame(
                "New project".into(),
                Some("Create a new folder and open it as a project.".into()),
                dialog_form.clone(),
                footer,
                |_, window, cx| window.close_dialog(cx),
            ))
        });
    }
}
