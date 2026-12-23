//! A form in a tab for opening an issue, or a pull request from the
//! checked-out branch: a title, a Markdown body, and for a pull request the
//! base branch and whether it starts as a draft. On success the workspace
//! opens what was made and closes the form. Not saved with the layout.

use forge::NewPullRequest;
use gpui_kit::AnyElement;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, SharedString, Subscription,
    Window, div,
};

use super::forge_store::ForgeStore;
use super::panel::Need;
use super::widgets::{banner, framed, plain_pill};
use super::write::{self, Writes};
use crate::agent_tools::PullDraft;
use crate::tab::{TabActivated, TabPanel};
use crate::ui::glyph::{Glyph, resting};
use crate::ui::{self, Button, color, size, space, text};

/// What the form makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposeKind {
    Issue,
    /// A pull request from `head`, the checked-out branch.
    PullRequest {
        head: String,
    },
}

/// What the form asks the workspace to do.
#[derive(Debug, Clone)]
pub enum ComposeEvent {
    /// Made an issue: open it, close the form.
    CreatedIssue(u64),
    /// Made a pull request: open it, close the form.
    CreatedPull(u64),
    /// Close the form.
    Cancel,
}

pub struct ComposePanel {
    store: Entity<ForgeStore>,
    kind: ComposeKind,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    base: Entity<InputState>,
    draft: bool,
    /// What an agent filled in, until the user writes something else.
    filled: Option<PullDraft>,
    writes: Writes,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for ComposePanel {}
impl EventEmitter<TabActivated> for ComposePanel {}
impl EventEmitter<ComposeEvent> for ComposePanel {}

impl Focusable for ComposePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for ComposePanel {
    /// Never restored.
    fn panel_name(&self) -> &'static str {
        "github-compose"
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState::new(self.panel_name())
    }
}

