//! The rows: an openAE thread with its sub-agents folded under it, and a
//! session found in a provider.
//!
//! Its providers lead a row; under the title is what the thread does, its
//! state in front of it, and the right edge has the time over the sub-agents.
//! Only rows that want something or have work going on are colored.

use gpui_kit::{MouseButton, MouseDownEvent};

use crate::ui::glyph::{Board, board, resting, snap};

use super::*;

mod actions;
mod agents;
mod avatar;
mod frame;
mod status;

use crate::ui::tight;
use actions::{more_button, quick_actions};
use agents::{AGENT_LINE, AGENTS_FOOT, agent_line, agents_pill, listed, more_line};
use avatar::{AVATAR, avatar, found};
use frame::{frame, time_mark, title_line};
use status::{state_words, wash};

/// What every row needs from the list it is in.
#[derive(Clone)]
pub(super) struct RowContext {
    pub(super) list: WeakEntity<SessionList>,
    pub(super) store: Entity<ChatStore>,
    pub(super) now: i64,
    pub(super) active_id: Option<String>,
    /// The row under the pointer.
    pub(super) hovered: Option<String>,
    /// Rows whose sub-agents show, and rows folding them away.
    pub(super) open_agents: HashSet<String>,
    pub(super) folding: HashSet<String>,
}

impl RowContext {
    /// The height a row takes at rest, its sub-agents and the gap under it
    /// included.
    pub(super) fn height(&self, row: &RowData) -> f32 {
        f32::from(size::chat_thread_row() + row_gap()) + self.agents_height(row)
    }

    fn agents_height(&self, row: &RowData) -> f32 {
        if self.open_agents.contains(&row.id) && !row.agents.is_empty() {
            AGENT_LINE * listed(row.agents.len()).1 as f32 + AGENTS_FOOT
        } else {
            0.
        }
    }

    /// Runs `act` on the store for a click on row `id`.
    fn on_store(
        &self,
        id: &str,
        act: impl Fn(&mut ChatStore, &str, &mut Context<ChatStore>) + 'static,
    ) -> impl Fn(&mut App) + 'static {
        let (store, id) = (self.store.clone(), id.to_owned());
        move |cx| store.update(cx, |store, cx| act(store, &id, cx))
    }
}

/// The space between two rows.
pub(super) fn row_gap() -> Pixels {
    space::s1()
}

/// One openAE thread: its row, and its sub-agents folded under it.
pub(super) fn thread(context: &RowContext, row: &RowData) -> AnyElement {
    // The line the sub-agents hang from is under the middle of the avatar.
    let spine = space::s2() + px(AVATAR / 2.);
    let count = row.agents.len();
    let (shown, lines_high) = listed(count);
    let open = context.open_agents.contains(&row.id);
    let lines = (open || context.folding.contains(&row.id)).then(|| {
        v_flex()
            .relative()
            .w_full()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(spine)
                    .h(px(
                        (AGENT_LINE * lines_high as f32 - AGENT_LINE / 2.).max(0.)
                    ))
                    .w(size::hairline())
                    .bg(color::border()),
            )
            .children(
                row.agents[..shown]
                    .iter()
                    .enumerate()
                    .map(|(ix, agent)| agent_line(context, &row.id, ix, agent, spine)),
            )
            .children((shown < count).then(|| more_line(context, &row.id, count - shown, spine)))
    });
    v_flex()
        .w_full()
        .min_w_0()
        .child(thread_row(context, row))
        .child(
            div()
                .w_full()
                .overflow_hidden()
                .children(lines)
                .with_spring(
                    SharedString::from(format!("agents-fold-{}", row.id)),
                    snap(context.agents_height(row)).with_epsilon(0.05),
                    |fold, height| fold.h(px(height.max(0.))),
                ),
        )
        .into_any_element()
}

