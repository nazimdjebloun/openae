//! Drawing the list from its [`Contents`].

use super::contents::Contents;
use super::*;
use crate::ui::tight;

impl Render for SessionList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = when::unix_now();
        let mut contents = Contents::read(self.store.read(cx), &self.query, now, cx);
        let context = RowContext {
            list: cx.entity().downgrade(),
            store: self.store.clone(),
            now,
            active_id: self.active_id.clone(),
            hovered: self.hovered.clone(),
            open_agents: self.open_agents.clone(),
            folding: self.folding.clone(),
        };
        let header = self.header(&contents, cx);
        let problems: Vec<AnyElement> = contents
            .problems
            .drain(..)
            .map(|problem| {
                let tint = if problem.failed {
                    color::danger()
                } else {
                    color::warning()
                };
                status_note(problem.id, problem.words, problem.detail, tint)
            })
            .collect();
        let scrolling = self.scrolling_sections(&mut contents, &context);
        let pinned = self.pinned_sections(&mut contents, &context);

        v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .child(header)
            .child(scrolling)
            // Under the list: an error arrives a moment after a project
            // switch, and above the list it would push every row down.
            .children(problems)
            .children(pinned)
            .children(
                self.menu
                    .as_ref()
                    .map(|(at, menu, _)| ui::menu_at(menu, *at, window)),
            )
    }
}