impl ComposePanel {
    /// A form for `kind`, filled in from what an agent drafted if given. That
    /// one doesn't take the keyboard: the user is still in the chat.
    pub fn new(
        store: Entity<ForgeStore>,
        kind: ComposeKind,
        draft: Option<&PullDraft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let suggested = match &kind {
            ComposeKind::Issue => String::new(),
            ComposeKind::PullRequest { head } => title_from_branch(head),
        };
        let base_branch = store
            .read(cx)
            .default_branch()
            .unwrap_or_else(|| "main".to_owned());
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Title")
                .default_value(suggested)
        });
        let body = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(8, 30);
            state.set_placeholder("Describe it (Markdown)", window, cx);
            state
        });
        let base = cx.new(|cx| InputState::new(window, cx).default_value(base_branch));
        let notify =
            |_: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            };
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            cx.subscribe(&title, notify),
            cx.subscribe(&base, notify),
        ];
        if draft.is_none() {
            // The title takes the keys first.
            let handle = title.focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&handle, cx));
        }
        let mut this = Self {
            store,
            kind,
            title,
            body,
            base,
            draft: false,
            filled: None,
            writes: Writes::default(),
            focus,
            _subscriptions: subscriptions,
        };
        if let Some(draft) = draft {
            this.fill(draft, window, cx);
        }
        this
    }

    fn fill(&mut self, draft: &PullDraft, window: &mut Window, cx: &mut Context<Self>) {
        let (title, body) = (draft.title.clone(), draft.body.clone());
        self.title
            .update(cx, |input, cx| input.set_value(title, window, cx));
        self.body
            .update(cx, |input, cx| input.set_value(body, window, cx));
        if let Some(base) = draft.base.clone() {
            self.base
                .update(cx, |input, cx| input.set_value(base, window, cx));
        }
        self.draft = draft.draft;
        self.filled = Some(draft.clone());
        cx.notify();
    }

    /// Fills the form in again. `false` when the user has written in it: that
    /// is not an agent's to replace.
    pub fn refill(
        &mut self,
        draft: &PullDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (title, body) = (self.title.read(cx).value(), self.body.read(cx).value());
        let untouched = match &self.filled {
            Some(filled) => *title == *filled.title && *body == *filled.body,
            None => body.trim().is_empty(),
        };
        if untouched && !self.writes.busy() {
            self.fill(draft, window, cx);
        }
        untouched
    }

    pub fn store(&self) -> &Entity<ForgeStore> {
        &self.store
    }

    pub fn kind(&self) -> &ComposeKind {
        &self.kind
    }

    /// The tab's label.
    pub fn tab_title(&self) -> SharedString {
        match &self.kind {
            ComposeKind::Issue => "New issue".into(),
            ComposeKind::PullRequest { .. } => "New pull request".into(),
        }
    }

    fn writes(this: &mut Self) -> &mut Writes {
        &mut this.writes
    }

    /// Cancel: a written draft asks first; an untouched form just closes.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lost) = self.unsaved(cx) else {
            cx.emit(ComposeEvent::Cancel);
            return;
        };
        let this = cx.weak_entity();
        crate::ui::confirm(
            window,
            cx,
            "Discard this draft?",
            lost,
            "Discard",
            true,
            move |_, cx| {
                this.update(cx, |_, cx| cx.emit(ComposeEvent::Cancel)).ok();
            },
        );
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title.read(cx).value().trim().to_owned();
        if title.is_empty() {
            return;
        }
        let body = self.body.read(cx).value().to_string();
        let store = self.store.clone();
        match self.kind.clone() {
            ComposeKind::Issue => write::start(
                self,
                Self::writes,
                &store,
                "Opening the issue…",
                Need::Issues,
                window,
                cx,
                move |forge, repo| forge.create_issue(repo, &title, &body),
                |_, issue, _, cx| cx.emit(ComposeEvent::CreatedIssue(issue.number)),
            ),
            ComposeKind::PullRequest { head } => {
                let new = NewPullRequest {
                    title,
                    body,
                    head,
                    base: self.base.read(cx).value().trim().to_owned(),
                    draft: self.draft,
                };
                write::start(
                    self,
                    Self::writes,
                    &store,
                    "Opening the pull request…",
                    Need::PullRequests,
                    window,
                    cx,
                    move |forge, repo| forge.create_pull_request(repo, &new),
                    |_, pull, _, cx| cx.emit(ComposeEvent::CreatedPull(pull.number)),
                )
            }
        }
    }
}

