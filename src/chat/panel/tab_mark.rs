//! The mark in front of a chat's tab: what the chat is doing or needs. There
//! is always one of the same size, so the title never moves.

use agent::events::{ErrorCategory, HeldRequest, SessionLiveStatus};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, SharedString};
use sessions::ExecutionState;

use crate::chat::store::LiveSession;
use crate::ui::glyph::{Board, Glyph, board, glyph, resting};
use crate::ui::tokens::color;

/// The mark's size in a tab: even, like the tab's height, or it would sit half
/// a pixel off its middle.
const SIZE: f32 = 12.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabMark {
    Idle,
    /// Something is typed in it that wasn't sent.
    Draft,
    Working,
    /// Working, but the provider had to be asked again.
    Retrying,
    Permission,
    Question,
    /// The turn is over, but something it started is not.
    Waiting,
    Limit,
    Queued,
    Failed,
    Interrupted,
    /// Finished, and not looked at since.
    Done,
}

/// Whether the turn is stopped by a limit, until it runs out.
pub(super) fn limited(status: &SessionLiveStatus) -> bool {
    matches!(
        status,
        SessionLiveStatus::Retrying {
            category: ErrorCategory::RateLimit | ErrorCategory::UsageLimit,
            ..
        }
    )
}

impl TabMark {
    pub(crate) const ALL: [Self; 12] = [
        Self::Idle,
        Self::Draft,
        Self::Working,
        Self::Retrying,
        Self::Permission,
        Self::Question,
        Self::Waiting,
        Self::Limit,
        Self::Queued,
        Self::Failed,
        Self::Interrupted,
        Self::Done,
    ];

    /// The state of `live`, as the session list tells it.
    pub(super) fn of(live: &LiveSession) -> Self {
        // A hidden delegated child has no tab of its own: what it needs is
        // shown on the parent's tab.
        if let Some(permission) = live.delegation_needs_input {
            return if permission {
                Self::Permission
            } else {
                Self::Question
            };
        }
        if live.delegation_waiting {
            return if live.delegation_queued {
                Self::Queued
            } else {
                Self::Waiting
            };
        }
        match live.held.first() {
            Some(HeldRequest::Permission(_)) => return Self::Permission,
            Some(HeldRequest::Question(_)) => return Self::Question,
            None => {}
        }
        let over = if live
            .activities
            .iter()
            .chain(live.delegated.iter())
            .any(|activity| activity.status.is_active())
        {
            Self::Waiting
        } else {
            Self::Idle
        };
        if let Some(execution) = &live.execution {
            return match execution.state {
                ExecutionState::Running if limited(&live.status) => Self::Limit,
                ExecutionState::Running => Self::at_work(&live.status),
                ExecutionState::Queued => Self::Queued,
                ExecutionState::WaitingForInput => Self::Question,
                ExecutionState::Failed => Self::Failed,
                ExecutionState::Interrupted => Self::Interrupted,
                // Once opened, the done mark has served its purpose.
                ExecutionState::Completed
                    if over == Self::Idle && live.seen_execution_id != Some(execution.id) =>
                {
                    Self::Done
                }
                ExecutionState::Completed => over,
            };
        }
        match &live.status {
            status @ (SessionLiveStatus::Running | SessionLiveStatus::Retrying { .. }) => {
                Self::at_work(status)
            }
            SessionLiveStatus::WaitingPermission(_) => Self::Permission,
            SessionLiveStatus::WaitingAnswer(_) => Self::Question,
            SessionLiveStatus::Idle => over,
        }
    }

    fn at_work(status: &SessionLiveStatus) -> Self {
        match status {
            SessionLiveStatus::Retrying { .. } => Self::Retrying,
            _ => Self::Working,
        }
    }

    /// The mark in the tab of chat `id`.
    pub(crate) fn draw(self, id: &str) -> AnyElement {
        // One id for all of them: these turn into each other in place.
        let dots = |state| {
            board(SharedString::from(format!("tab-board-{id}")), state, SIZE).into_any_element()
        };
        let moving = |kind: Glyph, tint| {
            let id = SharedString::from(format!("tab-status-{id}-{}", kind.key()));
            glyph(id, kind, SIZE, tint)
        };
        match self {
            Self::Idle => dots(Board::Idle),
            Self::Working => dots(Board::Working),
            Self::Retrying => dots(Board::Retrying),
            Self::Limit => dots(Board::Limit),
            Self::Done => dots(Board::Done),
            Self::Permission => moving(Glyph::Permission, color::permission()),
            Self::Question => moving(Glyph::Ask, color::info()),
            Self::Waiting => moving(Glyph::Waiting, color::success()),
            Self::Queued => moving(Glyph::Queued, color::text_tertiary()),
            Self::Draft => resting(Glyph::Draft, SIZE, color::draft()).into_any_element(),
            Self::Failed => resting(Glyph::Error, SIZE, color::danger()).into_any_element(),
            Self::Interrupted => {
                resting(Glyph::Stopped, SIZE, color::text_tertiary()).into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn delegated_child_states_show_on_the_parent_tab(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let store = cx.new(|_| crate::chat::store::ChatStore::new(Default::default()));
            store.update(cx, |store, cx| {
                store.apply_event_for_test("parent", agent::events::AgentEvent::TurnStarted, cx);
                let live = store.live_mut_for_test("parent");
                live.delegation_needs_input = Some(true);
                assert_eq!(TabMark::of(live), TabMark::Permission);

                live.delegation_needs_input = Some(false);
                assert_eq!(TabMark::of(live), TabMark::Question);

                live.delegation_needs_input = None;
                live.delegation_waiting = true;
                assert_eq!(TabMark::of(live), TabMark::Waiting);

                live.delegation_queued = true;
                assert_eq!(TabMark::of(live), TabMark::Queued);
            });
        });
    }
}
