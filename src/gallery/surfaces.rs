//! What holds things: rows, cards, notes and dialogs.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, FontWeight, div, px};

use super::{Gallery, columns, exhibit, noop};
use crate::agent_tools::FileNote;
use crate::editor::notes::{Notes, notes_bar};
use crate::ui::{
    self, Button, CONFIRM_WIDTH, DIALOG_WIDTH, PromptField, alert, card, chip, color, confirm,
    confirm_with_choice, confirmation_card, dialog_frame, dialog_primary_button,
    dialog_secondary_button, list_item, note, note_line, radius, size, space, text, text_prompt,
    two_line_row,
};

/// A small panel for a note to sit in the middle of.
fn framed(note: Div) -> Div {
    div()
        .w(px(272.))
        .h(px(72.))
        .rounded(radius::LG)
        .border_1()
        .border_color(color::border_subtle())
        .bg(color::sunken())
        .child(note)
}

impl Gallery {
    /// List rows with the selection bound to the `row` demo state, and the
    /// two-line rows the GitHub panel is built from.
    pub(super) fn rows(&mut self, cx: &mut Context<Self>) -> Div {
        let demo_row = |ix: usize, icon: IconName, label: &'static str| {
            list_item(("gallery-list-row", ix), self.row == ix)
                .child(
                    h_flex()
                        .gap(space::s2())
                        .items_center()
                        .child(
                            Icon::new(icon)
                                .size(size::icon_sm())
                                .text_color(color::text_secondary()),
                        )
                        .child(label),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.row = ix;
                    cx.notify();
                }))
        };
        // Rows live in sidebars, so the samples sit in a sidebar-width
        // column instead of stretching across the card.
        let at_sidebar_width = |content: Div| {
            div()
                .w(px(320.))
                .max_w_full()
                .child(v_flex().gap(size::row_gap()).child(content))
        };
        let list = at_sidebar_width(
            v_flex()
                .child(demo_row(0, IconName::FileText, "gallery.rs"))
                .child(demo_row(1, IconName::Bell, "notifications.md")),
        );
        let two_line = at_sidebar_width(
            v_flex()
                .child(two_line_row(
                    "gallery-two-line-pr",
                    Icon::new(Lucide::GitPullRequest)
                        .size(size::icon_sm())
                        .text_color(color::success()),
                    "Fix the sidebar scroll".to_string(),
                    "#42 · opened 2 days ago".to_string(),
                    None,
                    true,
                ))
                .child(two_line_row(
                    "gallery-two-line-branch",
                    Icon::new(Lucide::GitBranch)
                        .size(size::icon_sm())
                        .text_color(color::text_secondary()),
                    "main".to_string(),
                    "behind 3 · ahead 1".to_string(),
                    Some(chip("Behind", color::warning())),
                    false,
                )),
        );
        columns(vec![
            exhibit("List rows: click to move the selection", list),
            exhibit("Two-line rows", two_line),
        ])
    }

    /// The glass card, and the notes in their three kinds.
    pub(super) fn surfaces(&self) -> Div {
        let glass = div().w(px(480.)).max_w_full().child(
            card().child(
                v_flex()
                    .p(space::s3())
                    .gap(space::s1())
                    .child(
                        div()
                            .text_size(text::base())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text())
                            .child("A glass card"),
                    )
                    .child(
                        div()
                            .text_size(text::xs())
                            .text_color(color::text_secondary())
                            .child(
                                "A recessed surface with a hairline edge and \
                                 squircle corners of radius::card.",
                            ),
                    ),
            ),
        );
        let notes = h_flex()
            .flex_wrap()
            .gap(space::s3())
            .child(framed(note("Reading the changes…")))
            .child(framed(note("Nothing to commit.")))
            .child(framed(ui::note_error("The repository can't be read.")));
        let warning = div().w(px(420.)).max_w_full().child(
            note_line("Changes on disk aren't being watched.".into())
                .child(Button::new("gallery-note-fix").label("Try again").xsmall()),
        );
        let left = Notes::new(vec![
            FileNote {
                line: 12,
                text: "The offset is reset here on every frame, so the list jumps back.".into(),
            },
            FileNote {
                line: 40,
                text: "Keeping it in the view would do.".into(),
            },
        ]);
        let left = left.map(|notes| {
            div().w(px(480.)).max_w_full().child(notes_bar(
                &notes,
                Box::new(noop),
                Box::new(noop),
                Box::new(noop),
            ))
        });
        v_flex()
            .gap(space::s4())
            .children(left.map(|bar| exhibit("An agent's notes on a file", bar)))
            .child(exhibit("Card", glass))
            .child(exhibit("Notes: loading, empty, failed", notes))
            .child(exhibit("Warning line, with what fixes it", warning))
    }

    /// The real prompt, confirm and alert dialogs, opened from clicks, and
    /// static previews of the shared frame and confirmation card.
    pub(super) fn dialogs(&mut self, cx: &mut Context<Self>) -> Div {
        let open_prompt = cx.listener(|_, _, window, cx| {
            text_prompt(
                window,
                cx,
                "Rename the file",
                "Rename",
                vec![
                    PromptField::new("Name")
                        .placeholder("main.rs")
                        .value("main.rs"),
                ],
                |values, window, cx| {
                    let name = values.into_iter().next().unwrap_or_default();
                    alert(
                        window,
                        cx,
                        "Prompt answered",
                        format!("The field came back as \"{name}\"."),
                        "OK",
                    );
                },
            );
        });
        let open_confirm = |danger: bool| {
            cx.listener(move |_, _, window, cx| {
                confirm(
                    window,
                    cx,
                    "Delete the demo file?",
                    "The compact confirmation card, opened for real. Nothing is deleted.",
                    "Delete",
                    danger,
                    |window, cx| {
                        alert(window, cx, "Confirmed", "The OK callback ran.", "OK");
                    },
                );
            })
        };
        let open_choice = cx.listener(|_, _, window, cx| {
            confirm_with_choice(
                window,
                cx,
                "Remove the demo project?",
                |ticked| {
                    if ticked {
                        "Its 3 chats are deleted for good.".into()
                    } else {
                        "Its chats come back when you add it again.".into()
                    }
                },
                "Also delete its 3 chats",
                "Remove",
                |ticked, window, cx| {
                    let said = if ticked { "ticked" } else { "not ticked" };
                    alert(
                        window,
                        cx,
                        "Confirmed",
                        format!("The box was {said}."),
                        "OK",
                    );
                },
            );
        });
        let real = h_flex()
            .flex_wrap()
            .gap(space::s3())
            .items_center()
            .child(
                Button::new("gallery-dialog-prompt")
                    .label("Text prompt")
                    .secondary()
                    .on_click(open_prompt),
            )
            .child(
                Button::new("gallery-dialog-confirm")
                    .label("Confirm")
                    .secondary()
                    .on_click(open_confirm(false)),
            )
            .child(
                Button::new("gallery-dialog-danger")
                    .label("Confirm (danger)")
                    .secondary()
                    .on_click(open_confirm(true)),
            )
            .child(
                Button::new("gallery-dialog-choice")
                    .label("Confirm (with a choice)")
                    .secondary()
                    .on_click(open_choice),
            )
            .child(
                Button::new("gallery-dialog-alert")
                    .label("Alert")
                    .secondary()
                    .on_click(cx.listener(|_, _, window, cx| {
                        alert(window, cx, "Alert", "A notice with a single OK.", "OK");
                    })),
            );
        // At the real dialog width, not stretched over the card.
        let frame = div().w(px(DIALOG_WIDTH)).max_w_full().child(dialog_frame(
            "New branch".into(),
            Some("Branches off the current head.".into()),
            v_flex().gap(space::s2()).child(
                div()
                    .text_size(text::base())
                    .text_color(color::text())
                    .child("A form would go here."),
            ),
            h_flex()
                .justify_end()
                .gap(space::s2())
                .child(dialog_secondary_button(
                    "gallery-frame-cancel",
                    "Cancel",
                    noop,
                ))
                .child(dialog_primary_button("gallery-frame-ok", "Create", noop)),
            noop,
        ));
        let confirmation = div()
            .w(px(CONFIRM_WIDTH))
            .max_w_full()
            .rounded(radius::XL)
            .border_1()
            .border_color(color::border())
            .overflow_hidden()
            .child(confirmation_card(
                "Delete the branch?".into(),
                "It has 2 commits that are nowhere else.".into(),
                None,
                Some(("Cancel".into(), noop)),
                "Delete".into(),
                true,
                noop,
            ));
        v_flex()
            .gap(space::s4())
            .child(exhibit("Opened for real", real))
            .child(exhibit("Dialog frame (preview)", frame))
            .child(exhibit("Confirmation (preview)", confirmation))
    }
}
