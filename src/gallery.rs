//! The design-system gallery: the app's components, icons and tokens in one
//! full-width tab, to review. It opens as a tab in the main pane (never a
//! sidebar panel); the left nav shows an overview or one section at a time,
//! and each sample sits in its own named card.
//!
//! Every sample is the component the views use, so drift shows up here
//! first. Samples sit at the width they have in the app instead of
//! stretching to the section card. Clicking demo controls only changes the
//! demo; the agent sidebar and its chat run over sample threads
//! ([`ChatStore::sample`]) and a stand-in agent, and the GitHub views over a
//! made-up repo, so nothing real is started or sent.
//!
//! One file per group of sections:
//! - `controls`: buttons, inputs, tabs, icon buttons, chips.
//! - `chat`: the pieces of a conversation.
//! - `switching`: a chat moving to another agent.
//! - `worktrees`: a chat's folder, and the project's list of them.
//! - `motion`: glyphs and click feedback.
//! - `tab_states`: every state a chat's tab can be in.
//! - `agents`: the agent sidebar beside a chat.
//! - `github`: the GitHub sidebar beside its tabs.
//! - `diffs`: changed-file cards.
//! - `surfaces`: rows, cards, notes and dialogs.
//! - `foundations`: type, colors, spacing and icons.

use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, ScrollHandle, SharedString, Subscription, Window, div, px,
};

use crate::chat::store::ChatStore;
use crate::chat::ui::harness_picker::HarnessPicker;
use crate::tab::{TabActivated, TabPanel};
use crate::ui::{color, radius, size, space, text};

mod agents;
mod chat;
mod controls;
mod diffs;
mod foundations;
mod github;
mod motion;
mod surfaces;
mod switching;
mod tab_states;
mod worktrees;

use agents::Agents;
use diffs::Diffs;
use github::GitHub;
use motion::Motion;
use switching::Switching;

/// The gallery's sections, in nav order, each with a line saying what it
/// reviews. `Gallery::section` 0 is the overview; 1.. shows the one at that
/// index minus one.
const SECTIONS: [(Section, &str, &str); 19] = [
    (
        Section::Buttons,
        "Buttons",
        "Text buttons in the variants and sizes the app uses.",
    ),
    (
        Section::Controls,
        "Inputs & controls",
        "The text input, switch, slider and stepper, bound to demo state.",
    ),
    (
        Section::Tabs,
        "Tabs",
        "The editor tab strip, in a pane-sized frame; click to select, hover for the scrollbar.",
    ),
    (
        Section::IconButtons,
        "Icon buttons",
        "Inline icon buttons, a toggle and a tray.",
    ),
    (
        Section::Chips,
        "Chips & badges",
        "Chips, check states and git marks in every state.",
    ),
    (
        Section::Chat,
        "Chat",
        "Messages, notices, errors, the composer and the empty state.",
    ),
    (
        Section::Switching,
        "Switching agents",
        "A chat moving to another agent: a real one over a sample thread, then every state. Nothing is sent.",
    ),
    (
        Section::Worktrees,
        "Worktrees",
        "What a chat says about its folder, and the rows of the Worktrees tab.",
    ),
    (
        Section::Motion,
        "Motion",
        "Agent activity, thread states and click feedback, as the app plays them.",
    ),
    (
        Section::Agents,
        "Agent sidebar",
        "The real sidebar and chat over sample threads, with a stand-in agent. Send it a message to see a whole turn.",
    ),
    (
        Section::GitHub,
        "GitHub",
        "The real sidebar, pull request and CI run tabs over a made-up repo. Pick a row to open it; nothing is sent.",
    ),
    (
        Section::Diffs,
        "Diff cards",
        "The changed-file cards of History and pull requests, on sample files.",
    ),
    (
        Section::Rows,
        "Rows & lists",
        "List rows with a picked selection, and two-line rows, at sidebar width.",
    ),
    (
        Section::Surfaces,
        "Surfaces",
        "The glass card and the notes.",
    ),
    (
        Section::Typography,
        "Typography",
        "Text sizes and colors, each labeled with its token.",
    ),
    (
        Section::Colors,
        "Colors",
        "The main color tokens, live from the active theme.",
    ),
    (
        Section::Spacing,
        "Spacing & radius",
        "The spacing scale and the corner radii.",
    ),
    (
        Section::Icons,
        "Icons",
        "The bundled icons at their file names.",
    ),
    (
        Section::Dialogs,
        "Dialogs",
        "Real prompt, confirm and alert dialogs, plus frame previews.",
    ),
];

#[derive(Clone, Copy)]
enum Section {
    Buttons,
    Controls,
    Tabs,
    IconButtons,
    Chips,
    Chat,
    Switching,
    Worktrees,
    Motion,
    Agents,
    GitHub,
    Diffs,
    Rows,
    Surfaces,
    Typography,
    Colors,
    Spacing,
    Icons,
    Dialogs,
}

