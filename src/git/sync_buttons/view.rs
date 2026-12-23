//! Drawing the buttons: at rest, while a run is going, and the menu of
//! explicit choices.

use crate::ui::Button;
use git::PullHow;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
};

use super::{OnBranch, SyncButtons};
use crate::ui::tokens;
use crate::ui::{self, color, radius, size, text, tight};
use crate::when;

impl Render for SyncButtons {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.remotes(cx).is_empty() {
            return div().into_any_element();
        }
        if let Some(run) = self.repo.read(cx).syncing().cloned() {
            return self.running(&run, cx);
        }
        let branch = self.on_branch(cx);
        let fetch = ui::icon_button("sync-fetch", Lucide::CloudDownload, self.fetch_tooltip(cx))
            .on_click(cx.listener(|this, _, _, cx| this.fetch(cx)));
        let mut row = h_flex()
            .flex_shrink_0()
            .gap(tight::XXS)
            .items_center()
            .child(fetch);
        let Some(OnBranch { name, upstream }) = branch else {
            return row.into_any_element();
        };
        match upstream {
            Some(upstream) => {
                let (ahead, behind) = upstream
                    .state
                    .map_or((0, 0), |state| (state.ahead, state.behind));
                let target = upstream.name.clone();
                let pull_tip: SharedString = match behind {
                    0 => format!("Pull from {target}"),
                    1 => format!("Pull 1 commit from {target}"),
                    n => format!("Pull {n} commits from {target}"),
                }
                .into();
                let push_tip: SharedString = match ahead {
                    0 => format!("Push to {target}"),
                    1 => format!("Push 1 commit to {target}"),
                    n => format!("Push {n} commits to {target}"),
                }
                .into();
                row = row
                    .child(
                        h_flex()
                            .h(tokens::git::SYNC_BUTTON)
                            .flex_shrink_0()
                            .items_center()
                            .rounded(radius::MD)
                            .border_1()
                            .border_color(color::border_subtle())
                            .bg(color::panel())
                            .overflow_hidden()
                            .child(
                                count_segment("sync-pull", Lucide::ArrowDown, behind, pull_tip)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.pull(PullHow::Config, cx)
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .w(size::hairline())
                                    .h(tokens::git::SYNC_DIVIDER)
                                    .bg(color::border_subtle()),
                            )
                            .child(
                                count_segment("sync-push", Lucide::ArrowUp, ahead, push_tip)
                                    .on_click(cx.listener(|this, _, _, cx| this.push(cx))),
                            ),
                    )
                    .child(self.more_menu(cx));
            }
            None => {
                let remote = self.publish_remote(cx).unwrap_or_default();
                row = row.child(
                    Button::new("sync-publish")
                        .icon(Lucide::CloudUpload)
                        .label("Publish")
                        .ghost()
                        .xsmall()
                        .tooltip(format!("Push {name} to {remote} and track it there"))
                        .on_click(cx.listener(|this, _, _, cx| this.push(cx))),
                );
            }
        }
        row.into_any_element()
    }
}

impl SyncButtons {
    /// The explicit choices: how to pull, and force push.
    fn more_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        ui::icon_menu_button("sync-more", Lucide::Ellipsis, "More", cx).dropdown_menu(
            move |menu, _, _| {
                let (merge, rebase, force) = (this.clone(), this.clone(), this.clone());
                menu.label("Pull")
                    .item(
                        PopupMenuItem::new("Pull with merge").on_click(move |_, _, cx| {
                            merge
                                .update(cx, |this, cx| this.pull(PullHow::Merge, cx))
                                .ok();
                        }),
                    )
                    .item(
                        PopupMenuItem::new("Pull with rebase").on_click(move |_, _, cx| {
                            rebase
                                .update(cx, |this, cx| this.pull(PullHow::Rebase, cx))
                                .ok();
                        }),
                    )
                    .separator()
                    .label("Push")
                    .item(
                        PopupMenuItem::new("Force push…").on_click(move |_, window, cx| {
                            force
                                .update(cx, |this, cx| this.force_push(window, cx))
                                .ok();
                        }),
                    )
            },
        )
    }
}

/// One half of the pull/push pill: the arrow, and the count when there is
/// one. Counts past 999 read `999+`, so the pill keeps its width.
fn count_segment(
    id: &'static str,
    icon: Lucide,
    count: usize,
    tooltip: SharedString,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let lit = count > 0;
    h_flex()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(tooltip.clone())
        .h_full()
        .px(tight::LG)
        .gap(tight::XS)
        .items_center()
        .flex_shrink_0()
        .cursor_pointer()
        .text_size(text::xs())
        .font_weight(FontWeight::MEDIUM)
        .text_color(if lit {
            color::text()
        } else {
            color::text_tertiary()
        })
        .hover(|segment| segment.bg(color::hover()).text_color(color::text()))
        .active(|segment| segment.bg(color::pressed()))
        .child(Icon::new(icon).size(size::icon_xs()))
        .when(lit, |segment| {
            segment.child(if count > 999 {
                "999+".to_owned()
            } else {
                count.to_string()
            })
        })
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
}

impl SyncButtons {
    pub(super) fn fetch_tooltip(&self, cx: &App) -> SharedString {
        match self.repo.read(cx).last_fetch() {
            None => "Fetch from the remotes".into(),
            Some(last) => {
                let seconds = last.at.elapsed().map_or(0, |since| {
                    i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
                });
                let when = when::ago(seconds);
                match &last.error {
                    Some(error) => format!("Fetch from the remotes\nFailed {when}: {error}").into(),
                    None => format!("Fetch from the remotes\nLast fetched {when}").into(),
                }
            }
        }
    }
}