impl Render for ComposePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (icon, heading) = match &self.kind {
            ComposeKind::Issue => (Lucide::CircleDot, "New issue"),
            ComposeKind::PullRequest { .. } => (Lucide::GitPullRequest, "New pull request"),
        };
        let repo = self
            .store
            .read(cx)
            .remote()
            .map(|(_, repo)| repo.full_name())
            .unwrap_or_default();
        let empty = self.title.read(cx).value().trim().is_empty();
        let busy = self.writes.busy();
        // A pull request needs its branch on GitHub.
        let unpushed = match &self.kind {
            ComposeKind::PullRequest { head } if !self.store.read(cx).head_pushed(cx) => {
                Some(format!(
                    "{head} isn't on GitHub yet: push it (Source Control, Push) before opening the pull request."
                ))
            }
            _ => None,
        };
        let field = |words: &'static str, input: AnyElement| {
            v_flex()
                .w_full()
                .gap(space::s1())
                .child(
                    div()
                        .text_size(text::xs())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text_secondary())
                        .child(words),
                )
                .child(input)
        };
        let (create, busy_words) = match self.kind {
            ComposeKind::Issue => ("Open issue", "Opening the issue…"),
            ComposeKind::PullRequest { .. } => ("Open pull request", "Opening the pull request…"),
        };
        // From where to where, for a pull request.
        let branches = match &self.kind {
            ComposeKind::Issue => None,
            ComposeKind::PullRequest { head } => Some(
                framed()
                    .w_full()
                    .p(space::s4())
                    .gap(space::s3())
                    .child(
                        h_flex()
                            .w_full()
                            .gap(space::s2())
                            .items_end()
                            .child(
                                field("Into", ui::field(&self.base, cx).into_any_element())
                                    .flex_1()
                                    .min_w_0(),
                            )
                            .child(
                                div().h(size::control()).flex().items_center().child(
                                    Icon::new(Lucide::ArrowLeft)
                                        .size(size::icon_sm())
                                        .text_color(color::text_tertiary()),
                                ),
                            )
                            .child(
                                field(
                                    "From",
                                    h_flex()
                                        .h(size::control())
                                        .items_center()
                                        .child(plain_pill(head.clone()))
                                        .into_any_element(),
                                )
                                .flex_1()
                                .min_w_0(),
                            ),
                    )
                    .children(unpushed.clone().map(|note| {
                        banner(
                            "compose-unpushed",
                            color::warning(),
                            resting(Glyph::Error, 16., color::warning()).into_any_element(),
                            "Not on GitHub yet",
                            Some(note.into()),
                            None,
                        )
                    })),
            ),
        };
        let draft = matches!(self.kind, ComposeKind::PullRequest { .. }).then(|| {
            let this = cx.entity().downgrade();
            Checkbox::new("compose-draft")
                .label("Open as a draft")
                .checked(self.draft)
                .on_click(move |checked, _, cx| {
                    this.update(cx, |this, cx| {
                        this.draft = *checked;
                        cx.notify();
                    })
                    .ok();
                })
        });
        div()
            .id("compose-scroll")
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
                                            Icon::new(icon)
                                                .size(size::icon())
                                                .text_color(color::text()),
                                        )
                                        .child(
                                            div()
                                                .text_size(text::lg())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(color::text())
                                                .child(heading),
                                        ),
                                )
                                .when(!repo.is_empty(), |head| {
                                    head.child(
                                        div()
                                            .text_size(text::sm())
                                            .text_color(color::text_tertiary())
                                            .child(repo),
                                    )
                                }),
                        )
                        .children(branches)
                        .child(
                            framed()
                                .w_full()
                                .p(space::s4())
                                .gap(space::s3())
                                .child(field(
                                    "Title",
                                    ui::field(&self.title, cx).into_any_element(),
                                ))
                                .child(field(
                                    "Description",
                                    ui::text_area(&self.body, cx).into_any_element(),
                                )),
                        )
                        .children(self.writes.status())
                        .child(
                            h_flex()
                                .gap(space::s2())
                                .items_center()
                                .children(draft)
                                .child(
                                    // Say why the primary button is grey.
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_right()
                                        .text_size(text::xs())
                                        .text_color(color::text_tertiary())
                                        .when(empty && unpushed.is_none(), |hint| {
                                            hint.child("Add a title first")
                                        }),
                                )
                                .child(
                                    Button::new("compose-cancel")
                                        .label("Cancel")
                                        .small()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("compose-create")
                                        .label(create)
                                        .primary()
                                        .small()
                                        .disabled(empty || busy || unpushed.is_some())
                                        .loading(self.writes.doing(busy_words))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.create(window, cx);
                                        })),
                                ),
                        ),
                ),
            )
    }
}

/// A title from a branch name: `fix/trim-input` → `Fix trim input`.
fn title_from_branch(branch: &str) -> String {
    let words = branch
        .rsplit('/')
        .next()
        .unwrap_or(branch)
        .replace(['-', '_'], " ");
    let mut chars = words.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl TabPanel for ComposePanel {
    fn unsaved(&self, cx: &App) -> Option<SharedString> {
        let written = !self.title.read(cx).value().trim().is_empty()
            || !self.body.read(cx).value().trim().is_empty();
        written.then(|| "The title and description you've written will be lost.".into())
    }

    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        let icon = crate::tab::tab_icon(gpui_kit::assets::IconName::Plus);
        (self.tab_title(), icon.into_any_element())
    }
}
