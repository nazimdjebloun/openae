//! What a row offers under the pointer: its menu, and the next thing one does
//! with a thread in its state.

use agent::events::PermissionDecision;
use gpui_kit::ease_out_quint;

use super::super::*;
use super::RowContext;
use super::frame::row_button;
use crate::ui::glyph::once;
use crate::ui::motion;
use crate::ui::tight;

/// Opens the row's menu; it takes the time's place under the pointer.
pub(super) fn more_button(context: &RowContext, row: &RowData) -> AnyElement {
    let list = context.list.clone();
    let menu = RowMenu::new(&context.store, row);
    row_button(
        format!("thread-more-{}", row.id),
        "More actions",
        Lucide::Ellipsis,
    )
    .on_click(move |event, window, cx| {
        cx.stop_propagation();
        let menu = menu.clone();
        list.update(cx, |list, cx| {
            list.open_menu(event.position(), move |to| menu.build(to), window, cx);
        })
        .ok();
    })
    .into_any_element()
}

/// What a row offers under the pointer: an answer, another try, or the next
/// thing one does with it.
pub(super) fn quick_actions(
    context: &RowContext,
    row: &RowData,
    state: State,
) -> Option<AnyElement> {
    let id = row.id.as_str();
    let button = |name: &'static str, icon, run: Box<dyn Fn(&mut App)>| {
        row_button(format!("thread-{name}-{id}"), name, icon).on_click(move |_, _, cx| {
            cx.stop_propagation();
            run(cx);
        })
    };
    let actions = match state {
        State::NeedsInput => {
            let request = row.asks.clone()?;
            let decide = |decision: PermissionDecision| -> Box<dyn Fn(&mut App)> {
                let request = request.clone();
                Box::new(context.on_store(id, move |store, id, cx| {
                    store.decide(id, request.clone(), decision, cx);
                }))
            };
            vec![
                button(
                    "Allow once",
                    Lucide::Check,
                    decide(PermissionDecision::AllowOnce),
                ),
                button("Deny", Lucide::X, decide(PermissionDecision::Deny)),
            ]
        }
        State::Working => vec![button(
            "Stop",
            Lucide::Square,
            Box::new(context.on_store(id, |store, id, cx| store.interrupt(id, cx))),
        )],
        State::Failed | State::Limit if row.can_retry => vec![button(
            "Try again",
            Lucide::RotateCw,
            Box::new(context.on_store(id, |store, id, cx| {
                store.send_again(id, cx);
            })),
        )],
        State::Snoozed => vec![button(
            "Resume",
            Lucide::Play,
            Box::new(context.on_store(id, |store, id, cx| {
                store.snooze_conversation(id, None, cx);
            })),
        )],
        _ if row.done_at.is_some() && row.deleted_at.is_none() => vec![button(
            "Mark not done",
            Lucide::RotateCcw,
            Box::new(context.on_store(id, |store, id, cx| {
                store.set_done_conversation(id, false, cx);
            })),
        )],
        // Also one whose answer was read already, or that was stopped.
        _ if row.finished() => vec![button(
            "Mark done",
            Lucide::Check,
            Box::new(context.on_store(id, |store, id, cx| {
                store.set_done_conversation(id, true, cx);
            })),
        )],
        _ => return None,
    };
    Some(
        h_flex()
            .relative()
            .flex_shrink_0()
            .gap(tight::XXS)
            .children(actions)
            .with_animation(
                SharedString::from(format!("thread-actions-{id}-{state:?}")),
                once(140).with_easing(ease_out_quint()),
                |actions, t| actions.left(motion::SLIDE * (1. - t)).opacity(t),
            )
            .into_any_element(),
    )
}
