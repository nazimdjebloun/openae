//! The agent setup popup, opened from the composer's model pill.
//!
//! A compact, searchable list: a narrow rail of provider marks on the left,
//! the search field and model rows in the middle, and a reasoning-effort
//! rail on the right. Picking a provider or model only *stages* the choice; the
//! actual handoff or model switch runs when the next message is sent, so a
//! misclick can be reverted by picking the current provider/model again or
//! with the Undo action on the staged banner.
//!
//! The popup opens just above the pill that triggered it, fading and rising
//! into place.
//!
//! The popup ([`PickerBody`]) and the pill know nothing of the chat: Settings
//! picks the default model with the same two.

use std::rc::Rc;

use agent::events::ModelRef;
use gpui_kit::Focusable;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Selectable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, Animation, AnimationExt, AnyElement, App, Context, Div, Entity, FocusHandle,
    FontWeight, Hsla, IntoElement, Render, RenderOnce, Role, SharedString, Stateful,
    StyleRefinement, Subscription, WeakEntity, Window, div, ease_out_quint, px,
};

use crate::chat::store::{ChatStore, EffortChoice, HarnessKind, ModelsRead};
use crate::chat::ui::PICKER_WIDTH;
use crate::chat::ui::brand::{Harness, display_model_name};
use crate::chat::ui::composer;
use crate::ui::Button;
use crate::ui::components::InteractionExt as _;
use crate::ui::glyph::quick;
use crate::ui::tight;
use crate::ui::tokens;
use crate::ui::tokens::{color, motion, radius, size, space, text};

/// The harness/model picker, bound to the chat store and one session.
pub struct HarnessPicker {
    open: bool,
    /// It opened because a message can't go out without a model: picking one
    /// is all there is to do here.
    to_send: bool,
    store: Entity<ChatStore>,
    conversation_id: String,
    search: Entity<InputState>,
    query: String,
    focus: FocusHandle,
    /// Where focus goes when the popup closes: the composer's input.
    return_focus: Option<FocusHandle>,
    /// The composer's input, read only for its grown height: the popup
    /// clears the whole composer card instead of covering the input.
    composer_input: Option<Entity<TextareaState>>,
    _search_sub: Subscription,
}

