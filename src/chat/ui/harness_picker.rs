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

use std::cell::RefCell;
use std::rc::Rc;

use agent::events::ModelRef;
use gpui_kit::Focusable;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::scroll::{ScrollableMask, Scrollbar, ScrollbarMode};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Selectable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, Animation, AnimationExt, AnyElement, App, Context, Div, Entity, FocusHandle,
    FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, Render, RenderOnce,
    Role, ScrollHandle, SharedString, Stateful, StyleRefinement, Subscription, WeakEntity, Window,
    canvas, div, ease_out_quint, px,
};

use crate::chat::store::{ChatStore, EffortChoice, HarnessKind, ModelsRead};
use crate::chat::ui::PICKER_WIDTH;
use crate::chat::ui::brand::{Harness, display_model_name};
use crate::chat::ui::composer;
use crate::ui::Button;
use crate::ui::components::InteractionExt as _;
use crate::ui::glyph::{Glyph, glyph, quick};
use crate::ui::tight;
use crate::ui::tokens;
use crate::ui::tokens::{color, motion, radius, size, space, text};

// ---------------------------------------------------------------------------
// New picker geometry (shared by the popup content below)
// ---------------------------------------------------------------------------

const RAIL_TILE: f32 = 36.;
const RAIL_GAP: f32 = 8.;
const STRIP_INSET: f32 = 12.;
const STRIP_TOP: f32 = 6.;
const STRIP_BAND: f32 = 8.;
const STRIP_H: f32 = 52.;
const SEARCH_H: f32 = 36.;
const LIST_H: f32 = 176.;
const MODEL_ROW_H: f32 = 30.;
const FOOTER_H: f32 = 112.;
const SLIDER_H: f32 = 58.;
const TRACK_H: f32 = 24.;
const TRACK_CENTER: f32 = 21.;
const KNOB: f32 = 30.;
const DOT: f32 = 4.;
const DISABLED_DOTS: usize = 5;

#[derive(Clone, Copy, Default)]
struct SliderBounds {
    left: f32,
    width: f32,
}

fn slider_stop(x: f32, count: usize, bounds: SliderBounds) -> Option<usize> {
    if count == 0 || bounds.width <= 0. {
        return None;
    }
    let usable = (bounds.width - KNOB).max(1.);
    let ratio = ((x - bounds.left - KNOB / 2.) / usable).clamp(0., 1.);
    Some(if count <= 1 {
        0
    } else {
        (ratio * (count - 1) as f32).round() as usize
    })
}

