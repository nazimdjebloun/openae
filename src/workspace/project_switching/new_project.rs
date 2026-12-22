use super::*;

/// The dialog form for creating a new project folder.
pub(super) struct NewProjectForm {
    workspace: WeakEntity<Workspace>,
    projects: Entity<ProjectStore>,
    pub(super) name: Entity<InputState>,
    parent: PathBuf,
    parent_label: SharedString,
    init_git: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl NewProjectForm {
    pub(super) fn new(
        workspace: WeakEntity<Workspace>,
        projects: Entity<ProjectStore>,
        parent: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("my-project"));
        let subscriptions =
            vec![
                cx.subscribe_in(
                    &name,
                    window,
                    |this, _, event: &InputEvent, window, cx| match event {
                        InputEvent::PressEnter { .. } => this.submit(window, cx),
                        InputEvent::Change if this.error.is_some() => {
                            this.error = None;
                            cx.notify();
                        }
                        _ => {}
                    },
                ),
            ];
        Self {
            workspace,
            projects,
            name,
            parent_label: parent.display().to_string().into(),
            parent,
            init_git: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        let result = self.projects.update(cx, |store, cx| {
            store.create_project(&self.parent, &name, self.init_git, cx)
        });
        match result {
            Ok(created) => {
                self.error = None;
                window.close_dialog(cx);
                self.workspace
                    .update(cx, |workspace, cx| {
                        workspace.switch_project(created.id, window, cx);
                    })
                    .ok();
                if let Some(warning) = created.warning {
                    show_error(window, cx, "Git repository not created", warning);
                }
            }
            Err(message) => {
                self.error = Some(message.into());
                cx.notify();
            }
        }
    }

    fn choose_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose where to create the project".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(folder) = paths.into_iter().next()
            {
                this.update_in(cx, |form, _, cx| {
                    form.parent_label = folder.display().to_string().into();
                    form.parent = folder;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }
}

impl Render for NewProjectForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let tick = weak.clone();
        let choose = cx.listener(|this, _: &ClickEvent, window, cx| {
            this.choose_parent(window, cx);
        });
        v_flex()
            .gap(space::s3())
            .w_full()
            .child(
                v_flex()
                    .gap(space::s1())
                    .child(
                        div()
                            .text_size(text::xs())
                            .text_color(color::text_secondary())
                            .child("Name"),
                    )
                    .child(crate::ui::field(&self.name, cx)),
            )
            .child(
                v_flex()
                    .gap(space::s1())
                    .child(
                        div()
                            .text_size(text::xs())
                            .text_color(color::text_secondary())
                            .child("Location"),
                    )
                    .child(
                        h_flex()
                            .gap(space::s1())
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(size::rail_button())
                                    .px(space::s2())
                                    .flex()
                                    .items_center()
                                    .rounded(radius::MD)
                                    .border_1()
                                    .border_color(color::border_subtle())
                                    .bg(color::raised())
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(text::sm())
                                            .child(self.parent_label.clone()),
                                    ),
                            )
                            .child(
                                Button::new("new-project-choose")
                                    .label("Choose…")
                                    .small()
                                    .on_click(choose),
                            ),
                    ),
            )
            .child(
                Checkbox::new("new-project-init-git")
                    .label("Initialize a Git repository")
                    .checked(self.init_git)
                    .on_click(move |checked, _, cx| {
                        tick.update(cx, |form, cx| {
                            form.init_git = *checked;
                            cx.notify();
                        })
                        .ok();
                    }),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .text_size(text::xs())
                    .text_color(color::danger())
                    .child(error)
            }))
    }
}