impl HarnessPicker {
    pub fn new(
        store: Entity<ChatStore>,
        conversation_id: String,
        return_focus: Option<FocusHandle>,
        composer_input: Option<Entity<TextareaState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models..."));
        let search_sub = cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = this.search.read(cx).value().to_string();
                cx.notify();
            }
        });
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            open: false,
            to_send: false,
            store,
            conversation_id,
            search,
            query: String::new(),
            focus: cx.focus_handle(),
            return_focus,
            composer_input,
            _search_sub: search_sub,
        }
    }

    /// The provider this conversation is currently running on.
    fn active_harness(&self, cx: &App) -> Harness {
        match self
            .store
            .read(cx)
            .harness_of_conversation(&self.conversation_id)
        {
            HarnessKind::Claude => Harness::Claude,
            HarnessKind::OpenCode => Harness::OpenCode,
            HarnessKind::Codex => Harness::Codex,
        }
    }

    /// The provider whose models the picker shows: a staged provider when one
    /// is pending, otherwise the active provider.
    fn effective_harness(&self, cx: &App) -> Harness {
        self.store
            .read(cx)
            .staged_provider(&self.conversation_id)
            .map_or_else(|| self.active_harness(cx), Harness::from)
    }

    /// The models the effective provider offers right now, with disabled
    /// models hidden and pinned models first.
    fn models(&self, cx: &App) -> Vec<ModelRef> {
        let store = self.store.read(cx);
        let kind = harness_kind(self.effective_harness(cx));
        store.models_for(kind)
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.query.clear();
            self.search
                .update(cx, |input, cx| input.set_value("", window, cx));
            let search_focus = self.search.read(cx).focus_handle(cx);
            window.focus(&search_focus, cx);
            // Fetch the provider's current models each time the picker
            // opens, so the list matches what the CLI offers right now.
            let kind = harness_kind(self.effective_harness(cx));
            let conversation_id = self.conversation_id.clone();
            self.store.update(cx, |store, cx| {
                // With none picked, one that was switched off is no place to
                // start looking.
                let other = HarnessKind::ALL
                    .into_iter()
                    .find(|kind| store.provider_enabled(*kind));
                match other {
                    Some(other)
                        if !store.provider_enabled(kind) && store.needs_model(&conversation_id) =>
                    {
                        store.stage_provider(&conversation_id, other, cx);
                        store.refresh_catalog(other, cx);
                    }
                    _ => store.refresh_catalog(kind, cx),
                }
            });
        } else {
            self.to_send = false;
            if let Some(focus) = self.return_focus.clone() {
                window.focus(&focus, cx);
            }
        }
        cx.notify();
    }

    /// Opens for a message that waits for a model. It closes once one is
    /// picked, and Enter sends the message.
    pub(crate) fn open_to_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.to_send = true;
        self.set_open(true, window, cx);
    }

    /// What stands in for an empty list, and whether to offer another try.
    fn nothing_listed(&self, kind: HarnessKind, cx: &App) -> (SharedString, bool) {
        if !self.query.trim().is_empty() {
            return ("No models match your search.".into(), false);
        }
        let store = self.store.read(cx);
        match store.models_read(kind) {
            ModelsRead::Reading => (format!("Reading {}'s models…", kind.label()).into(), false),
            ModelsRead::Failed => {
                let raw = store.provider_error(kind);
                let missing = raw.as_deref().is_some_and(|error| {
                    let error = error.to_ascii_lowercase();
                    error.contains("not found")
                        || error.contains("not installed")
                        || error.contains("could not run")
                });
                if missing {
                    return (
                        format!(
                            "{} isn't installed on this computer, so its models can't be read.",
                            kind.label()
                        )
                        .into(),
                        true,
                    );
                }
                let why = raw
                    .as_ref()
                    .map(|error| agent::events::classify_error(error, None))
                    .map(|category| crate::chat::ui::transcript::error_copy(category).0);
                let words = format!("{}'s models couldn't be read.", kind.label());
                let words = match why {
                    Some(why) => format!("{words} {why}."),
                    None => words,
                };
                (words.into(), true)
            }
            ModelsRead::Done => ("No models offered.".into(), true),
        }
    }

    fn pick_harness(&mut self, harness: Harness, window: &mut Window, cx: &mut Context<Self>) {
        let kind = harness_kind(harness);
        self.query.clear();
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        let conversation_id = self.conversation_id.clone();
        self.store.update(cx, |store, cx| {
            store.stage_provider(&conversation_id, kind, cx);
            store.refresh_catalog(kind, cx);
        });
        cx.notify();
    }

    fn pick_model(&mut self, model: ModelRef, window: &mut Window, cx: &mut Context<Self>) {
        let conversation_id = self.conversation_id.clone();
        self.store.update(cx, |store, cx| {
            store.stage_model(&conversation_id, model, cx);
        });
        if self.to_send {
            self.set_open(false, window, cx);
        }
        cx.notify();
    }

    fn pick_effort(&mut self, level: Option<String>, cx: &mut Context<Self>) {
        let conversation_id = self.conversation_id.clone();
        self.store.update(cx, |store, cx| {
            store.set_effort(&conversation_id, level, cx);
        });
        cx.notify();
    }
}