fn stop_x(index: f32, count: usize, width: f32) -> f32 {
    if width <= 0. {
        return 0.;
    }
    if count <= 1 {
        return width / 2.;
    }
    let usable = (width - KNOB).max(0.);
    KNOB / 2. + (index / (count - 1) as f32).clamp(0., 1.) * usable
}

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
    strip_scroll: ScrollHandle,
    list_scroll: ScrollHandle,
    slider_bounds: Rc<RefCell<SliderBounds>>,
    dragging: bool,
    drag_stop: Option<usize>,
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
                this.list_scroll.set_offset(Default::default());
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
            strip_scroll: ScrollHandle::new(),
            list_scroll: ScrollHandle::new(),
            slider_bounds: Rc::new(RefCell::new(SliderBounds::default())),
            dragging: false,
            drag_stop: None,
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
            HarnessKind::Grok => Harness::Grok,
            HarnessKind::Antigravity => Harness::Antigravity,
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
            self.dragging = false;
            self.drag_stop = None;
            self.strip_scroll.set_offset(Default::default());
            self.list_scroll.set_offset(Default::default());
            self.search
                .update(cx, |input, cx| input.set_value("", window, cx));
            let search_focus = self.search.read(cx).focus_handle(cx);
            window.focus(&search_focus, cx);
            // Fetch the provider's current models each time the picker
            // opens, so the list matches what the CLI offers right now.
            let kind = harness_kind(self.effective_harness(cx));
            let conversation_id = self.conversation_id.clone();
            self.store.update(cx, |store, cx| {
                store.refresh_provider_accounts(cx);
                // With none picked, or the one in use ended or switched off,
                // open on one that can be used.
                if !store.provider_available(kind) {
                    if store.needs_model(&conversation_id)
                        && let Some(other) = HarnessKind::ALL
                            .into_iter()
                            .find(|kind| store.provider_available(*kind))
                    {
                        store.stage_provider(&conversation_id, other, cx);
                        store.refresh_catalog(other, cx);
                    }
                    return;
                }
                store.refresh_catalog(kind, cx);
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
        if store.provider_plan_ended(kind) {
            return (
                format!(
                    "{}'s subscription ended. Pick another provider.",
                    kind.label()
                )
                .into(),
                false,
            );
        }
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
        self.dragging = false;
        self.drag_stop = None;
        self.list_scroll.set_offset(Default::default());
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
        let kind = harness_kind(self.effective_harness(cx));
        let default_effort = self
            .store
            .read(cx)
            .model_efforts(kind, &model)
            .and_then(|efforts| efforts.default);
        self.store.update(cx, |store, cx| {
            store.stage_model(&conversation_id, model, cx);
            store.set_effort(&conversation_id, default_effort, cx);
        });
        self.dragging = false;
        self.drag_stop = None;
        if self.to_send {
            self.set_open(false, window, cx);
        }
        cx.notify();
    }

    fn effort_levels(&self, cx: &App) -> Vec<String> {
        self.store
            .read(cx)
            .effort_choice(&self.conversation_id)
            .map(|choice| choice.levels)
            .unwrap_or_default()
    }

    fn set_effort_stop(&mut self, index: usize, levels: &[String], cx: &mut Context<Self>) {
        let Some(level) = levels.get(index).cloned() else {
            return;
        };
        let conversation_id = self.conversation_id.clone();
        self.store.update(cx, |store, cx| {
            store.set_effort(&conversation_id, Some(level), cx);
        });
        cx.notify();
    }

    fn begin_effort(&mut self, x: f32, cx: &mut Context<Self>) {
        let levels = self.effort_levels(cx);
        let bounds = *self.slider_bounds.borrow();
        let Some(index) = slider_stop(x, levels.len(), bounds) else {
            return;
        };
        self.dragging = true;
        self.drag_stop = Some(index);
        self.set_effort_stop(index, &levels, cx);
    }

    fn drag_effort(&mut self, x: f32, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        let levels = self.effort_levels(cx);
        let bounds = *self.slider_bounds.borrow();
        let Some(index) = slider_stop(x, levels.len(), bounds) else {
            return;
        };
        if self.drag_stop == Some(index) {
            return;
        }
        self.drag_stop = Some(index);
        self.set_effort_stop(index, &levels, cx);
    }

    fn end_effort(&mut self) {
        self.dragging = false;
        self.drag_stop = None;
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
                    !store.provider_plan_ended(kind)
                        && (kind == active_kind
                            || Some(kind) == staged_kind
                            || store.provider_enabled(kind))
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
        let picker_offset = composer::popup_offset(self.composer_input.as_ref(), cx);

        let kind = harness_kind(harness);
        let (empty, _again) = self.nothing_listed(kind, cx);
        let reading = query.is_empty()
            && models.is_empty()
            && self.store.read(cx).models_read(kind) == ModelsRead::Reading;
        let levels = efforts
            .as_ref()
            .map(|efforts| efforts.levels.clone())
            .unwrap_or_default();
        let current_level = efforts.as_ref().and_then(|efforts| efforts.current.clone());
        let default_level = next_model
            .as_ref()
            .and_then(|model| self.store.read(cx).model_efforts(kind, model))
            .and_then(|efforts| efforts.default);
        let default_ix = default_level
            .as_deref()
            .and_then(|level| levels.iter().position(|lvl| lvl == level));
        let effort_ix = current_level
            .or(default_level)
            .as_deref()
            .and_then(|level| levels.iter().position(|lvl| lvl == level))
            .or(default_ix)
            .or_else(|| (!levels.is_empty()).then_some(levels.len() / 2));
        let body = NewBody {
            search: self.search.clone(),
            available,
            harness,
            models,
            selected,
            staged: has_staged,
            empty,
            reading,
            levels,
            effort_ix,
            default_ix,
            picked: next_model.is_some(),
            bounds: self.slider_bounds.clone(),
            strip_scroll: self.strip_scroll.clone(),
            list_scroll: self.list_scroll.clone(),
        };

        Popover::new("harness-picker")
            // Anchor to the trigger slot's right edge: the flexible slot's
            // right edge stays put when the mode, place or model pill changes
            // width, so switching provider never slides the popup sideways.
            .anchor(Anchor::BottomRight)
            // The trigger slot takes the composer's middle (see the
            // toolbar in `composer::composer`, where the picker is the
            // flexible item), with the pill justified to its end.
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
                let this = this.clone();
                move |_, _, _| new_content(body.clone(), this.clone())
            })
    }
}

