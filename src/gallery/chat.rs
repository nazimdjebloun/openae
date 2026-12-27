//! The pieces of a conversation that don't need one: messages, notices,
//! attachments, errors, the composer and the empty state.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use agent::events::{ErrorCategory, LimitWarning, NoticeLevel};
use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{ClickEvent, Context, Div, Focusable as _, Window, div, px};

use super::{Gallery, exhibit, noop};
use crate::chat::store::{ErrorLine, HarnessKind, NoticeLine, PlaceChoice};
use crate::chat::ui::activity::{ActivityTool, ToolState};
use crate::chat::ui::composer::{
    Attachment, AttachmentKind, OnRemove, Removal, attachment_card, composer,
};
use crate::chat::ui::from_chat::{OnOpenChat, Sender, from_chat_card};
use crate::chat::ui::place::{self, OnPlace, PlaceAction};
use crate::chat::ui::sent::{self, ChatChips};
use crate::chat::ui::steps::step_output;
use crate::chat::ui::transcript::{self, RetryState};
use crate::ui::pictures::{self, Picture};
use crate::ui::{Button, color, space};
use crate::when;

impl Gallery {
    pub(super) fn chat(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let can_send = !self.chat_input.read(cx).value().trim().is_empty();
        let focused = self.chat_input.read(cx).focus_handle(cx).is_focused(window);
        let notice = |text: &str, level| NoticeLine {
            text: text.to_owned(),
            level,
            at: 0,
        };
        let toggle = |ix: usize| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.details[ix] = !this.details[ix];
                cx.notify();
            })
        };
        let (toggle_error, toggle_retry) = (toggle(0), toggle(1));
        let error = transcript::error_card(
            &ErrorLine::new(
                ErrorCategory::Connection,
                None,
                "The connection to the model closed before the turn finished.",
            ),
            self.details[0],
            Some(
                Button::new("gallery-error-retry")
                    .label("Try again")
                    .retry()
                    .secondary()
                    .small()
                    .into_any_element(),
            ),
            toggle_error,
            window,
            cx,
        );
        let retry = transcript::retry_banner(
            &RetryState {
                attempt: 2,
                message: "You've reached your 5-hour limit.",
                reason: Some("rate_limit"),
                link: Some("https://status.example"),
                resets_at: Some((when::unix_now() + 95 * 60) as f64),
                category: ErrorCategory::UsageLimit,
            },
            self.details[1],
            toggle_retry,
            window,
            cx,
        );
        let stack = || v_flex().w_full().gap(space::s4());
        let user = transcript::user_message(
            "gallery-sent",
            "Add a loading state to the session list.",
            |_, _, _| {},
            &ChatChips::none(),
            None,
        );
        let reply = transcript::agent_message(
            "Here is the fix:\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\nIt compiles.",
        );
        let notices = stack()
            .child(transcript::compacted_line("a", ToolState::Running, ""))
            .child(transcript::compacted_line("b", ToolState::Done, ""))
            .child(transcript::compacted_line(
                "c",
                ToolState::Failed,
                "too long",
            ))
            .child(transcript::earlier_line())
            .child(transcript::notice_line(&notice(
                "Starting review",
                NoticeLevel::Info,
            )))
            .child(transcript::notice_line(&notice(
                "The provider is slow to answer.",
                NoticeLevel::Warning,
            )))
            .child(transcript::limit_line(
                HarnessKind::Claude,
                &LimitWarning {
                    limit: "weekly".to_owned(),
                    used_percent: Some(75),
                    resets_at: Some(when::unix_now() + 110 * 60 * 60),
                },
                |_, _, _| {},
            ));
        let step = |id: &str, name: &str, summary: &str| {
            let tool = ActivityTool::new(
                id.to_owned(),
                name.to_owned(),
                summary.to_owned(),
                Some(true),
                false,
            );
            step_output(id, &tool, Path::new("/home/me/project"))
        };
        let steps = stack()
            .child(step(
                "gallery-edit",
                "Edit",
                "[about: /home/me/project/src/list.rs]\n@@ -12,3 +12,4 @@\n fn list() {\n-    \
                 rows()\n+    let rows = rows();\n+    skeleton(rows)\n }",
            ))
            .child(step(
                "gallery-read",
                "Read",
                "[about: /home/me/project/src/list.rs]\n12  fn list() {\n13      rows()\n14  }",
            ))
            .child(step(
                "gallery-command",
                "Bash",
                "[about: cargo test]\ntest result: ok. 5 passed",
            ));
        let view = cx.weak_entity();
        let pick: OnPlace = Rc::new(move |action, _, cx| {
            if let PlaceAction::Pick { new_worktree } = action {
                view.update(cx, |this, cx| {
                    this.in_worktree = new_worktree;
                    cx.notify();
                })
                .ok();
            }
        });
        let composing = div().w(px(760.)).max_w_full().child(composer(
            &self.chat_input,
            &self.chat_picker,
            None,
            None,
            Some(place::choice(
                &PlaceChoice {
                    here: "Project folder".into(),
                    new_worktree: self.in_worktree,
                    others: vec![(2, "fix-login".into())],
                },
                &pick,
            )),
            false,
            can_send,
            focused,
            &attached(),
            None,
            noop,
            noop,
            noop,
            |_, _, _, _| {},
            Some((
                "Asks before it edits or runs anything".into(),
                color::text_tertiary(),
            )),
            None,
        ));
        v_flex()
            .gap(space::s4())
            .child(exhibit("User message", user))
            .child(exhibit(
                "Message from another chat's agent",
                stack()
                    .child(sample_from_chat(None))
                    .child(sample_from_chat(Some("website"))),
            ))
            .child(exhibit(
                "Linked chats, one no longer shared",
                sample_linked(),
            ))
            .child(exhibit(
                "Pictures a tool saw, one and many",
                stack().child(sample_pictures(1)).child(sample_pictures(12)),
            ))
            .child(exhibit("Agent response, with code", reply))
            .child(exhibit(
                "Agent response, with charts and a table",
                transcript::agent_message(CHARTS),
            ))
            .child(exhibit("Notices", notices))
            .child(exhibit("What a step unfolds", steps))
            .child(exhibit("Attachments", attachments()))
            .child(exhibit("Error, with a way out", error))
            .child(exhibit("Limit, running down", retry))
            .child(exhibit("Composer (type and it enables)", composing))
            .child(exhibit(
                "Empty conversation",
                v_flex().h(px(160.)).child(transcript::empty_chat()),
            ))
    }
}

