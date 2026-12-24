//! Drawing a diff tab: the toolbar, the diff or its note, and the line
//! buttons.

use crate::ui::Button;
use git::LinesAction;
use git::diff::patch_path;
use gpui_kit::assets;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::diff::Diff;
use gpui_kit::component::{IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnimationExt as _, AnyElement, App, Window, div, ease_out_quint, relative};

use super::{DiffPanel, DiffSource, Shown};
use crate::commands::TogglePreview;
use crate::ui::glyph::once;
use crate::ui::{self, DiffSteps};

impl Render for DiffPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = self.prefs;
        let body = match &self.shown {
            Shown::Loading => ui::note("Loading…").into_any_element(),
            Shown::Note(message) => ui::note_error(message.clone()).into_any_element(),
            Shown::NoChanges => ui::note("No changes").into_any_element(),
            Shown::Pictures => self.picture_body(cx),
            Shown::Diff => {
                let markers = self.block_markers(cx);
                let panel = cx.weak_entity();
                let icon = match self.source {
                    DiffSource::Staged => IconName::Minus,
                    _ => IconName::Plus,
                };
                let extra = move |diff: Diff| {
                    if markers.is_empty() {
                        return diff;
                    }
                    diff.gutter_markers(markers)
                        .render_gutter_marker(move |marker, _, _| {
                            let (panel, position) = (panel.clone(), marker.position().clone());
                            Button::new(marker.id().clone())
                                .icon(icon.clone())
                                .ghost()
                                .xsmall()
                                .tooltip(marker.label().clone())
                                .on_click(move |_, window, cx| {
                                    panel
                                        .update(cx, |this, cx| {
                                            this.apply_block(&position, window, cx)
                                        })
                                        .ok();
                                })
                        })
                };
                ui::diff_view(
                    &self.state,
                    prefs.side_by_side,
                    prefs.wrap,
                    extra,
                    window,
                    cx,
                )
                .into_any_element()
            }
        };
        // Pressing a line button would clear the selection it acts on.
        let line_buttons = self.line_buttons(cx);
        let mut controls: Vec<AnyElement> = Vec::new();
        if !line_buttons.is_empty() {
            controls.push(
                h_flex()
                    .gap(ui::space::s1())
                    .children(line_buttons)
                    .keep_text_selection("diff-line-buttons")
                    .into_any_element(),
            );
        }
        if self.shown == Shown::Pictures {
            controls.extend(self.picture_controls(window, cx));
        }
        if self.has_two_faces() {
            // Another id each way, or a press leaves the old tooltip up.
            let (id, icon, words) = if self.is_pictured() {
                ("diff-lines", assets::IconName::CodeXml, "Compare the text")
            } else {
                (
                    "diff-pictures",
                    assets::IconName::Eye,
                    "Compare the pictures",
                )
            };
            controls.push(
                ui::icon_button(id, icon, words)
                    .action(Box::new(TogglePreview))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_pictures(window, cx)))
                    .into_any_element(),
            );
        }
        let side_by_side = ui::toggle_button(
            "diff-side-by-side",
            assets::IconName::Columns2,
            "Side by side",
            prefs.side_by_side,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_side_by_side(cx)));
        let wrap = ui::toggle_button(
            "diff-wrap",
            assets::IconName::TextWrap,
            "Word wrap",
            prefs.wrap,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_wrap(cx)));
        // A rename names both ends.
        let path = match &self.old_path {
            Some(old) => format!("{} → {}", patch_path(&self.root, old), self.patch_path),
            None => self.patch_path.clone(),
        };
        // Pictures always stand side by side.
        if !self.is_pictured() {
            controls.extend([side_by_side.into_any_element(), wrap.into_any_element()]);
        }
        let error = self.line_error.clone().map(|message| {
            h_flex()
                .flex_shrink_0()
                .px(ui::space::s3())
                .py(ui::space::s1())
                .gap(ui::space::s2())
                .items_start()
                .border_b_1()
                .border_color(ui::color::border_subtle())
                .text_size(ui::text::xs())
                .text_color(ui::color::danger())
                .child(
                    div()
                        .id("diff-line-error")
                        .flex_1()
                        .min_w_0()
                        .child(message),
                )
                .child(
                    ui::icon_button("diff-line-error-close", IconName::Close, "Dismiss").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.line_error = None;
                            cx.notify();
                        }),
                    ),
                )
        });
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .child(ui::diff_toolbar(
                path,
                self.source.sides(),
                self.counts,
                controls,
            ))
            .children(error)
            .child(div().flex_1().min_h_0().child(body))
            .children(self.steps(window, cx))
    }
}

impl DiffPanel {
    /// The bar under the diff: to the next and previous change, and what
    /// can be done to the one on show. A light crosses it as one is taken.
    fn steps(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.shown != Shown::Diff || self.changes.is_empty() {
            return None;
        }
        let at = window.use_keyed_state("diff-step", cx, |_, _| 0usize);
        let actions: &'static [LinesAction] = if self.can_pick_lines() {
            self.source.line_actions()
        } else {
            &[]
        };
        let panel = cx.weak_entity();
        let steps = DiffSteps::new(&self.state, &self.changes, &at)
            .with_map()
            .without_picking()
            .actions(move |ix| {
                // The safe action goes last, where the hand returns to.
                actions
                    .iter()
                    .rev()
                    .map(|&action| {
                        let panel = panel.clone();
                        let act = move |cx: &mut App| {
                            panel
                                .update(cx, |this, cx| this.apply_change(ix, action, cx))
                                .ok();
                        };
                        let (id, label) = match action {
                            LinesAction::Discard => {
                                return ui::hold_button(
                                    "diff-discard-change",
                                    "Hold to discard",
                                    move |_, cx| act(cx),
                                )
                                .into_any_element();
                            }
                            LinesAction::Stage => ("diff-stage-change", "Stage change"),
                            LinesAction::Unstage => ("diff-unstage-change", "Unstage change"),
                        };
                        Button::new(id)
                            .label(label)
                            .secondary()
                            .xsmall()
                            .on_click(move |_, _, cx| act(cx))
                            .into_any_element()
                    })
                    .collect()
            });
        let light = (self.taken > 0).then(|| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .bg(ui::color::success())
                .with_animation(
                    ("diff-change-taken", self.taken),
                    once(420).with_easing(ease_out_quint()),
                    |light, t| light.w(relative(t)).opacity(0.7 * t * (1. - t)),
                )
        });
        Some(
            div()
                .relative()
                .w_full()
                .flex_shrink_0()
                .child(steps)
                .children(light)
                .into_any_element(),
        )
    }
}

impl DiffPanel {
    /// What the tab shows, for tests: the patch, or the note in brackets.
    #[cfg(test)]
    pub fn showing(&self) -> String {
        match &self.shown {
            Shown::Loading => "[Loading…]".into(),
            Shown::Note(message) => format!("[{message}]"),
            Shown::NoChanges => "[No changes]".into(),
            Shown::Pictures => "[Pictures]".into(),
            Shown::Diff => self.patch.clone().unwrap_or_default(),
        }
    }
}