/// The design-system tab's content. It is a dock panel (one tab, like
/// History) so it has the main pane's full width; an entity so the pieces
/// that show state (toggles, a choice, a selection, typed text) keep it
/// while the tab shows.
pub struct Gallery {
    focus: FocusHandle,
    /// A demo toggle that is on.
    on: bool,
    /// Which segment of the demo choice is picked.
    segment: usize,
    /// Which demo row is picked.
    row: usize,
    /// Which demo editor tab is picked, and where its strip is scrolled.
    tab: usize,
    tab_scroll: ScrollHandle,
    /// Which section the nav shows: 0 for the overview.
    section: usize,
    /// Where the page on show is scrolled.
    scroll: ScrollHandle,
    /// The demo text input's state.
    name_input: Entity<InputState>,
    /// The demo chat composer's input and model picker, over the
    /// workspace's real chat store, so the sample shows the real catalogs
    /// loading and the real models.
    chat_input: Entity<TextareaState>,
    chat_picker: Entity<HarnessPicker>,
    /// The sample composer's pick of a folder.
    in_worktree: bool,
    /// The demo error and limit cards that show their details.
    details: [bool; 2],
    /// The demo slider's state, and its last value for the label.
    slider: Entity<SliderState>,
    slider_value: f32,
    /// The demo stepper's value.
    steps: u8,
    /// The sample switch, made when its section is first looked at.
    switching: Option<Entity<Switching>>,
    motion: Entity<Motion>,
    diffs: Entity<Diffs>,
    /// The sample threads, made when their section is first looked at.
    agents: Option<Entity<Agents>>,
    /// The made-up repo, made when its section is first looked at.
    github: Option<Entity<GitHub>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for Gallery {}
impl EventEmitter<TabActivated> for Gallery {}

impl Focusable for Gallery {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for Gallery {
    /// Saved in layouts like History: never change it.
    fn panel_name(&self) -> &'static str {
        "design-system"
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState::new(self.panel_name())
    }
}

impl TabPanel for Gallery {
    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        (
            "Design System".into(),
            crate::tab::tab_icon(gpui_kit::assets::IconName::Palette).into_any_element(),
        )
    }
}