/// Everything the new popup body needs, read from the store for one frame.
#[derive(Clone)]
struct NewBody {
    search: Entity<InputState>,
    available: Vec<Harness>,
    harness: Harness,
    models: Vec<ModelRef>,
    selected: Option<usize>,
    staged: bool,
    empty: SharedString,
    reading: bool,
    levels: Vec<String>,
    effort_ix: Option<usize>,
    default_ix: Option<usize>,
    picked: bool,
    bounds: Rc<RefCell<SliderBounds>>,
    strip_scroll: ScrollHandle,
    list_scroll: ScrollHandle,
}

fn new_content(body: NewBody, this: WeakEntity<HarnessPicker>) -> AnyElement {
    let NewBody {
        search,
        available,
        harness,
        models,
        selected,
        staged,
        empty,
        reading,
        levels,
        effort_ix,
        default_ix,
        picked,
        bounds,
        strip_scroll,
        list_scroll,
    } = body;
    let card = v_flex()
        .w(PICKER_WIDTH)
        .rounded(radius::XL)
        .overflow_hidden()
        .on_mouse_move({
            let this = this.clone();
            move |event: &MouseMoveEvent, _, cx| {
                this.update(cx, |picker, cx| {
                    picker.drag_effort(f32::from(event.position.x), cx);
                })
                .ok();
            }
        })
        .on_mouse_up(MouseButton::Left, {
            let this = this.clone();
            move |_: &gpui_kit::MouseUpEvent, _, cx| {
                this.update(cx, |picker, _| picker.end_effort()).ok();
            }
        })
        .on_mouse_up_out(MouseButton::Left, {
            let this = this.clone();
            move |_: &gpui_kit::MouseUpEvent, _, cx| {
                this.update(cx, |picker, _| picker.end_effort()).ok();
            }
        })
        .child(new_provider_strip(
            &available,
            harness,
            &strip_scroll,
            this.clone(),
        ))
        .child(new_separator())
        .child(new_search_header(search))
        .child(
            div()
                .relative()
                .w_full()
                .h(px(LIST_H))
                .flex_shrink_0()
                .child(new_model_list(
                    &models,
                    selected,
                    staged,
                    &empty,
                    reading,
                    &list_scroll,
                    this.clone(),
                ))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&list_scroll).mode(ScrollbarMode::Scrolling)),
                ),
        )
        .child(new_separator())
        .child(new_footer(
            levels, effort_ix, default_ix, picked, bounds, this,
        ));
    card.with_animation(
        "harness-picker-enter",
        Animation::new(motion::menu()).with_easing(ease_out_quint()),
        |content, delta| content.opacity(delta).top(motion::RISE * (1. - delta)),
    )
    .into_any_element()
}

fn new_separator() -> Div {
    div()
        .w_full()
        .h(size::hairline())
        .flex_shrink_0()
        .bg(color::separator())
}