impl Render for HarnessPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let focus = self.focus.clone();
        let open = self.open;
        let active_harness = self.active_harness(cx);
        let harness = self.effective_harness(cx);
        let (staged_provider, has_staged, efforts, next_model, needs_model) = {
            let store = self.store.read(cx);
            (
                store.staged_provider(&self.conversation_id),
                store.pending_switch(&self.conversation_id).is_some(),
                store.effort_choice(&self.conversation_id),
                store.next_model(&self.conversation_id),
                store.needs_model(&self.conversation_id),
            )
        };
        let available: Vec<Harness> = {
            let store = self.store.read(cx);
            let active_kind = harness_kind(active_harness);
            let staged_kind = staged_provider;
            Harness::ALL
                .into_iter()
                .filter(|candidate| {
                    let kind = harness_kind(*candidate);
                    kind == active_kind || Some(kind) == staged_kind || store.provider_enabled(kind)
                })
                .collect()
        };
        let query = self.query.trim().to_lowercase();
        let models: Vec<ModelRef> = self
            .models(cx)
            .into_iter()
            .filter(|model| model_matches_query(model, &query))
            .collect();
        let selected = next_model
            .as_ref()
            .and_then(|next| models.iter().position(|model| same_model(model, next)));
        // A model saved in settings has only its id; the list has its name.
        let mut model_name = next_model
            .as_ref()
            .map(|next| {
                let listed = selected.map_or(next, |at| &models[at]);
                let named = [&next.name, &listed.name, &next.model_id];
                let name = named.into_iter().find(|name| !name.trim().is_empty());
                name.map_or_else(String::new, |name| display_model_name(name))
            })
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                if needs_model {
                    "Pick a model".to_owned()
                } else {
                    "Model".to_owned()
                }
            });
        if let Some(effort) = efforts
            .as_ref()
            .and_then(|efforts| efforts.current.as_ref())
        {
            model_name = format!("{model_name} · {}", effort_label(effort));
        }
        let model_name: SharedString = model_name.into();
        let search = self.search.clone();
        let picker_offset = composer::popup_offset(self.composer_input.as_ref(), cx);

        Popover::new("harness-picker")
            // Centered on the composer (see the trigger slot below) and
            // clamped inside the window, so the popup rises from the
            // middle of the input without running off the right edge.
            .anchor(Anchor::BottomCenter)
            // The trigger slot takes the composer's middle (see the
            // toolbar in `composer::composer`, where the picker is the
            // flexible item), with the pill justified to its end: the
            // centered anchor then lands on the slot's center — the
            // composer input's center — not on the pill.
            .trigger_style(
                StyleRefinement::default()
                    .flex_1()
                    .w_full()
                    .flex()
                    .justify_end()
                    .items_center(),
            )
            .offset(picker_offset)
            .p_0()
            .rounded(radius::XL)
            .open(open)
            .track_focus(&focus)
            .on_open_change({
                let this = this.clone();
                move |open, window, cx| {
                    this.update(cx, |picker, cx| picker.set_open(*open, window, cx))
                        .ok();
                }
            })
            .trigger(HarnessPill {
                open,
                harness: (!needs_model).then_some(harness),
                model: model_name,
                note: None,
                field: false,
            })
            .content({
                let kind = harness_kind(harness);
                let (empty, again) = self.nothing_listed(kind, cx);
                let retry = again.then(|| {
                    let store = self.store.clone();
                    Rc::new(move |_: &mut Window, cx: &mut App| {
                        store.update(cx, |store, cx| store.refresh_catalog(kind, cx));
                    }) as OnRetry
                });
                let body = PickerBody {
                    search,
                    available,
                    harness,
                    models,
                    selected,
                    staged: has_staged,
                    empty,
                    retry,
                    efforts,
                    picked: next_model.is_some(),
                    picks: Picks::to(
                        this,
                        Self::pick_harness,
                        Self::pick_model,
                        |picker, level, _, cx| picker.pick_effort(level, cx),
                    ),
                };
                move |_, _, _| content(body.clone())
            })
    }
}

/// The catalog/provider kind behind a picker harness.
pub(crate) fn harness_kind(harness: Harness) -> HarnessKind {
    match harness {
        Harness::Claude => HarnessKind::Claude,
        Harness::OpenCode => HarnessKind::OpenCode,
        Harness::Codex => HarnessKind::Codex,
    }
}

