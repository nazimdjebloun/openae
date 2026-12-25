//! What the panel's two pages share: what they know, and sections that fold.

use std::collections::HashSet;
use std::path::PathBuf;

use gpui_kit::{Role, ScrollHandle, WeakEntity, Window};

use super::super::*;
use super::overview::Filter;

/// Everything a page needs besides the activities.
pub(super) struct Page {
    pub(super) view: WeakEntity<ChatPanel>,
    pub(super) now: i64,
    pub(super) filter: Filter,
    pub(super) flipped: HashSet<SharedString>,
    /// Where the list of what is over is scrolled to.
    pub(super) over: ScrollHandle,
    /// The project's folder, which files are named from.
    pub(super) root: PathBuf,
    /// How tall the chat's tab is.
    pub(super) tall: Pixels,
    pub(super) console: ScrollHandle,
}

/// The title a part of a page folds under.
pub(super) struct Section {
    key: &'static str,
    title: &'static str,
    count: Option<usize>,
    starts_open: bool,
    action: Option<AnyElement>,
}

impl Section {
    pub(super) fn new(key: &'static str, title: &'static str) -> Self {
        Self {
            key,
            title,
            count: None,
            starts_open: true,
            action: None,
        }
    }

    pub(super) fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }

    pub(super) fn starts_open(mut self, open: bool) -> Self {
        self.starts_open = open;
        self
    }

    /// A button at the end of the title's line.
    pub(super) fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl Page {
    /// Runs `act` on the chat for a click.
    pub(super) fn on_view(
        &self,
        act: impl Fn(&mut ChatPanel, &mut Context<ChatPanel>) + 'static,
    ) -> impl Fn(&mut App) + 'static {
        let view = self.view.clone();
        move |cx| {
            view.update(cx, |view, cx| act(view, cx)).ok();
        }
    }

    /// Whether what `key` folds shows, given how it starts.
    pub(super) fn is_open(&self, key: &str, starts_open: bool) -> bool {
        starts_open != self.flipped.contains(key)
    }

    /// `body`, folding under its title.
    pub(super) fn section(
        &self,
        section: Section,
        window: &mut Window,
        cx: &mut App,
        body: impl FnOnce(&mut Window, &mut App) -> AnyElement,
    ) -> AnyElement {
        let Section {
            key, title, count, ..
        } = section;
        let open = self.is_open(key, section.starts_open);
        let flip = self.on_view(move |view, cx| view.flip_section(key, cx));
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .child(
                h_flex()
                    .id(SharedString::from(format!("activity-section-{key}")))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(title)
                    .aria_expanded(open)
                    .tab_index(0)
                    .w_full()
                    .h(size::control())
                    .px(space::s2())
                    .gap(space::s2())
                    .items_center()
                    .rounded(radius::MD)
                    .cursor_pointer()
                    .hover(|row| row.bg(color::hover()))
                    .active(|row| row.bg(color::pressed()))
                    .focus_visible(|row| row.bg(color::selected()))
                    .on_click(move |_, _, cx| flip(cx))
                    .child(ui::chevron(
                        SharedString::from(format!("activity-chevron-{key}")),
                        open,
                    ))
                    .child(
                        div()
                            .text_size(text::xs())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text_secondary())
                            .child(title),
                    )
                    .children(count.map(|count| ui::count_pill(count, color::text_secondary())))
                    .child(div().flex_1())
                    .children(section.action),
            )
            .child(ui::unfold(
                format!("activity-body-{key}"),
                open,
                window,
                cx,
                body,
            ))
            .into_any_element()
    }
}
