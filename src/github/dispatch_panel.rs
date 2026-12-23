//! A form in a tab for starting a workflow by hand (`workflow_dispatch`):
//! pick the workflow and the branch, fill in the inputs its file declares,
//! and run it. The new run shows in the CI list once GitHub queues it. Not
//! saved with the layout.

use crate::tab::TabPanel;
use crate::ui::Button;
use forge::{Workflow, WorkflowInput};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Rgba, SharedString,
    Subscription, Task, Window, div,
};

use super::forge_store::ForgeStore;
use super::panel::{Need, explain};
use super::widgets::framed;
use super::write::{self, Writes};
use crate::tab::TabActivated;
use crate::ui::tokens;
use crate::ui::{self, color, radius, size, space, text};

/// One input's value as filled in.
enum Value {
    Text(Entity<TextareaState>),
    Flag(bool),
    Choice(String),
}

/// What the chosen workflow's file says, read for a branch.
enum Inputs {
    Reading,
    /// It can't be started by hand on that branch.
    NotDispatchable,
    Read(Vec<(WorkflowInput, Value)>),
    Failed(SharedString),
}

pub struct DispatchPanel {
    store: Entity<ForgeStore>,
    workflows: Option<Result<Vec<Workflow>, SharedString>>,
    chosen: Option<usize>,
    branch: Entity<InputState>,
    inputs: Option<Inputs>,
    /// The branch `inputs` were read for; a mismatch blocks the run.
    inputs_branch: Option<String>,
    writes: Writes,
    focus: FocusHandle,
    task: Option<Task<()>>,
    inputs_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for DispatchPanel {}
impl EventEmitter<TabActivated> for DispatchPanel {}

impl Focusable for DispatchPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for DispatchPanel {
    /// Never restored.
    fn panel_name(&self) -> &'static str {
        "github-dispatch"
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState::new(self.panel_name())
    }
}