fn same_model(a: &ModelRef, b: &ModelRef) -> bool {
    a.provider_id == b.provider_id && a.model_id == b.model_id
}

pub(crate) fn model_matches_query(model: &ModelRef, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let display = display_model_name(&model.name).to_lowercase();
    display.contains(query)
        || model.name.to_lowercase().contains(query)
        || model.model_id.to_lowercase().contains(query)
        || provider_label(&model.provider_id)
            .to_lowercase()
            .contains(query)
}

/// A readable provider label for a model's subtitle.
fn provider_label(provider_id: &str) -> String {
    match provider_id {
        "anthropic" => "Anthropic".to_owned(),
        "openai" => "OpenAI".to_owned(),
        "opencode" => "OpenCode".to_owned(),
        "" => String::new(),
        other => other.to_owned(),
    }
}

/// A provider's effort level in words.
pub(crate) fn effort_label(level: &str) -> String {
    match level {
        "xhigh" => "Extra high".to_owned(),
        level => {
            let mut chars = level.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

type OnPick<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;
pub(crate) type OnRetry = Rc<dyn Fn(&mut Window, &mut App)>;

/// What runs when something in the popup is picked.
#[derive(Clone)]
pub(crate) struct Picks {
    harness: OnPick<Harness>,
    model: OnPick<ModelRef>,
    effort: OnPick<Option<String>>,
}

impl Picks {
    /// Hands every pick to `owner`.
    pub(crate) fn to<V: 'static>(
        owner: WeakEntity<V>,
        harness: impl Fn(&mut V, Harness, &mut Window, &mut Context<V>) + 'static,
        model: impl Fn(&mut V, ModelRef, &mut Window, &mut Context<V>) + 'static,
        effort: impl Fn(&mut V, Option<String>, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        fn hand<V: 'static, T: 'static>(
            owner: WeakEntity<V>,
            pick: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
        ) -> OnPick<T> {
            Rc::new(move |picked, window, cx| {
                owner
                    .update(cx, |owner, cx| pick(owner, picked, window, cx))
                    .ok();
            })
        }
        Self {
            harness: hand(owner.clone(), harness),
            model: hand(owner.clone(), model),
            effort: hand(owner, effort),
        }
    }
}

/// What the popup shows.
#[derive(Clone)]
pub(crate) struct PickerBody {
    pub(crate) search: Entity<InputState>,
    /// The providers in the rail, and the one whose models are listed.
    pub(crate) available: Vec<Harness>,
    pub(crate) harness: Harness,
    pub(crate) models: Vec<ModelRef>,
    pub(crate) selected: Option<usize>,
    /// The choice waits for the next message.
    pub(crate) staged: bool,
    /// Said in place of an empty list.
    pub(crate) empty: SharedString,
    /// Reads the models again, offered under that.
    pub(crate) retry: Option<OnRetry>,
    /// The levels to pick from, when the model in use has any.
    pub(crate) efforts: Option<EffortChoice>,
    /// Whether it is known which model is in use.
    pub(crate) picked: bool,
    pub(crate) picks: Picks,
}

/// The popup's body: the provider rail on the left, the search field and
/// model rows in the middle, and the effort rail on the right.
pub(crate) fn content(body: PickerBody) -> AnyElement {
    let PickerBody {
        search,
        available,
        harness,
        models,
        selected,
        staged,
        empty,
        retry,
        efforts,
        picked,
        picks,
    } = body;
    h_flex()
        .w(PICKER_WIDTH)
        .h(tokens::chat::PICKER_HEIGHT)
        .items_stretch()
        .overflow_hidden()
        .child(provider_rail(&picks, &available, harness))
        .child(column_line())
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(search_header(search))
                // Keyed by provider: switching the rail tile restarts this
                // fade-and-rise, so the new provider's models arrive with
                // motion instead of swapping in place. Typing in the
                // search keeps the same key and does not replay it.
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(model_list(&picks, &models, selected, staged, empty, retry))
                        .with_animation(
                            SharedString::from(format!("harness-models-{}", harness.name())),
                            Animation::new(motion::menu()).with_easing(ease_out_quint()),
                            |list, delta| list.opacity(delta).top(motion::SETTLE * (1. - delta)),
                        ),
                ),
        )
        // Always there: a column that comes and goes with the model moves
        // the list under the pointer.
        .child(column_line())
        .child(effort_rail(&picks, efforts.as_ref(), picked))
        .with_animation(
            "harness-picker-enter",
            Animation::new(motion::menu()).with_easing(ease_out_quint()),
            |content, delta| content.opacity(delta).top(motion::RISE * (1. - delta)),
        )
        .into_any_element()
}

/// The line between two columns of the popup.
fn column_line() -> Div {
    div()
        .flex_shrink_0()
        .w(size::hairline())
        .self_stretch()
        .bg(color::separator())
}

/// The search field at the top of the model list.
fn search_header(search: Entity<InputState>) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .px(space::s2())
        .py(space::s1())
        .border_b_1()
        .border_color(color::separator())
        .child(
            Input::new(&search)
                .small()
                .w_full()
                .min_w_0()
                .appearance(false)
                .bordered(false)
                .cleanable(true)
                .prefix(
                    Icon::new(IconName::Search)
                        .size(size::icon_md())
                        .text_color(color::text_tertiary()),
                ),
        )
}

