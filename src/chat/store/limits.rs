//! The warnings that a usage limit is nearly used up: one line for each limit,
//! until the user hides it. Hidden ones come back once the limit starts over.

use agent::events::LimitWarning;
use gpui_kit::Context;
use settings::HiddenLimit;

use super::{ChatEvent, ChatStore, HarnessKind, LiveSession};
use crate::when;

/// How long one stays hidden whose provider doesn't say when it starts over.
const DAY: i64 = 24 * 60 * 60;
const MINUTE: i64 = 60;

impl ChatStore {
    /// Whether to warn at all, and the limits hidden for now. Takes the lines
    /// away that shouldn't be there anymore.
    pub fn set_limit_warnings(
        &mut self,
        on: bool,
        hidden: Vec<HiddenLimit>,
        cx: &mut Context<Self>,
    ) {
        if (self.warn_limits, &self.hidden_limits) == (on, &hidden) {
            return;
        }
        self.warn_limits = on;
        self.hidden_limits = hidden;
        let mut changed = Vec::new();
        let hidden = &self.hidden_limits;
        for live in self.chats.lives_mut() {
            let (before, kind) = (live.limits.len(), live.harness);
            live.limits
                .retain(|warning| on && !is_hidden(hidden, kind, warning));
            if live.limits.len() != before {
                changed.push(live.conversation_id.clone());
            }
        }
        for conversation_id in changed {
            self.transcript_changed(&conversation_id, cx);
        }
    }

    /// Takes the warning of `limit` away, in every chat, until the limit
    /// starts over.
    pub fn hide_limit(
        &mut self,
        kind: HarnessKind,
        warning: &LimitWarning,
        cx: &mut Context<Self>,
    ) {
        let now = when::unix_now();
        cx.emit(ChatEvent::LimitHidden(HiddenLimit {
            provider: kind.id().to_owned(),
            limit: warning.limit.clone(),
            // An old line may be about a limit that has started over.
            until: warning.resets_at.unwrap_or(now + DAY).max(now + MINUTE),
        }));
    }

    /// Warns in `live` of a limit, in place of what was said of it before.
    pub(super) fn limit_near(
        &self,
        live: &mut LiveSession,
        kind: HarnessKind,
        warning: LimitWarning,
    ) {
        if !self.warn_limits || is_hidden(&self.hidden_limits, kind, &warning) {
            return;
        }
        match live
            .limits
            .iter_mut()
            .find(|there| there.limit == warning.limit)
        {
            Some(there) => *there = warning,
            None => live.limits.push(warning),
        }
    }
}

fn is_hidden(hidden: &[HiddenLimit], kind: HarnessKind, warning: &LimitWarning) -> bool {
    let now = when::unix_now();
    hidden.iter().any(|hidden| {
        hidden.provider == kind.id() && hidden.limit == warning.limit && now < hidden.until
    })
}
