use super::*;
use crate::ui::tokens;

/// How often the times in the rows are looked at again.
const TIMES_GROW: Duration = Duration::from_secs(60);

impl Focusable for SessionList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SessionList {
    pub fn new(store: Entity<ChatStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search conversations"));
        let search_sub = cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = this.search.read(cx).value().to_string();
                cx.notify();
            }
        });
        let store_sub = cx.observe(&store, |_, _, cx| cx.notify());
        // A conversation opened anywhere (a row, its menu, a new chat)
        // becomes the selected row, and its section opens to show it.
        let opened_sub = cx.subscribe_in(&store, window, |this, _, event: &ChatEvent, _, cx| {
            if let ChatEvent::Opened {
                conversation_id, ..
            } = event
            {
                this.note_opened(conversation_id.clone(), cx);
            }
        });
        // "2m" becomes "3m" though nothing happened in a chat.
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TIMES_GROW).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            store,
            search,
            query: String::new(),
            focus: cx.focus_handle(),
            list_state: ListState::new(0, ListAlignment::Top, tokens::chat::LIST_AHEAD),
            entry_keys: Vec::new(),
            open_sections: HashSet::from([Section::Inactive, Section::Working]),
            reveal_generations: [0; Section::COUNT],
            reveal_starts: [None; Section::COUNT],
            close_generations: [0; Section::COUNT],
            close_starts: [None; Section::COUNT],
            closing_sections: HashSet::new(),
            active_id: None,
            working_list_state: ListState::new(0, ListAlignment::Top, tokens::chat::LIST_AHEAD),
            working_entry_keys: Vec::new(),
            trash_list_state: ListState::new(0, ListAlignment::Top, tokens::chat::LIST_AHEAD),
            trash_entry_keys: Vec::new(),
            done_list_state: ListState::new(0, ListAlignment::Top, tokens::chat::LIST_AHEAD),
            done_entry_keys: Vec::new(),
            provider_list_state: ListState::new(0, ListAlignment::Top, tokens::chat::LIST_AHEAD),
            provider_entry_keys: Vec::new(),
            hovered: None,
            open_agents: HashSet::new(),
            folding: HashSet::new(),
            menu: None,
            _clock: clock,
            _subscriptions: vec![search_sub, store_sub, opened_sub],
        }
    }

    /// Opens and folds the sections as in `other`, the list of the project
    /// this window showed before, so that they stay as the user left them.
    pub fn stand_like(&mut self, other: OpenSections) {
        self.open_sections = other.0;
    }

    pub fn sections(&self) -> OpenSections {
        OpenSections(self.open_sections.clone())
    }

    /// Whether a section's rows are listed: always while searching (so a
    /// match is never hidden inside a collapsed accordion).
    pub(super) fn section_open(&self, section: Section) -> bool {
        !self.query.trim().is_empty() || self.open_sections.contains(&section)
    }

    /// Opens a section and starts its rows' reveal animation.
    pub(super) fn open_section(&mut self, section: Section) {
        self.closing_sections.remove(&section);
        self.open_sections.insert(section);
        let ix = section.index();
        self.reveal_generations[ix] += 1;
        self.reveal_starts[ix] = Some(Instant::now());
    }

    /// Folds or unfolds one accordion section. Closing plays the same
    /// animation as opening, in reverse: the rows stay listed while
    /// they fold away, then retire once the animation has run.
    pub(super) fn toggle_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.open_sections.contains(&section) {
            self.open_sections.remove(&section);
            let ix = section.index();
            self.close_generations[ix] += 1;
            self.close_starts[ix] = Some(Instant::now());
            self.closing_sections.insert(section);
            cx.notify();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FOLD_SETTLE).await;
                this.update(cx, |this, cx| {
                    if this.closing_sections.remove(&section) {
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        } else {
            self.open_section(section);
            cx.notify();
        }
    }

    /// Marks `conversation_id` as the selected row and opens the section
    /// holding it.
    pub(super) fn note_opened(&mut self, conversation_id: String, cx: &mut Context<Self>) {
        self.active_id = Some(conversation_id.clone());
        let section = {
            let store = self.store.read(cx);
            store
                .conversations()
                .iter()
                .find(|row| row.record.id == conversation_id)
                .map(|row| section_of(&RowData::from_row(store, row, when::unix_now(), cx)))
        };
        if let Some(section) = section
            && !self.open_sections.contains(&section)
        {
            self.open_section(section);
        }
        cx.notify();
    }

    /// Marks the conversation whose tab the user turned to. Its section stays
    /// as it is: only opening a conversation unfolds one.
    pub fn turned_to(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if self.active_id.as_deref() != Some(conversation_id) {
            self.active_id = Some(conversation_id.to_owned());
            cx.notify();
        }
    }

    /// The reveal a row should play, if its section opened (or is
    /// closing) moments ago.
    pub(super) fn reveal_for(
        &self,
        section: Section,
        index: usize,
        count: usize,
    ) -> Option<Reveal> {
        let ix = section.index();
        if self.closing_sections.contains(&section) {
            let generation = self.close_generations[ix];
            let started = self.close_starts[ix]?;
            if generation == 0 || started.elapsed() >= REVEAL_WINDOW {
                return None;
            }
            return Some(Reveal {
                generation,
                index,
                count,
                reverse: section.reverse_reveal(),
                closing: true,
            });
        }
        let generation = self.reveal_generations[ix];
        let started = self.reveal_starts[ix]?;
        if generation == 0 || started.elapsed() >= REVEAL_WINDOW {
            return None;
        }
        Some(Reveal {
            generation,
            index,
            count,
            reverse: section.reverse_reveal(),
            closing: false,
        })
    }

    /// How a pinned section stands right now.
    fn fold(
        &self,
        section: Section,
        count: usize,
        asking: usize,
        unsent: usize,
        rows_height: f32,
    ) -> Fold {
        Fold {
            section,
            count,
            open: self.section_open(section),
            closing: self.closing_sections.contains(&section),
            asking,
            unsent,
            rows_height,
        }
    }

    /// Follows the pointer onto and off row `id`.
    pub(super) fn set_hovered(&mut self, id: &str, over: bool, cx: &mut Context<Self>) {
        if over {
            self.hovered = Some(id.to_owned());
        } else if self.hovered.as_deref() == Some(id) {
            self.hovered = None;
        } else {
            return;
        }
        cx.notify();
    }

    /// Unfolds a row's sub-agents, or folds them away. They stay drawn
    /// until the fold has closed over them.
    pub(super) fn toggle_agents(&mut self, id: &str, cx: &mut Context<Self>) {
        cx.notify();
        if !self.open_agents.remove(id) {
            self.folding.remove(id);
            self.open_agents.insert(id.to_owned());
            return;
        }
        self.folding.insert(id.to_owned());
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FOLD_SETTLE).await;
            this.update(cx, |this, cx| {
                if this.folding.remove(&id) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens the menu `build` fills, at `at`. Focus goes back to where it
    /// was when it closes.
    pub(super) fn open_menu(
        &mut self,
        at: Point<Pixels>,
        build: impl FnOnce(ActionMenu) -> ActionMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = window.focused(cx);
        let menu = cx.new(|cx| build(ActionMenu::new(cx)));
        menu.focus_handle(cx).focus(window, cx);
        let closed = cx.subscribe_in(
            &menu,
            window,
            move |this, _, _: &DismissEvent, window, cx| {
                this.menu = None;
                if let Some(before) = &before {
                    before.focus(window, cx);
                }
                cx.notify();
            },
        );
        self.menu = Some((at, menu, closed));
        cx.notify();
    }

    /// One pinned openAE section for the bottom stack (Working, Trash or Done):
    /// its own virtualized rows, four visible at a time.
    pub(super) fn pinned_openae_section(
        &mut self,
        section: Section,
        rows_data: Vec<RowData>,
        context: &RowContext,
    ) -> Option<AnyElement> {
        if rows_data.is_empty() {
            return None;
        }
        let count = rows_data.len();
        let asking = rows_data
            .iter()
            .filter(|row| face(row, context.now).state == State::NeedsInput)
            .count();
        let height = rows_data.iter().map(|row| context.height(row)).sum();
        let fold = self.fold(section, count, asking, unsent_in(&rows_data), height);
        let mut entries: Vec<SessionEntry> = Vec::new();
        if fold.shows_rows() {
            for (index, row) in rows_data.into_iter().enumerate() {
                let reveal = self.reveal_for(section, index, count);
                entries.push(SessionEntry::Card {
                    row: Box::new(row),
                    reveal,
                });
            }
        }
        let (list_state, keys, list_id) = match section {
            Section::Working => (
                &self.working_list_state,
                &mut self.working_entry_keys,
                "working-list-scroll",
            ),
            Section::Trash => (
                &self.trash_list_state,
                &mut self.trash_entry_keys,
                "trash-list-scroll",
            ),
            Section::Done => (
                &self.done_list_state,
                &mut self.done_entry_keys,
                "done-list-scroll",
            ),
            _ => unreachable!("pinned openAE sections are Working, Trash and Done"),
        };
        sync_list_keys(
            list_state,
            keys,
            entries.iter().map(SessionEntry::key).collect(),
        );
        Some(pinned_section(
            fold,
            entries,
            context,
            list_state.clone(),
            list_id,
        ))
    }

    /// The pinned provider section: discovered sessions that are not openAE
    /// sessions, four visible at a time in their own scrolling list.
    pub(super) fn pinned_external_section(
        &mut self,
        sessions: Vec<DiscoveredSessionRecord>,
        project: &str,
        context: &RowContext,
    ) -> Option<AnyElement> {
        if sessions.is_empty() {
            return None;
        }
        let section = Section::Provider;
        let count = sessions.len();
        let height = f32::from(size::chat_thread_row() + row_gap()) * count as f32;
        let fold = self.fold(section, count, 0, 0, height);
        let mut entries: Vec<SessionEntry> = Vec::new();
        if fold.shows_rows() {
            for (index, session) in sessions.into_iter().enumerate() {
                let reveal = self.reveal_for(section, index, count);
                entries.push(SessionEntry::External {
                    session: Box::new(session),
                    project: project.to_owned(),
                    reveal,
                });
            }
        }
        sync_list_keys(
            &self.provider_list_state,
            &mut self.provider_entry_keys,
            entries.iter().map(SessionEntry::key).collect(),
        );
        Some(pinned_section(
            fold,
            entries,
            context,
            self.provider_list_state.clone(),
            "provider-list-scroll",
        ))
    }

    pub(super) fn select_filter(&mut self, filter: SessionFilter, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            store.set_session_filter(filter, cx);
            if filter == SessionFilter::AllProviderSessions {
                store.refresh_discovery(cx);
            }
        });
        cx.notify();
    }

    /// Flips between openAE Sessions and All Provider Sessions with one click.
    pub(super) fn toggle_filter(&mut self, cx: &mut Context<Self>) {
        let next = match self.store.read(cx).filter() {
            SessionFilter::OpenAeSessions => SessionFilter::AllProviderSessions,
            SessionFilter::AllProviderSessions => SessionFilter::OpenAeSessions,
        };
        self.select_filter(next, cx);
    }

    pub(super) fn new_conversation(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.new_chat(cx));
    }

    pub(super) fn refresh_discovery(&mut self, cx: &mut Context<Self>) {
        self.store
            .update(cx, |store, cx| store.refresh_discovery(cx));
    }
}