/// One provider's tile in the rail, and the space between two.
const TILE: f32 = 32.;
const TILE_GAP: f32 = 4.;

/// The left column: one provider mark per available harness, over a fill
/// that slides to the effective one.
fn provider_rail(
    picks: &Picks,
    available: &[Harness],
    current: Harness,
) -> impl IntoElement + use<> {
    let at = available
        .iter()
        .position(|harness| *harness == current)
        .unwrap_or(0);
    div()
        .w(px(TILE + 12.))
        .flex_shrink_0()
        .h_full()
        .p(tight::LG)
        .child(
            v_flex()
                .relative()
                .gap(px(TILE_GAP))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .size(px(TILE))
                        .rounded(radius::MD)
                        .bg(color::selected())
                        .with_spring(
                            "harness-fill",
                            quick(at as f32 * (TILE + TILE_GAP)).with_epsilon(0.05),
                            |fill, top| fill.top(px(top)),
                        ),
                )
                .children(available.iter().copied().map(|harness| {
                    harness_tile(picks.harness.clone(), harness, harness == current)
                })),
        )
}

/// One provider mark in the rail. Its name is the tooltip.
fn harness_tile(pick: OnPick<Harness>, harness: Harness, selected: bool) -> Stateful<Div> {
    div()
        .id(("harness-tile", harness as usize))
        .role(Role::Button)
        .aria_label(harness.name())
        .aria_selected(selected)
        .size(px(TILE))
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::MD)
        .when(!selected, |tile| tile.hover_row())
        .cursor_pointer()
        .tooltip(move |window, cx| {
            Tooltip::new(format!("{} · {}", harness.name(), harness.maker())).build(window, cx)
        })
        .on_click(move |_, window, cx| pick(harness, window, cx))
        .child(harness.logo(tokens::chat::PICKER_LOGO))
}