fn new_search_header(search: Entity<InputState>) -> Div {
    div()
        .w_full()
        .h(px(SEARCH_H))
        .flex_shrink_0()
        .px(space::s3())
        .flex()
        .items_center()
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

fn new_provider_strip(
    available: &[Harness],
    current: Harness,
    scroll: &ScrollHandle,
    this: WeakEntity<HarnessPicker>,
) -> AnyElement {
    let overflow = PickerOverflow::of(scroll);
    let show_bar = overflow.before || overflow.after;
    let watched = scroll.clone();
    let at = available.iter().position(|harness| *harness == current);
    let tiles: Vec<Stateful<Div>> = available
        .iter()
        .copied()
        .map(|harness| {
            let selected = harness == current;
            let click = this.clone();
            div()
                .id(("model-picker-provider", harness as usize))
                .role(Role::Button)
                .aria_label(harness.name())
                .aria_selected(selected)
                .size(px(RAIL_TILE))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius::MD)
                .cursor_pointer()
                .when(!selected, |tile| tile.hover(|tile| tile.bg(color::hover())))
                .active(|tile| tile.bg(color::pressed()))
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("{} · {}", harness.name(), harness.maker()))
                        .build(window, cx)
                })
                .on_click(move |_, window, cx| {
                    click
                        .update(cx, |picker, cx| picker.pick_harness(harness, window, cx))
                        .ok();
                })
                .child(harness.logo(px(20.)))
        })
        .collect();
    let fill = at.map(|ix| {
        div()
            .absolute()
            .left_0()
            .top_0()
            .size(px(RAIL_TILE))
            .rounded(radius::MD)
            .bg(color::accent().opacity(0.12))
            .with_spring(
                SharedString::from("model-picker-provider-fill"),
                quick(ix as f32 * (RAIL_TILE + RAIL_GAP)).with_epsilon(0.05),
                |fill, x| fill.left(px(x)),
            )
    });
    let row: AnyElement = if available.is_empty() {
        h_flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_size(text::xs())
            .text_color(color::text_tertiary())
            .child("No providers")
            .into_any_element()
    } else {
        h_flex()
            .id("model-picker-strip-scroll")
            .w_full()
            .h_full()
            .overflow_x_scroll()
            .track_scroll(scroll)
            .child(
                h_flex()
                    .relative()
                    .h_full()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(RAIL_GAP))
                    .children(fill)
                    .children(tiles),
            )
            .into_any_element()
    };
    v_flex()
        .w_full()
        .h(px(STRIP_H))
        .flex_shrink_0()
        .pt(px(STRIP_TOP))
        .child(
            div()
                .relative()
                .w_full()
                .h(px(RAIL_TILE))
                .px(px(STRIP_INSET))
                .child(row)
                .when(!available.is_empty(), |header| {
                    header.child(ScrollableMask::vertical_wheel(scroll))
                })
                .child(
                    canvas(
                        move |_, window, _| {
                            if PickerOverflow::of(&watched) != overflow {
                                window.request_animation_frame();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_0(),
                ),
        )
        .child(
            div()
                .relative()
                .w_full()
                .h(px(STRIP_BAND))
                .mt(px(2.))
                .px(px(STRIP_INSET))
                .when(show_bar, |band| band.child(new_slim_scrollbar(scroll))),
        )
        .into_any_element()
}

fn new_model_list(
    models: &[ModelRef],
    selected: Option<usize>,
    staged: bool,
    empty: &SharedString,
    reading: bool,
    scroll: &ScrollHandle,
    this: WeakEntity<HarnessPicker>,
) -> AnyElement {
    let mut children: Vec<AnyElement> = Vec::new();
    if models.is_empty() {
        let note: AnyElement = if reading {
            h_flex()
                .w_full()
                .h(px(MODEL_ROW_H * 2.))
                .items_center()
                .justify_center()
                .gap(space::s2())
                .text_size(text::sm())
                .text_color(color::text_tertiary())
                .child(glyph(
                    "model-picker-reading",
                    Glyph::Spin,
                    14.,
                    color::text_tertiary(),
                ))
                .child(empty.clone())
                .into_any_element()
        } else {
            h_flex()
                .w_full()
                .h(px(64.))
                .items_center()
                .justify_center()
                .px(space::s3())
                .text_center()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(empty.clone())
                .into_any_element()
        };
        children.push(note);
    } else {
        for (index, model) in models.iter().enumerate() {
            children.push(new_model_row(
                model,
                index,
                selected == Some(index),
                staged,
                this.clone(),
            ));
        }
    }
    v_flex()
        .id("model-picker-list")
        .size_full()
        .w_full()
        .min_w_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .pl(space::s2())
        .pr(size::scrollbar_lane())
        .py(space::s2())
        .gap(px(2.))
        .children(children)
        .into_any_element()
}

fn new_model_row(
    model: &ModelRef,
    index: usize,
    selected: bool,
    staged: bool,
    this: WeakEntity<HarnessPicker>,
) -> AnyElement {
    let raw_name = if model.name.trim().is_empty() {
        model.model_id.as_str()
    } else {
        model.name.as_str()
    };
    let name = display_model_name(raw_name);
    let click_model = model.clone();
    h_flex()
        .id(("model-picker-row", index))
        .role(Role::Button)
        .aria_label(name.clone())
        .aria_selected(selected)
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .h(px(MODEL_ROW_H))
        .px(space::s2())
        .gap(space::s2())
        .items_center()
        .whitespace_nowrap()
        .rounded(radius::MD)
        .cursor_pointer()
        .when(selected, |row| row.bg(color::selected()))
        .when(!selected, |row| row.hover(|row| row.bg(color::hover())))
        .active(|row| row.bg(color::pressed()))
        .on_click(move |_, window, cx| {
            let model = click_model.clone();
            this.update(cx, |picker, cx| picker.pick_model(model, window, cx))
                .ok();
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::sm())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(name),
        )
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
        .into_any_element()
}

fn new_footer(
    levels: Vec<String>,
    effort_ix: Option<usize>,
    default_ix: Option<usize>,
    picked: bool,
    bounds: Rc<RefCell<SliderBounds>>,
    this: WeakEntity<HarnessPicker>,
) -> AnyElement {
    let caption = if !picked {
        Some("Pick a model first")
    } else if levels.is_empty() {
        Some("Not offered for this model")
    } else {
        None
    };
    let level_label = effort_ix
        .and_then(|ix| levels.get(ix))
        .map(|level| effort_label(level));
    let face = if let Some(label) = level_label {
        div()
            .text_size(text::sm())
            .font_weight(FontWeight::MEDIUM)
            .text_color(color::text())
            .child(label)
    } else {
        div()
            .text_size(text::xs())
            .text_color(color::text_tertiary())
            .child(caption.unwrap_or(""))
    };
    let on_down = {
        let click = this;
        move |event: &MouseDownEvent, _: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            click
                .update(cx, |picker, cx| {
                    picker.begin_effort(f32::from(event.position.x), cx);
                })
                .ok();
        }
    };
    let slider = new_effort_slider(&levels, effort_ix, default_ix, bounds, on_down);
    v_flex()
        .w_full()
        .h(px(FOOTER_H))
        .flex_shrink_0()
        .px(space::s3())
        .py(px(10.))
        .gap(px(8.))
        .child(
            h_flex()
                .w_full()
                .h(px(26.))
                .items_center()
                .gap(space::s2())
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(text::xs())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text_tertiary())
                        .child("Effort"),
                )
                .child(div().flex_1().min_w_0().truncate().child(face)),
        )
        .child(slider)
        .into_any_element()
}