/// The ways agents draw charts, one drawing nothing reads, and a table.
const CHARTS: &str = include_str!("charts.md");

/// Previews of `count` pictures, opening in the viewer.
fn sample_pictures(count: usize) -> impl IntoElement {
    let pictures: Vec<_> = attached()
        .into_iter()
        .filter(|file| file.kind == AttachmentKind::Image)
        .map(|file| Picture::new(file.path))
        .cycle()
        .take(count)
        .collect();
    let all = pictures.clone();
    pictures::previews(
        format!("gallery-pictures-{count}"),
        pictures,
        move |at, window, cx| pictures::open(all.clone(), at, window, cx),
    )
}

fn attached() -> Vec<Attachment> {
    let samples = [
        // A real bundled image, so the preview shows.
        (
            "assets/brands/claude-color.png",
            "claude-color.png",
            "52 KB",
            AttachmentKind::Image,
        ),
        ("notes.txt", "notes.txt", "44 KB", AttachmentKind::Text),
    ];
    samples
        .into_iter()
        .map(|(path, name, detail, kind)| Attachment {
            // A debug build may start in any folder; the sample is in ours.
            path: if cfg!(debug_assertions) {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
            } else {
                PathBuf::from(path)
            },
            name: name.into(),
            detail: detail.into(),
            kind,
        })
        .collect()
}

fn attachments() -> Div {
    let remove: OnRemove = Rc::new(|_, _, _, _| {});
    h_flex()
        .flex_wrap()
        .gap(space::s2())
        .children(attached().iter().enumerate().map(|(at, attachment)| {
            let removal = Removal {
                at,
                words: "Remove attachment",
                icon: IconName::Close,
                on_remove: &remove,
            };
            attachment_card(attachment, Some(removal), None)
        }))
}

/// What an agent of another chat wrote, in this project or in `project`.
fn sample_from_chat(project: Option<&str>) -> impl IntoElement {
    let sender = Sender {
        agent: Some(if project.is_some() {
            HarnessKind::Codex
        } else {
            HarnessKind::Claude
        }),
        title: "Move sign-in to the new API".to_owned(),
        project: project.map(str::to_owned),
        conversation: Some("sample".to_owned()),
    };
    let message = "The endpoint now returns `expires_at` as Unix seconds. Two things changed:\n\n\
        - `refresh()` is async\n- the old header is gone\n\nCan you update the client?";
    let on_open: OnOpenChat = Rc::new(|_, _, _| {});
    from_chat_card(
        format!("gallery-from-{}", project.is_some()).into(),
        &sender,
        message,
        false,
        |_, _, _| {},
        &on_open,
        |_, _| {},
    )
}

/// A message with chats linked in it.
fn sample_linked() -> impl IntoElement {
    let line = |id: &str, kind, project, title| {
        let link = format!("openae://chat/{id}");
        sent::chat_line(&link, kind, project, title, false)
    };
    let lines = [
        line(
            "one",
            HarnessKind::Claude,
            None,
            "Move sign-in to the new API",
        ),
        line("two", HarnessKind::Codex, Some("website"), "Pricing page"),
    ];
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let text = sent::with_lists("Do it the way this chat did.", &[], &[], &lines);
    let chips = ChatChips {
        shared: Rc::new(["one".to_owned()].into()),
        ..ChatChips::none()
    };
    transcript::user_message("gallery-linked", &text, |_, _, _| {}, &chips, None)
}