/// A pinned section over `entries`.
fn pinned_section(
    fold: Fold,
    entries: Vec<SessionEntry>,
    context: &RowContext,
    list_state: ListState,
    list_id: &'static str,
) -> AnyElement {
    let rows = fold.shows_rows().then(|| {
        let context = context.clone();
        list(list_state.clone(), move |index, _, _| {
            entries.get(index).map_or_else(
                || div().into_any_element(),
                |entry| entry_row(entry, &context, false),
            )
        })
    });
    pinned_section_shell(context.list.clone(), fold, list_state, list_id, rows)
}

/// One entry of a list. Rows `grow` in the scrolling list as their section
/// opens; a pinned section grows as a whole.
pub(super) fn entry_row(entry: &SessionEntry, context: &RowContext, grow: bool) -> AnyElement {
    let lane = || v_flex().w_full().min_w_0().px(size::panel_inset());
    match entry {
        SessionEntry::Group {
            section,
            count,
            unsent,
            open,
        } => lane()
            .pt(space::s2())
            .pb(space::s1())
            .child(section_header(
                context.list.clone(),
                *section,
                *count,
                0,
                *unsent,
                *open,
            ))
            .into_any_element(),
        SessionEntry::Card { row, reveal } => reveal_wrap(
            lane().pb(row_gap()).child(cards::thread(context, row)),
            *reveal,
            grow.then(|| context.height(row)),
            format!("thread-reveal-{}-{}", row.id, reveal_key(*reveal)),
        ),
        SessionEntry::External {
            session,
            project,
            reveal,
        } => reveal_wrap(
            lane()
                .pb(row_gap())
                .child(cards::external(context, session, project)),
            *reveal,
            None,
            format!(
                "external-reveal-{}-{}-{}",
                session.provider_id,
                session.native_session_id,
                reveal_key(*reveal)
            ),
        ),
        SessionEntry::Empty { title, detail } => lane()
            .child(cards::empty_state(title, detail))
            .into_any_element(),
    }
}

/// Tells one opening or closing from the next.
fn reveal_key(reveal: Option<Reveal>) -> String {
    reveal.map_or_else(String::new, |reveal| {
        format!("{}-{}", reveal.generation, reveal.closing)
    })
}