impl DispatchPanel {
    pub fn new(store: Entity<ForgeStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let branch = {
            let store = store.read(cx);
            store
                .current_branch(cx)
                .or_else(|| store.default_branch())
                .unwrap_or_else(|| "main".to_owned())
        };
        let branch = cx.new(|cx| InputState::new(window, cx).default_value(branch));
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            cx.subscribe_in(
                &branch,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.read_inputs(window, cx);
                    }
                },
            ),
        ];
        let mut this = Self {
            store,
            workflows: None,
            chosen: None,
            branch,
            inputs: None,
            inputs_branch: None,
            writes: Writes::default(),
            focus,
            task: None,
            inputs_task: None,
            _subscriptions: subscriptions,
        };
        this.read_workflows(cx);
        this
    }

    pub fn store(&self) -> &Entity<ForgeStore> {
        &self.store
    }

    pub fn title(&self) -> SharedString {
        "Run workflow".into()
    }

    fn writes(this: &mut Self) -> &mut Writes {
        &mut this.writes
    }

    fn read_workflows(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let (Some((_, repo)), Some(forge)) = (store.remote().cloned(), store.forge(cx)) else {
            self.workflows = Some(Err("Not signed in to GitHub".into()));
            cx.notify();
            return;
        };
        self.task = Some(cx.spawn(async move |this, cx| {
            let read = smol::unblock(move || forge.workflows(&repo)).await;
            this.update(cx, |this, cx| {
                this.workflows = Some(
                    read.map(|workflows| {
                        workflows.into_iter().filter(|flow| flow.active).collect()
                    })
                    .map_err(|error| explain(&error, Need::Actions).into()),
                );
                cx.notify();
            })
            .ok();
        }));
    }

    fn choose(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = Some(ix);
        self.read_inputs(window, cx);
    }

    fn chosen(&self) -> Option<&Workflow> {
        let workflows = self.workflows.as_ref()?.as_ref().ok()?;
        workflows.get(self.chosen?)
    }

    fn branch_name(&self, cx: &App) -> String {
        self.branch.read(cx).value().trim().to_owned()
    }

    /// Reads the chosen workflow's inputs from its file on the branch.
    fn read_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workflow) = self.chosen().cloned() else {
            return;
        };
        let branch = self.branch_name(cx);
        let store = self.store.read(cx);
        let (Some((_, repo)), Some(forge)) = (store.remote().cloned(), store.forge(cx)) else {
            return;
        };
        self.inputs = Some(Inputs::Reading);
        let read_for = branch.clone();
        self.inputs_task = Some(cx.spawn_in(window, async move |this, cx| {
            let read =
                smol::unblock(move || forge.workflow_inputs(&repo, &workflow, &branch)).await;
            this.update_in(cx, |this, window, cx| {
                this.inputs_branch = Some(read_for);
                this.inputs = Some(match read {
                    Ok(None) => Inputs::NotDispatchable,
                    Ok(Some(inputs)) => Inputs::Read(
                        inputs
                            .into_iter()
                            .map(|input| {
                                let default = input.default.clone().unwrap_or_default();
                                let value = match input.kind.as_str() {
                                    "boolean" => Value::Flag(default == "true"),
                                    "choice" => Value::Choice(if default.is_empty() {
                                        input.options.first().cloned().unwrap_or_default()
                                    } else {
                                        default
                                    }),
                                    _ => Value::Text(cx.new(|cx| {
                                        TextareaState::new(window, cx)
                                            .auto_grow(2, 8)
                                            .default_value(default)
                                    })),
                                };
                                (input, value)
                            })
                            .collect(),
                    ),
                    Err(error) => Inputs::Failed(explain(&error, Need::Actions).into()),
                });
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workflow) = self.chosen().cloned() else {
            return;
        };
        // Inputs belong to the branch they were read for; never dispatch
        // one branch with another branch's inputs.
        if self.inputs_branch.as_deref() != Some(self.branch_name(cx).as_str()) {
            self.writes.set_error(
                "The branch changed since these inputs were read. Press \
                 Enter in the Branch field to re-read them first.",
            );
            cx.notify();
            return;
        }
        let Some(Inputs::Read(inputs)) = &self.inputs else {
            return;
        };
        let mut values = Vec::new();
        for (input, value) in inputs {
            let value = match value {
                Value::Text(state) => state.read(cx).value().to_string(),
                Value::Flag(on) => on.to_string(),
                Value::Choice(choice) => choice.clone(),
            };
            if input.required && value.trim().is_empty() {
                self.writes
                    .set_error(format!("\"{}\" is required", input.name));
                cx.notify();
                return;
            }
            values.push((input.name.clone(), value));
        }
        let branch = self.branch_name(cx);
        let store = self.store.clone();
        let done = format!(
            "Started {} on {branch}; it shows in the CI list shortly",
            workflow.name
        );
        write::start(
            self,
            Self::writes,
            &store,
            "Starting the workflow…",
            Need::Actions,
            window,
            cx,
            move |forge, repo| forge.dispatch_workflow(repo, workflow.id, &branch, &values),
            move |this, (), _, _| this.writes.set_done(done),
        );
    }

    /// One grouped block of the form: a card holding fields.
    fn section() -> gpui_kit::Div {
        framed().w_full().gap(space::s3()).p(space::s4())
    }

    /// A menu's button, framed like the text fields around it.
    fn picker(button: Button) -> AnyElement {
        div()
            .w_full()
            .min_w_0()
            .py(space::s1())
            .rounded(radius::MENU)
            .border_1()
            .border_color(color::border())
            .bg(color::sunken())
            .child(button.small().w_full().ghost().dropdown_caret(true))
            .into_any_element()
    }

    /// A field's name.
    fn label(label: impl Into<SharedString>) -> gpui_kit::Div {
        div()
            .text_size(text::xs())
            .font_weight(FontWeight::MEDIUM)
            .text_color(color::text_secondary())
            .child(label.into())
    }

    /// A field's hint, under its name.
    fn hint(hint: impl Into<SharedString>) -> gpui_kit::Div {
        div()
            .text_size(text::xs())
            .text_color(color::text_tertiary())
            .child(hint.into())
    }

    /// A labeled field: its name, an optional hint, then the control.
    fn field(
        label: impl Into<SharedString>,
        hint: Option<SharedString>,
        control: impl IntoElement,
    ) -> gpui_kit::Div {
        v_flex()
            .gap(space::s1())
            .child(Self::label(label))
            .children(hint.map(Self::hint))
            .child(control)
    }

    /// A line of the form's state, not a control.
    fn line(words: impl Into<SharedString>, tint: Rgba) -> gpui_kit::Div {
        div()
            .text_size(text::sm())
            .text_color(tint)
            .child(words.into())
    }

    /// Placeholder fields while a workflow's inputs are read, shaped like the
    /// rows that replace them so the card barely moves.
    fn input_skeleton() -> AnyElement {
        v_flex()
            .gap(space::s3())
            .children((0..2).map(|_| {
                v_flex()
                    .gap(space::s1())
                    .child(
                        div()
                            .h(text::xs())
                            .w(gpui_kit::relative(0.24))
                            .rounded(radius::SM)
                            .bg(color::raised()),
                    )
                    .child(
                        div()
                            .h(tokens::github::INPUT)
                            .w_full()
                            .rounded(radius::MD)
                            .bg(color::raised()),
                    )
            }))
            .into_any_element()
    }

    fn input_row(
        &self,
        ix: usize,
        input: &WorkflowInput,
        value: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = if input.required {
            format!("{} *", input.name)
        } else {
            input.name.clone()
        };
        // A boolean is a row of its own: the name and hint on the left, the
        // switch (with its on/off word) on the right, so the switch always
        // reads as labeled.
        if let Value::Flag(on) = value {
            let on = *on;
            return h_flex()
                .w_full()
                .items_center()
                .gap(space::s3())
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(space::s1())
                        .child(Self::label(name))
                        .children(input.description.clone().map(Self::hint)),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .gap(space::s2())
                        .items_center()
                        .child(
                            div()
                                .text_size(text::xs())
                                .text_color(color::text_tertiary())
                                .child(if on { "On" } else { "Off" }),
                        )
                        .child(
                            ui::switch(("dispatch-flag", ix), on, input.name.clone()).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(Inputs::Read(inputs)) = &mut this.inputs
                                        && let Some((_, value)) = inputs.get_mut(ix)
                                    {
                                        *value = Value::Flag(!on);
                                    }
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .into_any_element();
        }
        let field: AnyElement = match value {
            Value::Text(state) => div()
                .w_full()
                .child(ui::text_area(state, cx))
                .into_any_element(),
            Value::Flag(_) => unreachable!("flags are handled above"),
            Value::Choice(choice) => {
                let options = input.options.clone();
                let weak = cx.entity().downgrade();
                let current = choice.clone();
                Self::picker(
                    Button::new(("dispatch-choice", ix))
                        .label(choice.clone())
                        .dropdown_menu(move |mut menu, _, _| {
                            for option in &options {
                                let (weak, option) = (weak.clone(), option.clone());
                                menu = menu.item(
                                    PopupMenuItem::new(option.clone())
                                        .checked(option == current)
                                        .on_click(move |_, _, cx| {
                                            let option = option.clone();
                                            weak.update(cx, |this, cx| {
                                                if let Some(Inputs::Read(inputs)) = &mut this.inputs
                                                    && let Some((_, value)) = inputs.get_mut(ix)
                                                {
                                                    *value = Value::Choice(option);
                                                }
                                                cx.notify();
                                            })
                                            .ok();
                                        }),
                                );
                            }
                            menu
                        }),
                )
            }
        };
        Self::field(name, input.description.clone().map(Into::into), field).into_any_element()
    }
}

impl Render for DispatchPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let repo = self
            .store
            .read(cx)
            .remote()
            .map(|(_, repo)| repo.full_name())
            .unwrap_or_default();
        let workflows: Result<Vec<Workflow>, SharedString> = match &self.workflows {
            None => Ok(Vec::new()),
            Some(read) => read.clone(),
        };
        let reading = self.workflows.is_none();
        let chosen_name = self
            .chosen()
            .map(|flow| flow.name.clone())
            .unwrap_or_else(|| {
                if reading {
                    "Reading the workflows…"
                } else {
                    "Choose a workflow"
                }
                .to_owned()
            });
        let picker = {
            let weak = cx.entity().downgrade();
            let list = workflows.clone().unwrap_or_default();
            let chosen = self.chosen;
            Self::picker(
                Button::new("dispatch-workflow")
                    .label(chosen_name)
                    .disabled(list.is_empty())
                    .dropdown_menu(move |mut menu, _, _| {
                        menu = menu.max_h(size::menu_height()).scrollable(true);
                        for (ix, flow) in list.iter().enumerate() {
                            let weak = weak.clone();
                            menu = menu.item(
                                PopupMenuItem::new(format!("{}  ({})", flow.name, flow.path))
                                    .checked(chosen == Some(ix))
                                    .on_click(move |_, window, cx| {
                                        weak.update(cx, |this, cx| this.choose(ix, window, cx))
                                            .ok();
                                    }),
                            );
                        }
                        menu
                    }),
            )
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut can_run = false;
        match &self.inputs {
            None => rows.push(
                Self::line(
                    if self.chosen.is_some() {
                        "Choose the branch, then read its inputs."
                    } else {
                        "Pick a workflow to see its inputs."
                    },
                    color::text_tertiary(),
                )
                .into_any_element(),
            ),
            Some(Inputs::Reading) => rows.push(Self::input_skeleton()),
            Some(Inputs::NotDispatchable) => rows.push(
                Self::line(
                    "This workflow has no workflow_dispatch trigger on that branch, so it can't be started by hand.",
                    color::text_secondary(),
                )
                .into_any_element(),
            ),
            Some(Inputs::Failed(error)) => {
                rows.push(Self::line(error.clone(), color::danger()).into_any_element())
            }
            Some(Inputs::Read(inputs)) => {
                can_run = true;
                if inputs.is_empty() {
                    rows.push(
                        Self::line("This workflow takes no inputs.", color::text_tertiary())
                            .into_any_element(),
                    );
                }
                for (ix, (input, value)) in inputs.iter().enumerate() {
                    rows.push(self.input_row(ix, input, value, cx));
                }
            }
        }
        let busy = self.writes.busy();
        let unread = workflows
            .as_ref()
            .err()
            .map(|error| Self::line(error.clone(), color::danger()));
        div()
            .id("dispatch-scroll")
            .size_full()
            .track_focus(&self.focus)
            .overflow_y_scrollbar()
            .child(
                v_flex().w_full().items_center().child(
                    v_flex()
                        .w_full()
                        .max_w(size::reading_column())
                        .p(space::s4())
                        .gap(space::s4())
                        .child(
                            v_flex()
                                .gap(space::s1())
                                .child(
                                    h_flex()
                                        .gap(space::s2())
                                        .items_center()
                                        .child(
                                            Icon::new(Lucide::Play)
                                                .size(size::icon())
                                                .text_color(color::text()),
                                        )
                                        .child(
                                            div()
                                                .text_size(text::lg())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(color::text())
                                                .child("Run workflow"),
                                        ),
                                )
                                .when(!repo.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_size(text::sm())
                                            .text_color(color::text_tertiary())
                                            .child(repo),
                                    )
                                }),
                        )
                        .child(
                            Self::section()
                                .child(Self::field("Workflow", None, picker))
                                .child(Self::field(
                                    "Branch",
                                    Some(
                                        "The workflow and its inputs are read from this branch."
                                            .into(),
                                    ),
                                    h_flex()
                                        .gap(space::s1())
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(ui::field(&self.branch, cx)),
                                        )
                                        .child(
                                            ui::icon_button(
                                                "dispatch-reread",
                                                Lucide::RefreshCw,
                                                "Read the inputs for this branch",
                                            )
                                            .on_click(
                                                cx.listener(|this, _, window, cx| {
                                                    this.read_inputs(window, cx)
                                                }),
                                            ),
                                        ),
                                ))
                                .children(unread),
                        )
                        .child(
                            Self::section()
                                .child(
                                    div()
                                        .text_size(text::sm())
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(color::text())
                                        .child("Inputs"),
                                )
                                .children(rows),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(space::s3())
                                .child(div().flex_1().min_w_0().children(self.writes.status()))
                                .child(
                                    Button::new("dispatch-run")
                                        .label("Start run")
                                        .icon(Lucide::Play)
                                        .primary()
                                        .small()
                                        .disabled(!can_run || busy)
                                        .on_click(
                                            cx.listener(|this, _, window, cx| this.run(window, cx)),
                                        ),
                                ),
                        ),
                ),
            )
            .into_any_element()
    }
}

impl TabPanel for DispatchPanel {
    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        let icon = crate::tab::tab_icon(gpui_kit::assets::IconName::Play);
        (self.title(), icon.into_any_element())
    }
}