/// The right column: the levels this model offers, under its own default,
/// mirroring the provider rail on the left. Without any it says why.
fn effort_rail(picks: &Picks, efforts: Option<&EffortChoice>, picked: bool) -> Stateful<Div> {
    let current = efforts.and_then(|efforts| efforts.current.clone());
    let levels = efforts
        .map(|efforts| std::iter::once(None).chain(efforts.levels.iter().cloned().map(Some)));
    let nothing = efforts.is_none().then(|| {
        div()
            .px(space::s2())
            .text_size(text::xs())
            .text_color(color::text_tertiary())
            .child(if picked {
                "Not offered for this model"
            } else {
                "Pick a model first"
            })
    });
    v_flex()
        .id("harness-efforts")
        .w(tokens::chat::EFFORTS_WIDTH)
        .flex_shrink_0()
        .h_full()
        .overflow_y_scroll()
        .p(tight::LG)
        .gap(tight::HAIR)
        .child(
            div()
                .px(space::s2())
                .py(space::s1())
                .text_size(text::xs())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text_tertiary())
                .child("Effort"),
        )
        .children(nothing)
        .children(levels.into_iter().flatten().enumerate().map(|(ix, level)| {
            let label = level
                .as_deref()
                .map_or_else(|| "Default".to_owned(), effort_label);
            let pick = picks.effort.clone();
            let selected = current == level;
            h_flex()
                .id(("harness-effort", ix))
                .role(Role::Button)
                .aria_label(format!("Reasoning effort {label}"))
                .aria_selected(selected)
                .flex_shrink_0()
                .h(tokens::chat::EFFORT_ROW)
                .px(space::s2())
                .items_center()
                .rounded(radius::MD)
                .text_size(text::sm())
                .cursor_pointer()
                .when(selected, |row| {
                    row.bg(color::selected()).text_color(color::text())
                })
                .when(!selected, |row| {
                    row.text_color(color::text_secondary()).hover_row()
                })
                .on_click(move |_, window, cx| pick(level.clone(), window, cx))
                .child(label)
        }))
}

/// The filtered model rows, scrolled vertically when the catalog is long.
fn model_list(
    picks: &Picks,
    models: &[ModelRef],
    selected: Option<usize>,
    staged: bool,
    empty: SharedString,
    retry: Option<OnRetry>,
) -> AnyElement {
    let list = v_flex()
        .id("harness-model-list")
        .flex_1()
        .min_h_0()
        .w_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .pl(tight::LG)
        // The scrollbar's lane stays clear of the rows: the thumb
        // paints inside this right inset, never over a row's card.
        .pr(size::scrollbar_lane())
        // Top padding keeps the first row's hover fill clear of the
        // search header's separator.
        .py(tight::LG)
        .gap(tight::HAIR);
    if models.is_empty() {
        return list
            .child(
                div()
                    .px(space::s2())
                    .py(space::s3())
                    .text_size(text::sm())
                    .text_color(color::text_tertiary())
                    .child(empty),
            )
            .children(retry.map(|retry| {
                h_flex().px(space::s2()).child(
                    Button::new("harness-models-retry")
                        .label("Try again")
                        .small()
                        .secondary()
                        .on_click(move |_, window, cx| retry(window, cx)),
                )
            }))
            .into_any_element();
    }
    list.children(models.iter().enumerate().map(|(index, model)| {
        model_row(
            picks.model.clone(),
            index,
            model,
            selected == Some(index),
            staged,
        )
    }))
    .into_any_element()
}

/// One model row: clear provider mark, the model's own name (without a
/// provider prefix), its provider as a quiet subtitle, and a check when it is
/// the active or staged choice.
fn model_row(
    pick: OnPick<ModelRef>,
    index: usize,
    model: &ModelRef,
    selected: bool,
    staged: bool,
) -> Stateful<Div> {
    let model_for_click = model.clone();
    let raw_name = if model.name.trim().is_empty() {
        model.model_id.as_str()
    } else {
        model.name.as_str()
    };
    let display_name = display_model_name(raw_name);
    let subtitle = provider_label(&model.provider_id);
    h_flex()
        .id(("model-row", index))
        .role(Role::Button)
        .aria_label(display_name.clone())
        .aria_selected(selected)
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .h(size::control())
        .px(space::s2())
        .gap(space::s2())
        .items_center()
        .whitespace_nowrap()
        .rounded(radius::MD)
        .cursor_pointer()
        .when(selected, |row| row.bg(color::selected()))
        .when(!selected, |row| row.hover_row())
        .on_click(move |_, window, cx| pick(model_for_click.clone(), window, cx))
        // No per-row provider logo: the rail already chose the provider and
        // each row's subtitle names it; at 20 px the marks read as boxes.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::sm())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(display_name),
        )
        .when(!subtitle.is_empty(), |row| {
            row.child(
                div()
                    .max_w(tokens::chat::MODEL_NOTE)
                    .flex_shrink_0()
                    .truncate()
                    .text_size(text::xs())
                    .text_color(color::text_secondary())
                    .child(subtitle),
            )
        })
        // The check's slot is always there, so names and subtitles align.
        .child(
            div()
                .w(size::icon())
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |slot| {
                    slot.child(Icon::new(IconName::Check).size(size::icon_md()).text_color(
                        if staged {
                            color::accent()
                        } else {
                            color::text_secondary()
                        },
                    ))
                }),
        )
}