impl SessionList {
    /// The project's name with the actions beside it, the search field, and
    /// the button that says whose sessions are listed.
    fn header(&self, contents: &Contents, cx: &mut Context<Self>) -> Div {
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .overflow_hidden()
            .gap(space::s2())
            .px(size::panel_inset())
            .pt(space::s2())
            .pb(space::s1())
            .child(self.project_row(contents, cx))
            .child(ui::field_with(&self.search, cx, |input| {
                input.small().cleanable(true).prefix(
                    Icon::new(Lucide::Search)
                        .size(size::icon_xs())
                        .text_color(color::text_tertiary()),
                )
            }))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .child(self.filter_button(contents.filter, cx)),
            )
    }

    fn project_row(&self, contents: &Contents, cx: &mut Context<Self>) -> Div {
        let root = contents.root.clone();
        h_flex()
            .w_full()
            .min_w_0()
            .gap(space::s1())
            .items_center()
            .px(space::s1())
            .overflow_hidden()
            .child(
                Icon::new(Lucide::Folder)
                    .size(size::icon_xs())
                    .text_color(color::text_tertiary()),
            )
            .child(
                div()
                    .id("session-project-name")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::xs())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color::text_secondary())
                    .child(contents.project.clone())
                    .tooltip(move |window, cx| Tooltip::new(root.clone()).build(window, cx)),
            )
            .children(
                (contents.filter == SessionFilter::AllProviderSessions)
                    .then(|| self.refresh_button(contents.connecting, cx)),
            )
            .child(
                ui::icon_button("new-chat", Lucide::Plus, "New conversation")
                    .on_click(cx.listener(|this, _, _, cx| this.new_conversation(cx))),
            )
    }

    /// Asks the providers for their sessions again. While they are asked, a
    /// spinner takes its place: a line of its own would push the list down
    /// and let it jump back, on every switch to a project whose providers are
    /// not running yet.
    fn refresh_button(&self, connecting: bool, cx: &mut Context<Self>) -> AnyElement {
        if !connecting {
            return ui::icon_button(
                "refresh-discovery",
                Lucide::RefreshCw,
                "Refresh provider sessions",
            )
            .on_click(cx.listener(|this, _, _, cx| this.refresh_discovery(cx)))
            .into_any_element();
        }
        div()
            .id("discovery-connecting")
            .flex_shrink_0()
            .size(size::icon_button())
            .flex()
            .items_center()
            .justify_center()
            .child(glyph(
                "discovery-connecting-mark",
                Glyph::Spin,
                13.,
                color::accent(),
            ))
            .tooltip(|window, cx| {
                Tooltip::new("Looking for sessions in your providers…").build(window, cx)
            })
            .into_any_element()
    }

    /// Says whose sessions are listed, and switches to the others.
    fn filter_button(
        &self,
        filter: SessionFilter,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (label, tooltip, icon) = match filter {
            SessionFilter::AllProviderSessions => (
                "All Provider Sessions",
                "Switch to openAE Sessions",
                Lucide::ListFilter,
            ),
            SessionFilter::OpenAeSessions => (
                "openAE Sessions",
                "Switch to All Provider Sessions",
                Lucide::MessageSquare,
            ),
        };
        h_flex()
            .id("session-filter-toggle")
            .role(Role::Button)
            .aria_label(tooltip)
            .test_support()
            .w_full()
            .min_w_0()
            .h(size::segment() + tight::SM)
            .px(space::s2())
            .gap(space::s2())
            .items_center()
            .rounded(radius::MD)
            .bg(color::group())
            .cursor_pointer()
            .hover(|button| button.bg(color::hover()))
            .active(|button| button.bg(color::pressed()))
            .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_filter(cx)))
            .child(
                Icon::new(icon)
                    .size(size::icon_xs())
                    .flex_shrink_0()
                    .text_color(color::text_secondary()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::xs())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color::text_secondary())
                    .child(label),
            )
            .child(
                Icon::new(Lucide::ArrowLeftRight)
                    .size(size::icon_xs())
                    .flex_shrink_0()
                    .text_color(color::text_tertiary()),
            )
    }

    /// The sections that scroll, top to bottom: Inactive, Snoozed, Archived.
    /// Their headers and rows share one virtualized list, which says so when
    /// there is nothing in any section at all.
    fn scrolling_sections(&mut self, contents: &mut Contents, context: &RowContext) -> Div {
        let mut entries: Vec<SessionEntry> = Vec::new();
        if contents.is_empty() {
            let (title, detail) = contents.nothing_here();
            entries.push(SessionEntry::Empty {
                title: title.to_owned(),
                detail: detail.to_owned(),
            });
        }
        for section in [Section::Inactive, Section::Snoozed, Section::Archived] {
            let rows = contents.take(section);
            if rows.is_empty() {
                continue;
            }
            let count = rows.len();
            let open = self.section_open(section);
            entries.push(SessionEntry::Group {
                section,
                count,
                unsent: unsent_in(&rows),
                open,
            });
            // Rows stay listed while a close animation folds them away.
            if open || self.closing_sections.contains(&section) {
                for (index, row) in rows.into_iter().enumerate() {
                    entries.push(SessionEntry::Card {
                        row: Box::new(row),
                        reveal: self.reveal_for(section, index, count),
                    });
                }
            }
        }
        let keys: Vec<String> = entries.iter().map(SessionEntry::key).collect();
        sync_list_keys(&self.list_state, &mut self.entry_keys, keys);
        let context = context.clone();
        let rows = list(self.list_state.clone(), move |index, _, _| {
            entries.get(index).map_or_else(
                || div().into_any_element(),
                |entry| entry_row(entry, &context, true),
            )
        });
        let pan_handle = self.list_state.clone();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .overflow_hidden()
            .child(
                div()
                    .id("session-list-scroll")
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .pb(space::s2())
                    .on_mouse_down(
                        gpui_kit::MouseButton::Middle,
                        move |event: &gpui_kit::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            ui::scroll_pan::begin(event, &pan_handle, window);
                        },
                    )
                    .child(rows.size_full())
                    .vertical_scrollbar(&self.list_state),
            )
    }

    /// The sections pinned under the scrolling ones: Working first (open by
    /// default), then Trash, then Done right above the provider sessions.
    /// Each grows upward from the bottom when opened.
    fn pinned_sections(&mut self, contents: &mut Contents, context: &RowContext) -> Option<Div> {
        let mut sections: Vec<AnyElement> = Vec::new();
        for section in [Section::Working, Section::Trash, Section::Done] {
            let rows = contents.take(section);
            sections.extend(self.pinned_openae_section(section, rows, context));
        }
        let external = std::mem::take(&mut contents.external);
        sections.extend(self.pinned_external_section(external, &contents.project, context));
        (!sections.is_empty()).then(|| {
            // Their headers keep the same distance to the card's edge on the
            // left, on the right and below, where the fill under the pointer
            // shows it.
            v_flex()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .gap(size::row_gap())
                .pt(space::s2())
                .pb(size::panel_inset())
                .children(sections)
        })
    }
}
