//! Keys, text and the mouse, on their way to a page.

use std::ops::Range;

use browser::{Button, Held, Mouse};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, ClipboardItem, CursorStyle, EntityInputHandler, KeyDownEvent, KeyUpEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, NavigationDirection, Pixels, Point, ScrollEvent,
    UTF16Selection, Window, point, px, size,
};

use super::panel::BrowserPanel;
use crate::ui::tokens::browser as look;

fn held(modifiers: &Modifiers) -> Held {
    Held {
        alt: modifiers.alt,
        control: modifiers.control,
        meta: modifiers.platform,
        shift: modifiers.shift,
    }
}

fn button(button: MouseButton) -> Button {
    match button {
        MouseButton::Left => Button::Left,
        MouseButton::Middle => Button::Middle,
        MouseButton::Right => Button::Right,
        MouseButton::Navigate(NavigationDirection::Back) => Button::Back,
        MouseButton::Navigate(NavigationDirection::Forward) => Button::Forward,
    }
}

/// The app's pointer for one a page asks for by its CSS name.
fn pointer(name: &str) -> CursorStyle {
    match name {
        "pointer" => CursorStyle::PointingHand,
        "text" => CursorStyle::IBeam,
        "vertical-text" => CursorStyle::IBeamCursorForVerticalLayout,
        "crosshair" | "cell" => CursorStyle::Crosshair,
        "grab" | "move" | "all-scroll" => CursorStyle::OpenHand,
        "grabbing" => CursorStyle::ClosedHand,
        "not-allowed" | "no-drop" => CursorStyle::OperationNotAllowed,
        "col-resize" => CursorStyle::ResizeColumn,
        "row-resize" => CursorStyle::ResizeRow,
        "ew-resize" | "e-resize" | "w-resize" => CursorStyle::ResizeLeftRight,
        "ns-resize" | "n-resize" | "s-resize" => CursorStyle::ResizeUpDown,
        "nwse-resize" | "nw-resize" | "se-resize" => CursorStyle::ResizeUpLeftDownRight,
        "nesw-resize" | "ne-resize" | "sw-resize" => CursorStyle::ResizeUpRightDownLeft,
        "copy" => CursorStyle::DragCopy,
        "alias" => CursorStyle::DragLink,
        "context-menu" => CursorStyle::ContextualMenu,
        _ => CursorStyle::Arrow,
    }
}

/// Where the page was last drawn.
#[derive(Clone, Copy)]
pub(super) struct Drawn {
    pub(super) area: Bounds<Pixels>,
    /// How large one of the page's points is.
    pub(super) factor: f32,
}

impl Drawn {
    /// `position` in the page's own points.
    fn on_page(&self, position: Point<Pixels>) -> (f64, f64) {
        let from = position - self.area.origin;
        let points = |distance: Pixels| f64::from(f32::from(distance) / self.factor);
        (points(from.x), points(from.y))
    }
}

impl BrowserPanel {
    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The address field and the console have keys of their own.
        if !self.focus.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = &keystroke.modifiers;
        let text = keystroke.key_char.as_deref();
        let commands = modifiers.platform || (modifiers.control && !modifiers.alt);
        // An accent on its own, and what AltGr types, come as text.
        let one = keystroke.key.chars().count() == 1;
        let types = event.prefer_character_input || (one && text.is_none() && !commands);
        if types || modifiers.function || !self.composing.is_empty() {
            return;
        }
        let Some(page) = self.page.read(cx).page() else {
            return;
        };
        page.key_down(&keystroke.key, text, held(modifiers));
        if !self.down.contains(&keystroke.key) {
            self.down.push(keystroke.key.clone());
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke.key;
        let Some(at) = self.down.iter().position(|down| down == key) else {
            return;
        };
        self.down.remove(at);
        if let Some(page) = self.page.read(cx).page() {
            page.key_up(key, held(&event.keystroke.modifiers));
        }
    }

    /// Lets go of every key: the page won't hear when they come up.
    pub(super) fn let_go(&mut self, cx: &mut Context<Self>) {
        for key in std::mem::take(&mut self.down) {
            if let Some(page) = self.page.read(cx).page() {
                page.key_up(&key, Held::default());
            }
        }
    }