/// The composer's model pill: the harness mark, the model and a caret. It is
/// the popover's trigger, so it also carries the popup's open state.
#[derive(IntoElement)]
pub(crate) struct HarnessPill {
    pub(crate) open: bool,
    /// None while nothing is picked.
    pub(crate) harness: Option<Harness>,
    pub(crate) model: SharedString,
    /// What is the matter with it, said after its name.
    pub(crate) note: Option<SharedString>,
    /// Fills its room and wears an edge, as a setting's field.
    pub(crate) field: bool,
}

impl Selectable for HarnessPill {
    fn selected(self, _: bool) -> Self {
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }

    fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

impl RenderOnce for HarnessPill {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let field = self.field;
        h_flex()
            .flex_shrink(1.)
            .min_w_0()
            .map(|pill| {
                if field {
                    pill.w_full().border_1().border_color(color::border())
                } else {
                    pill.max_w(tokens::chat::MODEL_PILL)
                }
            })
            .justify_between()
            .gap(space::s1())
            .h(size::chat_action())
            .pl(space::s2())
            .pr(space::s1())
            .rounded(radius::LG)
            // No resting fill (a staged choice no longer washes the pill);
            // the fill appears on hover below, or while the popup is open.
            .bg(if self.open {
                Hsla::from(color::accent()).opacity(0.12)
            } else {
                Hsla::from(if field {
                    color::raised()
                } else {
                    color::transparent()
                })
            })
            .when(!self.open, |pill| {
                pill.hover(|pill| pill.bg(color::hover()))
            })
            .cursor_pointer()
            .child(
                h_flex()
                    .min_w_0()
                    .gap(space::s1())
                    .items_center()
                    .children(self.harness.map(|harness| harness.logo(size::icon())))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(text::sm())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text_secondary())
                            .child(self.model),
                    )
                    .children(self.note.map(|note| {
                        div()
                            .flex_shrink_0()
                            .text_size(text::xs())
                            .text_color(color::warning())
                            .child(note)
                    })),
            )
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(size::chat_icon_xs())
                    .flex_shrink_0()
                    .text_color(color::text_tertiary()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[gpui_kit::test]
    fn picker_opens_and_closes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::ui::theme::install(cx);
        });
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let built = Rc::new(RefCell::new(None));
        let built_in_window = built.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let picker =
                cx.new(|cx| HarnessPicker::new(store, "test".to_owned(), None, None, window, cx));
            *built_in_window.borrow_mut() = Some(picker.clone());
            gpui_kit::component::Root::new(picker, window, cx)
        });
        let picker = built.borrow_mut().take().expect("window built");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        // Opening renders the searchable popup body and provider rail.
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| {
                picker.set_open(true, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| {
                picker.set_open(false, window, cx);
            });
        });
    }

    #[test]
    fn model_names_drop_the_opencode_prefix() {
        assert_eq!(display_model_name("OpenCode Big Pickle"), "Big Pickle");
        assert_eq!(display_model_name("opencode/DeepSeek V4"), "DeepSeek V4");
        assert_eq!(display_model_name("Claude Sonnet"), "Claude Sonnet");
        assert_eq!(display_model_name("OpenCode"), "OpenCode");
    }
}