fn thread_row(context: &RowContext, row: &RowData) -> AnyElement {
    let now = context.now;
    let mut face = face(row, now);
    let state = face.state;
    // Changes when the state does, so its entrance plays then.
    let key = format!("{}-{state:?}", row.id);
    let hovered = context.hovered.as_deref() == Some(row.id.as_str());
    // The question stays readable while it is being answered: its buttons
    // take the count's place.
    let answering = hovered && row.asks.is_some();
    let filed = row.deleted_at.is_some() || row.archived_at.is_some() || row.done_at.is_some();
    let dimmed = filed || matches!(state, State::Snoozed | State::Interrupted);

    // The avatar already says which provider it is.
    if state == State::Rest
        && let Some(model) = &row.model
    {
        face.words.clone_from(model);
    }

    // A permission has its key and a draft its pencil; every other state,
    // working included, is on the board, solid like a failure's cross.
    let mark = if face.glyph == Glyph::Permission {
        glyph(
            SharedString::from(format!("thread-glyph-{key}-{}", face.glyph.key())),
            face.glyph,
            12.,
            face.tint,
        )
    } else if state == State::Draft {
        resting(face.glyph, 12., face.tint).into_any_element()
    } else {
        let id = SharedString::from(format!("thread-board-{}", row.id));
        board(id, as_board(state), 12.).into_any_element()
    };
    let quiet_for = (now - row.last_activity).max(0);
    let time = match face.since {
        Some(since) => when::elapsed((now - since).max(0)),
        None => thread_time(quiet_for),
    };
    let first = h_flex()
        .child(title_line(
            format!("conversation-title-{}", row.id),
            row.title.clone(),
            row.title.clone(),
            dimmed,
        ))
        .child(if hovered {
            more_button(context, row)
        } else {
            time_mark(
                format!("conversation-time-{}", row.id),
                time,
                when::ago(quiet_for),
            )
            .into_any_element()
        });

    let agents = row.agents.len();
    let second = h_flex()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(tight::LG)
                .items_center()
                .child(mark)
                .child(state_words(row, &face, &key)),
        )
        // At rest the words say so.
        .children((row.unsent && state != State::Draft && !hovered).then(unsent_mark))
        .children(
            row.worktree
                .as_ref()
                .map(|name| worktree_mark(name.clone())),
        )
        .children(
            hovered
                .then(|| quick_actions(context, row, state))
                .flatten(),
        )
        .children((agents > 0 && !answering).then(|| agents_pill(context, &row.id, agents)));

    let open = context.on_store(&row.id, |store, id, cx| store.open_conversation(id, cx));
    let (hover_list, hover_id) = (context.list.clone(), row.id.clone());
    let menu_list = context.list.clone();
    let menu = RowMenu::new(&context.store, row);
    let mut spoken = format!("{}, {}", row.title, face.words);
    if row.unsent && state != State::Draft {
        spoken.push_str(", unsent message");
    }
    if let Some(name) = &row.worktree {
        spoken.push_str(&format!(", in {name}"));
    }
    frame(
        format!("conversation-{}", row.id),
        spoken,
        context.active_id.as_deref() == Some(row.id.as_str()),
        wash(&face, &key),
        avatar(row, if filed { 0.6 } else { 1. }),
        first,
        second,
    )
    .on_hover(move |over, _, cx| {
        hover_list
            .update(cx, |list, cx| list.set_hovered(&hover_id, *over, cx))
            .ok();
    })
    .on_click(move |_, _, cx| open(cx))
    .on_mouse_down(
        MouseButton::Right,
        move |event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            let menu = menu.clone();
            menu_list
                .update(cx, |list, cx| {
                    list.open_menu(event.position, move |to| menu.build(to), window, cx);
                })
                .ok();
        },
    )
    .into_any_element()
}

/// Says that something waits in the thread's composer, beside what it does.
fn unsent_mark() -> Div {
    div()
        .flex_shrink_0()
        .text_color(color::draft())
        .child("Unsent")
}

/// The worktree a thread works in, on the right of its second line.
fn worktree_mark(name: SharedString) -> impl IntoElement {
    h_flex()
        .flex_shrink_0()
        .max_w(relative(0.5))
        .min_w_0()
        .gap(tight::SM)
        .items_center()
        .text_color(color::text_tertiary())
        .child(
            Icon::new(Lucide::FolderGit2)
                .size(size::icon_xs())
                .flex_shrink_0(),
        )
        .child(div().min_w_0().truncate().child(name))
}