    /// Copies what is selected on the page.
    pub(super) fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        let Some(page) = self.page.read(cx).page().cloned() else {
            return;
        };
        cx.spawn(async move |_, cx| {
            if let Ok(text) = page.selected(cut).await
                && !text.is_empty()
            {
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
            }
        })
        .detach();
    }

    pub(super) fn paste_text(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(page) = self.page.read(cx).page().cloned() else {
            return;
        };
        cx.background_executor()
            .spawn(async move { page.paste(&text).await.ok() })
            .detach();
    }

    pub(super) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        // The mouse's own back and forward buttons are the tab's.
        if let MouseButton::Navigate(way) = event.button {
            let forward = way == NavigationDirection::Forward;
            self.page.update(cx, |page, cx| page.step(forward, cx));
            return;
        }
        let page = self.page.read(cx);
        let (Some(drawn), Some(page)) = (self.drawn, page.page()) else {
            return;
        };
        if page.dialog().is_some() || !drawn.area.contains(&event.position) {
            return;
        }
        let (x, y) = drawn.on_page(event.position);
        let button = button(event.button);
        self.pressed = Some((button, event.click_count));
        self.typed_at = event.position;
        page.mouse(
            x,
            y,
            Mouse::Pressed(button, event.click_count),
            held(&event.modifiers),
        );
        cx.notify();
    }

    /// The mouse moved, over the page or, while a button is held, anywhere.
    pub(super) fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (Some(drawn), Some(page)) = (self.drawn, self.page.read(cx).page().cloned()) else {
            return;
        };
        if page.dialog().is_some() {
            return;
        }
        let (x, y) = drawn.on_page(event.position);
        let pressed = self.pressed.map(|(button, _)| button);
        page.mouse(x, y, Mouse::Moved(pressed), held(&event.modifiers));
        // While the page answers which pointer it wants, the newest place
        // waits.
        self.wants_pointer = Some((x, y));
        if self.asking_pointer.is_some() {
            return;
        }
        self.asking_pointer = Some(cx.spawn(async move |this, cx| {
            while let Ok(Some((x, y))) = this.update(cx, |this, _| this.wants_pointer.take()) {
                let Ok(name) = page.pointer(x, y).await else {
                    break;
                };
                let wanted = pointer(&name);
                this.update(cx, |this, cx| {
                    if this.pointer != wanted {
                        this.pointer = wanted;
                        cx.notify();
                    }
                })
                .ok();
            }
            this.update(cx, |this, _| this.asking_pointer = None).ok();
        }));
    }

    /// The held button came up, wherever the mouse is.
    pub(super) fn mouse_up(
        &mut self,
        position: Point<Pixels>,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some((button, count)) = self.pressed.take() else {
            return;
        };
        if let (Some(drawn), Some(page)) = (self.drawn, self.page.read(cx).page()) {
            let (x, y) = drawn.on_page(position);
            page.mouse(x, y, Mouse::Released(button, count), held(modifiers));
        }
        cx.notify();
    }

    /// The mouse is over something else now.
    pub(super) fn mouse_left(&mut self, cx: &mut Context<Self>) {
        self.wants_pointer = None;
        if let (None, Some(page)) = (self.pressed, self.page.read(cx).page()) {
            page.mouse(0., 0., Mouse::Left, Held::default());
        }
    }

    pub(super) fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let (Some(drawn), Some(page)) = (self.drawn, self.page.read(cx).page()) else {
            return;
        };
        if page.dialog().is_some() || !drawn.area.contains(&event.position) {
            return;
        }
        let (x, y) = drawn.on_page(event.position);
        let turned = event.delta.pixel_delta(look::wheel_line());
        page.mouse(
            x,
            y,
            Mouse::Wheel {
                x: -f64::from(f32::from(turned.x)),
                y: -f64::from(f32::from(turned.y)),
            },
            held(&event.modifiers),
        );
        cx.stop_propagation();
    }
}

/// Text that isn't a plain key press: accents, AltGr, and what an input
/// method composes. The page holds the text, not openAE.
impl EntityInputHandler for BrowserPanel {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.composing).is_empty()
            && let Some(page) = self.page.read(cx).page()
        {
            page.compose("");
        }
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.paste_text(text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composed = !std::mem::take(&mut self.composing).is_empty();
        if let Some(page) = self.page.read(cx).page() {
            if !text.is_empty() {
                page.insert(text);
            } else if composed {
                page.compose("");
            }
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        text.clone_into(&mut self.composing);
        if let Some(page) = self.page.read(cx).page() {
            page.compose(text);
        }
    }

    /// Near where the user last clicked: the page keeps its cursor's place
    /// to itself.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let at = self.typed_at;
        Some(Bounds::new(
            point(at.x, at.y - px(10.)),
            size(px(1.), px(20.)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