fn new_effort_slider(
    levels: &[String],
    effort_ix: Option<usize>,
    default_ix: Option<usize>,
    bounds: Rc<RefCell<SliderBounds>>,
    on_down: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let width = bounds.borrow().width;
    let enabled = !levels.is_empty();
    let count = levels.len();
    let active = effort_ix.unwrap_or(0) as f32;
    let last = count.saturating_sub(1) as f32;
    let dot_count = if enabled { count } else { DISABLED_DOTS };

    let geometry = bounds.clone();
    let measure = canvas(
        move |bounds, window, _| {
            let new = SliderBounds {
                left: f32::from(bounds.origin.x),
                width: f32::from(bounds.size.width),
            };
            let mut current = geometry.borrow_mut();
            if current.left != new.left || current.width != new.width {
                *current = new;
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();

    let track = div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(TRACK_CENTER - TRACK_H / 2.))
        .h(px(TRACK_H))
        .rounded_full()
        .bg(color::pressed());

    let fill = enabled.then(|| {
        div()
            .absolute()
            .left_0()
            .top(px(TRACK_CENTER - TRACK_H / 2.))
            .h(px(TRACK_H))
            .rounded_full()
            .bg(color::accent())
            .with_spring(
                SharedString::from("model-picker-fill"),
                quick(active).with_epsilon(0.002),
                move |fill, at| {
                    let at = at.clamp(0., last);
                    let reach = if at <= 0.001 {
                        0.
                    } else {
                        stop_x(at, count, width)
                    };
                    fill.w(px(reach))
                },
            )
    });

    let dots = (0..dot_count).map(move |ix| {
        let x = stop_x(ix as f32, dot_count, width);
        let on_fill = enabled && ix <= effort_ix.unwrap_or(0);
        let tint = if !enabled {
            color::text_tertiary().opacity(0.35)
        } else if on_fill {
            color::on_accent().opacity(0.75)
        } else {
            color::text_tertiary().opacity(0.55)
        };
        div()
            .absolute()
            .top(px(TRACK_CENTER - DOT / 2.))
            .left(px(x - DOT / 2.))
            .size(px(DOT))
            .rounded_full()
            .bg(tint)
    });

    let knob: AnyElement = if enabled {
        div()
            .absolute()
            .top(px(TRACK_CENTER - KNOB / 2.))
            .size(px(KNOB))
            .rounded_full()
            .bg(color::text())
            .border_1()
            .border_color(color::overlay())
            .with_spring(
                SharedString::from("model-picker-knob"),
                quick(active).with_epsilon(0.002),
                move |knob, at| {
                    let at = at.clamp(0., last);
                    knob.left(px((stop_x(at, count, width) - KNOB / 2.).max(0.)))
                },
            )
            .into_any_element()
    } else {
        div()
            .absolute()
            .top(px(TRACK_CENTER - KNOB / 2.))
            .left(px((stop_x(0., dot_count, width) - KNOB / 2.).max(0.)))
            .size(px(KNOB))
            .rounded_full()
            .bg(color::text_tertiary())
            .into_any_element()
    };

    // A small "Default" under the stop the model starts on, so the model's
    // default effort stays visible even after picking another level.
    const DEFAULT_LABEL_W: f32 = 56.;
    let default_label = (enabled && width > 0.)
        .then_some(default_ix)
        .flatten()
        .filter(|ix| *ix < count)
        .map(|ix| {
            let x = stop_x(ix as f32, count, width);
            let left = (x - DEFAULT_LABEL_W / 2.).clamp(0., (width - DEFAULT_LABEL_W).max(0.));
            div()
                .absolute()
                .top(px(TRACK_CENTER + TRACK_H / 2. + 4.))
                .left(px(left))
                .w(px(DEFAULT_LABEL_W))
                .text_center()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child("Default")
        });

    let mut slider = div()
        .relative()
        .w_full()
        .h(px(SLIDER_H))
        .flex_shrink_0()
        .opacity(if enabled { 1. } else { 0.55 });
    if enabled {
        slider = slider
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, on_down);
    }
    slider
        .child(measure)
        .child(track)
        .children(fill)
        .children(dots)
        .child(knob)
        .children(default_label)
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PickerOverflow {
    before: bool,
    after: bool,
}

impl PickerOverflow {
    fn of(scroll: &ScrollHandle) -> Self {
        let max = scroll.max_offset().x;
        let offset = scroll.offset().x;
        Self {
            before: offset < px(-0.5),
            after: offset > -max + px(0.5),
        }
    }
}

fn new_slim_scrollbar(scroll: &ScrollHandle) -> Scrollbar {
    Scrollbar::horizontal(scroll)
        .viewport_from_layout()
        .mode(ScrollbarMode::Always)
        .styles(|styles| {
            styles
                .track(|track| track.width(size::scrollbar_slim_lane()))
                .thumb(|thumb| {
                    thumb
                        .width(size::scrollbar_slim())
                        .inset(size::scrollbar_slim_inset())
                })
                .thumb_hover(|thumb| {
                    thumb
                        .width(size::scrollbar_slim_hover())
                        .inset(size::scrollbar_slim_inset())
                })
        })
}

/// The catalog/provider kind behind a picker harness.
pub(crate) fn harness_kind(harness: Harness) -> HarnessKind {
    match harness {
        Harness::Claude => HarnessKind::Claude,
        Harness::OpenCode => HarnessKind::OpenCode,
        Harness::Codex => HarnessKind::Codex,
        Harness::Grok => HarnessKind::Grok,
        Harness::Antigravity => HarnessKind::Antigravity,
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
    let at = available.iter().position(|harness| *harness == current);
    div()
        .w(px(TILE + 12.))
        .flex_shrink_0()
        .h_full()
        .p(tight::LG)
        .child(
            v_flex()
                .relative()
                .gap(px(TILE_GAP))
                .children(at.map(|at| {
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
                        )
                }))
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
        cx.update(|_, cx| assert!(!picker.read(cx).open));
        // Opening renders the searchable popup body and provider rail.
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| {
                picker.set_open(true, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(picker.read(cx).open);
            assert!(picker.read(cx).query.is_empty());
            let _ = window.draw(cx);
        });
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| {
                picker.set_open(false, window, cx);
            });
        });
        cx.update(|window, cx| {
            assert!(!picker.read(cx).open);
            let _ = window.draw(cx);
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