/// The board that stands for `state`.
fn as_board(state: State) -> Board {
    match state {
        State::Working => Board::Working,
        State::Retrying => Board::Retrying,
        State::Waiting => Board::Waiting,
        State::NeedsInput => Board::Asking,
        State::Limit => Board::Limit,
        State::Failed => Board::Failed,
        State::Queued => Board::Queued,
        State::Done => Board::Done,
        State::Interrupted => Board::Stopped,
        State::Snoozed | State::Draft | State::Rest => Board::Idle,
    }
}

/// One session found in a provider that openAE doesn't hold yet: the same row,
/// with its provider, model and project under the title.
pub(super) fn external(
    context: &RowContext,
    session: &DiscoveredSessionRecord,
    project: &str,
) -> AnyElement {
    let kind = HarnessKind::from_id(&session.provider_id);
    let provider = kind.map_or_else(
        || session.provider_id.clone(),
        |kind| kind.label().to_owned(),
    );
    let updated = session
        .updated_unix
        .map_or(session.discovered_at, |unix| unix as i64);
    let quiet_for = (context.now - updated).max(0);
    let title = if session.title.trim().is_empty() {
        "Untitled session".to_owned()
    } else {
        session.title.clone()
    };
    let model = session
        .model
        .as_ref()
        .map(model_label)
        .filter(|label| !label.is_empty());
    let about = match model {
        Some(model) => format!("{provider} · {model} · {project}"),
        None => format!("{provider} · {project}"),
    };
    let native = session.native_session_id.clone();
    let menu_title = title.clone();
    let first = h_flex()
        .child(title_line(
            format!("external-title-{native}"),
            title.clone(),
            format!("{title} · {about}"),
            false,
        ))
        .child(time_mark(
            format!("external-time-{native}"),
            thread_time(quiet_for),
            when::ago(quiet_for),
        ));
    let second = h_flex().child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(color::text_tertiary())
            .child(about),
    );
    let adopt = {
        let (store, session) = (context.store.clone(), session.clone());
        move |cx: &mut App| {
            let session = session.clone();
            store.update(cx, |store, cx| store.adopt_external_session(session, cx));
        }
    };
    let adopt_from_menu = adopt.clone();
    let list = context.list.clone();
    frame(
        format!("external-session-{}-{native}", session.provider_id),
        title,
        false,
        None,
        found(kind),
        first,
        second,
    )
    .on_click(move |_, _, cx| adopt(cx))
    .on_mouse_down(
        MouseButton::Right,
        move |event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            let adopt = adopt_from_menu.clone();
            let native = native.clone();
            let title = menu_title.clone();
            list.update(cx, |list, cx| {
                list.open_menu(
                    event.position,
                    move |menu| {
                        let native = native.clone();
                        let title = title.clone();
                        menu.action(Lucide::MessageSquare, "Open in openAE", move |_, cx| {
                            adopt(cx)
                        })
                        .rule()
                        .action(Lucide::Copy, "Copy session ID", move |_, cx| {
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                native.clone(),
                            ));
                        })
                        .action(
                            Lucide::Copy,
                            "Copy title",
                            move |_, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                    title.clone(),
                                ));
                            },
                        )
                    },
                    window,
                    cx,
                );
            })
            .ok();
        },
    )
    .into_any_element()
}

/// What the list says when it has no rows. A title that ends in `…` is
/// something still going on.
pub(super) fn empty_state(title: &str, detail: &str) -> AnyElement {
    let title = if title.ends_with('…') {
        ongoing(title.to_owned(), color::text_tertiary())
    } else {
        div()
            .text_color(color::text_secondary())
            .child(title.to_owned())
            .into_any_element()
    };
    v_flex()
        .w_full()
        .min_w_0()
        .px(space::s4())
        .pt(space::s6())
        .gap(space::s1())
        .items_center()
        .text_center()
        .child(
            div()
                .text_size(text::sm())
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .child(
            div()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(detail.to_owned()),
        )
        .into_any_element()
}
