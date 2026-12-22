use super::*;

impl Render for SessionList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = when::unix_now();
        let query = self.query.trim().to_lowercase();
        let matches = |title: &str| query.is_empty() || title.to_lowercase().contains(&query);

        // Gather owned display data while the store is borrowed immutably.
        let (filter, project, connecting_any, provider_errors, unsupported, all_rows, external) = {
            let store = self.store.read(cx);
            let filter = store.filter();
            let project = store.project_name();
            let connecting_any = HarnessKind::ALL
                .into_iter()
                .any(|kind| store.connecting_provider(kind));
            let provider_errors = store.errors();
            let unsupported: Vec<HarnessKind> = store.unsupported_discovery().collect();
            let all_rows: Vec<RowData> = store
                .conversations()
                .iter()
                .map(|row| RowData::from_row(store, row, now))
                .collect();
            let external = store.external_sessions().to_vec();
            (
                filter,
                project,
                connecting_any,
                provider_errors,
                unsupported,
                all_rows,
                external,
            )
        };
        let active_kind = self.store.read(cx).default_provider();
        // Partition openAE conversations into their sections.
        let mut inactive: Vec<RowData> = Vec::new();
        let mut working: Vec<RowData> = Vec::new();
        let mut snoozed: Vec<RowData> = Vec::new();
        let mut archived: Vec<RowData> = Vec::new();
        let mut done: Vec<RowData> = Vec::new();
        let mut trash: Vec<RowData> = Vec::new();
        for row in all_rows {
            if !matches(&row.title) {
                continue;
            }
            match section_of(&row) {
                Section::Inactive => inactive.push(row),
                Section::Working => working.push(row),
                Section::Snoozed => snoozed.push(row),
                Section::Archived => archived.push(row),
                Section::Done => done.push(row),
                Section::Trash => trash.push(row),
                Section::Provider => {}
            }
        }
        let by_activity = |a: &RowData, b: &RowData| {
            b.last_activity
                .cmp(&a.last_activity)
                .then_with(|| b.id.cmp(&a.id))
        };
        working.sort_by(|a, b| {
            let a_start = a
                .execution
                .as_ref()
                .and_then(|execution| execution.started_at.or(Some(execution.created_at)))
                .unwrap_or(a.last_activity);
            let b_start = b
                .execution
                .as_ref()
                .and_then(|execution| execution.started_at.or(Some(execution.created_at)))
                .unwrap_or(b.last_activity);
            b_start.cmp(&a_start).then_with(|| a.id.cmp(&b.id))
        });
        inactive.sort_by(by_activity);
        snoozed.sort_by(by_activity);
        archived.sort_by(|a, b| {
            b.archived_at
                .unwrap_or(0)
                .cmp(&a.archived_at.unwrap_or(0))
                .then_with(|| by_activity(a, b))
        });
        trash.sort_by(|a, b| {
            b.deleted_at
                .unwrap_or(0)
                .cmp(&a.deleted_at.unwrap_or(0))
                .then_with(|| by_activity(a, b))
        });
        done.sort_by(|a, b| {
            b.done_at
                .unwrap_or(0)
                .cmp(&a.done_at.unwrap_or(0))
                .then_with(|| by_activity(a, b))
        });
        let external_visible: Vec<DiscoveredSessionRecord> =
            if filter == SessionFilter::AllProviderSessions {
                external
                    .into_iter()
                    .filter(|session| matches(&session.title))
                    .collect()
            } else {
                Vec::new()
            };

        // Header: workspace identity, new conversation, discovery refresh,
        // search and a single button toggling the session filter.
        // (kept above the scroll area, with its own bounded width)
        let mut identity_row = h_flex()
            .w_full()
            .min_w_0()
            .gap(space::s1())
            .items_center()
            .px(space::s1())
            .overflow_hidden()
            .child(
                Icon::new(Lucide::Folder)
                    .size(px(12.))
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
                    .child(project.clone())
                    .tooltip({
                        let root = self.store.read(cx).root().display().to_string();
                        move |window, cx| Tooltip::new(root.clone()).build(window, cx)
                    }),
            );
        if filter == SessionFilter::AllProviderSessions {
            // Connecting shows in the refresh button's own place: a line of
            // its own would push the list down and let it jump back, on every
            // switch to a project whose providers are not running yet.
            identity_row = identity_row.child(if connecting_any {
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
            } else {
                ui::icon_button(
                    "refresh-discovery",
                    Lucide::RefreshCw,
                    "Refresh provider sessions",
                )
                .on_click(cx.listener(|this, _, _, cx| this.refresh_discovery(cx)))
                .into_any_element()
            });
        }
        identity_row = identity_row.child(
            ui::icon_button("new-chat", Lucide::Plus, "New conversation")
                .on_click(cx.listener(|this, _, _, cx| this.new_conversation(cx))),
        );

        let filter_label: SharedString = if filter == SessionFilter::AllProviderSessions {
            "All Provider Sessions".into()
        } else {
            "openAE Sessions".into()
        };
        let filter_tooltip: SharedString = if filter == SessionFilter::AllProviderSessions {
            "Switch to openAE Sessions".into()
        } else {
            "Switch to All Provider Sessions".into()
        };
        let filter_icon = if filter == SessionFilter::AllProviderSessions {
            Lucide::ListFilter
        } else {
            Lucide::MessageSquare
        };
        let filter_toggle = h_flex()
            .id("session-filter-toggle")
            .role(Role::Button)
            .aria_label(filter_tooltip.clone())
            .test_support()
            .w_full()
            .min_w_0()
            .h(size::segment() + px(4.))
            .px(space::s2())
            .gap(space::s2())
            .items_center()
            .rounded(radius::MD)
            .bg(color::group())
            .cursor_pointer()
            .hover(|button| button.bg(color::hover()))
            .active(|button| button.bg(color::pressed()))
            .tooltip({
                let tip = filter_tooltip.clone();
                move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_filter(cx)))
            .child(
                Icon::new(filter_icon)
                    .size(px(12.))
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
                    .child(filter_label),
            )
            .child(
                Icon::new(Lucide::ArrowLeftRight)
                    .size(px(12.))
                    .flex_shrink_0()
                    .text_color(color::text_tertiary()),
            );

        let header = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .overflow_hidden()
            .gap(space::s2())
            .px(space::s2())
            .pt(space::s2())
            .pb(space::s1())
            .child(identity_row)
            .child(ui::field_with(&self.search, cx, |input| {
                input.small().cleanable(true).prefix(
                    Icon::new(Lucide::Search)
                        .size(px(12.))
                        .text_color(color::text_tertiary()),
                )
            }))
            .child(div().w_full().min_w_0().child(filter_toggle));

        // Discovery / connection errors.
        let mut notes: Vec<AnyElement> = Vec::new();
        let friendly_error = |error: &str| {
            let category = agent::events::classify_error(error, None);
            crate::chat::ui::transcript::error_copy(category).0
        };
        if filter == SessionFilter::OpenAeSessions {
            if let Some(error) = self.store.read(cx).connect_error() {
                notes.push(status_note(
                    "chat-error",
                    format!("{}: {}", active_kind.label(), friendly_error(&error)),
                    error.to_string(),
                    color::danger(),
                ));
            }
        } else {
            for kind in unsupported {
                let message = format!("{} doesn't support session discovery", kind.label());
                notes.push(status_note(
                    format!("discovery-unsupported-{}", kind.id()),
                    message.clone(),
                    message,
                    color::warning(),
                ));
            }
            for (kind, error) in provider_errors {
                notes.push(status_note(
                    format!("discovery-error-{}", kind.id()),
                    format!("{}: {}", kind.label(), friendly_error(&error)),
                    error.to_string(),
                    color::danger(),
                ));
            }
        }

        // Build the flat virtualized row list: section headers, thread
        // rows, or one empty state. The scrolling sections run top to
        // bottom: Inactive, Snoozed, Archived. Working, Trash and the
        // provider sessions live in the pinned stack at the bottom
        // (built below); they still count here so the empty state only
        // shows when there is nothing at all. A section's rows are
        // listed only while it is open.
        let visible_cards = inactive.len()
            + working.len()
            + snoozed.len()
            + archived.len()
            + done.len()
            + trash.len()
            + external_visible.len();
        let mut entries: Vec<SessionEntry> = Vec::new();
        for (section, rows) in [
            (Section::Inactive, inactive),
            (Section::Snoozed, snoozed),
            (Section::Archived, archived),
        ] {
            if rows.is_empty() {
                continue;
            }
            let count = rows.len();
            let open = self.section_open(section);
            entries.push(SessionEntry::Group {
                section,
                count,
                open,
            });
            // Rows stay listed while a close animation folds them away.
            if open || self.closing_sections.contains(&section) {
                for (index, row) in rows.into_iter().enumerate() {
                    // The bare row id doubles as the reveal animation key.
                    let reveal = self.reveal_for(section, index, count);
                    entries.push(SessionEntry::Card {
                        row: Box::new(row),
                        reveal,
                    });
                }
            }
        }
        if visible_cards == 0 {
            let (title, detail) = if !query.is_empty() {
                (
                    "No conversations match your search",
                    "Try a different title or clear the search.",
                )
            } else if filter == SessionFilter::AllProviderSessions && connecting_any {
                (
                    "Looking for provider sessions…",
                    "Checking the providers connected to this project.",
                )
            } else if filter == SessionFilter::AllProviderSessions {
                (
                    "No provider sessions found",
                    "Start a session in a provider for this project, or refresh discovery.",
                )
            } else {
                (
                    "No conversations yet",
                    "Start a new conversation with the + button above.",
                )
            };
            entries.push(SessionEntry::Empty {
                title: title.to_owned(),
                detail: detail.to_owned(),
            });
        }

        let keys: Vec<String> = entries.iter().map(SessionEntry::key).collect();
        sync_list_keys(&self.list_state, &mut self.entry_keys, keys);
        let context = RowContext {
            list: cx.entity().downgrade(),
            store: self.store.clone(),
            now,
            active_id: self.active_id.clone(),
            hovered: self.hovered.clone(),
            open_agents: self.open_agents.clone(),
            folding: self.folding.clone(),
        };
        // Rows hug the sidebar's left edge (4px in) and stop 1px short of
        // the scrollbar thumb on the right.
        let insets = Insets {
            left: px(4.),
            right: row_inset_right(),
        };
        let rows = {
            let context = context.clone();
            list(self.list_state.clone(), move |index, _, _| {
                entries.get(index).map_or_else(
                    || div().into_any_element(),
                    |entry| entry_row(entry, &context, insets, true),
                )
            })
        };
        let list_state = self.list_state.clone();

        // The pinned bottom stack, below the scroll list (never in the
        // middle of it): Working threads first (open by default), then
        // Trash, then Done right above the provider sessions.
        // Each grows upward from the bottom when opened.
        let mut pinned_sections: Vec<AnyElement> = Vec::new();
        for (section, rows) in [
            (Section::Working, working),
            (Section::Trash, trash),
            (Section::Done, done),
        ] {
            pinned_sections.extend(self.pinned_openae_section(section, rows, &context, insets));
        }
        pinned_sections.extend(self.pinned_external_section(
            external_visible,
            &project,
            &context,
            insets,
        ));
        let pinned_stack: Option<AnyElement> = (!pinned_sections.is_empty()).then(|| {
            v_flex()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .children(pinned_sections)
                .into_any_element()
        });

        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .overflow_hidden()
            .child(header)
            .child(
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
                            .child(rows.size_full())
                            .vertical_scrollbar(&list_state),
                    ),
            )
            // Under the list: an error arrives a moment after a project
            // switch, and above the list it would push every row down.
            .children(notes)
            .children(pinned_stack)
            .children(
                self.menu
                    .as_ref()
                    .map(|(at, menu, _)| ui::menu_at(menu, *at, window)),
            )
    }
}