impl Gallery {
    /// `store` is the workspace's real chat store: the composer sample's
    /// model picker reads the real catalogs (loading included) from it,
    /// bound to the project's first conversation when there is one.
    pub fn new(store: Entity<ChatStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Type here — this is a live input")
                .default_value("gallery.rs")
        });
        let slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .step(1.)
                .default_value(40.)
        });
        let slider_changed =
            cx.subscribe_in(&slider, window, |this, _, event: &SliderEvent, _, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                this.slider_value = value.start();
                cx.notify();
            });
        let focus_in = cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated));
        let chat_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder("Ask anything…")
        });
        let chat_changed = cx.subscribe_in(
            &chat_input,
            window,
            |_, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change | InputEvent::Focus | InputEvent::Blur => cx.notify(),
                _ => {}
            },
        );
        let demo_conversation = store
            .read(cx)
            .conversations()
            .first()
            .map(|row| row.record.id.clone())
            .unwrap_or_else(|| "gallery-demo".to_owned());
        let chat_picker = cx.new(|cx| {
            HarnessPicker::new(
                store,
                demo_conversation,
                None,
                Some(chat_input.clone()),
                window,
                cx,
            )
        });
        Self {
            focus,
            on: true,
            segment: 1,
            row: 1,
            tab: 0,
            tab_scroll: ScrollHandle::new(),
            section: 0,
            scroll: ScrollHandle::new(),
            name_input,
            chat_input,
            chat_picker,
            in_worktree: false,
            details: [false; 2],
            slider,
            slider_value: 40.,
            steps: 3,
            switching: None,
            motion: cx.new(|_| Motion::default()),
            diffs: cx.new(Diffs::new),
            agents: None,
            github: None,
            _subscriptions: vec![slider_changed, focus_in, chat_changed],
        }
    }

    /// The section nav: the overview, then every section, one row each.
    fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = std::iter::once("About").chain(SECTIONS.iter().map(|(_, title, _)| *title));
        v_flex()
            .id("gallery-nav-list")
            .w(px(200.))
            .h_full()
            .flex_shrink_0()
            .overflow_y_scroll()
            .bg(color::sunken())
            .border_r_1()
            .border_color(color::separator())
            .p(space::s3())
            .gap(space::s1())
            .children(labels.enumerate().map(|(ix, label)| {
                h_flex()
                    .id(("gallery-nav", ix))
                    .h(size::settings_nav_item())
                    .flex_shrink_0()
                    .px(space::s3())
                    .items_center()
                    .whitespace_nowrap()
                    .rounded(radius::MD)
                    .text_size(text::base())
                    .cursor_pointer()
                    .active(|item| item.bg(color::pressed()))
                    .map(|item| {
                        if self.section == ix {
                            item.bg(color::selected()).text_color(color::text())
                        } else {
                            item.text_color(color::text_secondary())
                                .hover(|item| item.bg(color::hover()).text_color(color::text()))
                        }
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.show(ix, cx)))
                    .child(div().min_w_0().truncate().child(label))
            }))
    }

    /// Turns to a section, from its top.
    fn show(&mut self, section: usize, cx: &mut Context<Self>) {
        self.section = section;
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    /// The section on show under its title, or the overview.
    fn page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(&(section, title, about)) =
            self.section.checked_sub(1).and_then(|ix| SECTIONS.get(ix))
        else {
            return self.overview(cx);
        };
        let content = self.section(section, window, cx);
        v_flex()
            .gap(space::s6())
            .child(heading(title, about))
            .child(content)
    }

    /// What the design system holds, and what each section reviews. A card
    /// opens its section.
    fn overview(&self, cx: &mut Context<Self>) -> Div {
        v_flex()
            .gap(space::s6())
            .child(heading(
                "About the design system",
                "openAE's components, tokens and dialogs, the same ones the app's views use, \
                 live in one place. Demo controls only change the demo; dialogs open for real.",
            ))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_stretch()
                    .gap(space::s3())
                    .children(SECTIONS.iter().enumerate().map(|(ix, (_, title, about))| {
                        v_flex()
                            .id(("gallery-overview", ix))
                            .w(px(256.))
                            .flex_grow(1.)
                            .p(space::s4())
                            .gap(space::s2())
                            .rounded(radius::LG)
                            .border_1()
                            .border_color(color::separator())
                            .bg(color::group())
                            .cursor_pointer()
                            .hover(|card| card.bg(color::hover()))
                            .active(|card| card.bg(color::pressed()))
                            .on_click(cx.listener(move |this, _, _, cx| this.show(ix + 1, cx)))
                            .child(
                                div()
                                    .text_size(text::base())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color::text())
                                    .child(*title),
                            )
                            .child(
                                div()
                                    .text_size(text::sm())
                                    .text_color(color::text_secondary())
                                    .child(*about),
                            )
                    })),
            )
    }

    fn section(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match section {
            Section::Buttons => self.buttons().into_any_element(),
            Section::Controls => self.controls(cx).into_any_element(),
            Section::Tabs => self.tabs(window, cx).into_any_element(),
            Section::IconButtons => self.icon_buttons(cx).into_any_element(),
            Section::Chips => self.chips().into_any_element(),
            Section::Chat => self.chat(window, cx).into_any_element(),
            Section::Switching => self
                .switching
                .get_or_insert_with(|| cx.new(|cx| Switching::new(window, cx)))
                .clone()
                .into_any_element(),
            Section::Worktrees => worktrees::samples().into_any_element(),
            Section::Motion => self.motion.clone().into_any_element(),
            Section::Agents => self
                .agents
                .get_or_insert_with(|| cx.new(|cx| Agents::new(window, cx)))
                .clone()
                .into_any_element(),
            Section::GitHub => self
                .github
                .get_or_insert_with(|| cx.new(|cx| GitHub::new(window, cx)))
                .clone()
                .into_any_element(),
            Section::Diffs => self.diffs.clone().into_any_element(),
            Section::Rows => self.rows(cx).into_any_element(),
            Section::Surfaces => self.surfaces().into_any_element(),
            Section::Typography => self.typography().into_any_element(),
            Section::Colors => self.colors().into_any_element(),
            Section::Spacing => self.spacing().into_any_element(),
            Section::Icons => self.icons().into_any_element(),
            Section::Dialogs => self.dialogs(cx).into_any_element(),
        }
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page(window, cx);
        h_flex()
            .size_full()
            .min_h_0()
            .track_focus(&self.focus)
            .child(self.nav(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div()
                            .id("gallery-scroll")
                            .size_full()
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(1024.))
                                    .mx_auto()
                                    .px(space::s8())
                                    .py(space::s6())
                                    .child(page),
                            ),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
    }
}

/// The preview's buttons do nothing: they are exhibits, not actions.
fn noop(_: &ClickEvent, _: &mut Window, _: &mut App) {}

/// A page's title and the line saying what it reviews.
fn heading(title: &'static str, about: &'static str) -> Div {
    v_flex()
        .gap(space::s1())
        .child(
            div()
                .text_size(text::lg())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(title),
        )
        .child(
            div()
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .child(about),
        )
}

/// One exhibit: a card with its name on top and its samples below, with room
/// around them.
fn exhibit(label: &'static str, content: impl IntoElement) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .rounded(radius::LG)
        .border_1()
        .border_color(color::separator())
        .bg(color::group())
        .child(
            div()
                .px(space::s4())
                .py(space::s2())
                .border_b_1()
                .border_color(color::separator())
                .text_size(text::sm())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text_secondary())
                .child(label),
        )
        .child(div().w_full().min_w_0().p(space::s6()).child(content))
}

/// Exhibits side by side where there is room, else one under the other.
fn columns(exhibits: Vec<Div>) -> Div {
    h_flex()
        .w_full()
        .flex_wrap()
        .items_stretch()
        .gap(space::s4())
        .children(
            exhibits
                .into_iter()
                .map(|exhibit| v_flex().flex_1().min_w(px(320.)).child(exhibit.flex_1())),
        )
}

/// A small label over part of an exhibit, in the settings pages' style.
fn group_label(label: &'static str) -> Div {
    div()
        .text_size(text::xs())
        .font_weight(FontWeight::MEDIUM)
        .text_color(color::text_tertiary())
        .child(label.to_uppercase())
}
