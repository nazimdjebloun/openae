//! The permission card: what the agent wants to do, in full, and the three
//! answers.

use super::*;

/// How much of a long command, diff or plan shows before it scrolls.
const DETAIL_HEIGHT: Pixels = px(168.);

impl ChatPanel {
    /// Answers the permission in front of the user, if there is one.
    pub(super) fn decide_current(
        &mut self,
        decision: PermissionDecision,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let request = self
            .store
            .read(cx)
            .live(&self.conversation_id)
            .and_then(|live| live.pending_permission().cloned());
        let Some(request) = request else {
            return;
        };
        let conversation_id = self.conversation_id.clone();
        let (title, is_plan) = (request.title.clone(), is_plan(&request));
        self.store.update(cx, |store, cx| {
            store.decide(&conversation_id, request.id, decision, cx);
        });
        let answer = match (decision, is_plan) {
            (PermissionDecision::AllowOnce, true) => "Started",
            (PermissionDecision::AllowOnce, false) => "Allowed",
            (PermissionDecision::AllowAlways, _) => "Allowed for this session",
            (PermissionDecision::Deny, true) => "Still planning",
            (PermissionDecision::Deny, false) => "Denied",
        };
        let allowed = decision != PermissionDecision::Deny;
        self.note_answer(title, answer, allowed, cx);
        self.focus_composer(window, cx);
    }

    /// The card's shortcuts: they need Alt, so nothing typed into the
    /// composer while a request arrives can answer it.
    pub(super) fn permission_key(
        &mut self,
        event: &gpui_kit::KeyDownEvent,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = &event.keystroke.modifiers;
        if !modifiers.alt || modifiers.control || modifiers.shift || modifiers.platform {
            return;
        }
        let decision = match event.keystroke.key.as_str() {
            "y" => PermissionDecision::AllowOnce,
            "s" => PermissionDecision::AllowAlways,
            "n" => PermissionDecision::Deny,
            _ => return,
        };
        let live = self.store.read(cx).live(&self.conversation_id);
        let Some(request) = live.and_then(|live| live.pending_permission()) else {
            return;
        };
        if decision == PermissionDecision::AllowAlways && !can_remember(request) {
            return;
        }
        cx.stop_propagation();
        self.decide_current(decision, window, cx);
    }
}

fn is_plan(request: &PermissionRequest) -> bool {
    request.action == "ExitPlanMode"
}

/// Whether a yes can cover the rest of the session. A plan is approved once,
/// and what is typed in a terminal is read each time.
fn can_remember(request: &PermissionRequest) -> bool {
    !is_plan(request) && agent::tools::can_remember(&request.action)
}

/// The permission card: what the agent wants, and the three answers. With
/// nothing to read but its title, it is a single line.
pub(super) fn permission_card(
    request: &PermissionRequest,
    waiting: usize,
    cx: &mut Context<ChatPanel>,
) -> Div {
    let plan = is_plan(request);
    let panel = cx.weak_entity();
    let answer = move |decision: PermissionDecision| {
        let panel = panel.clone();
        move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, cx: &mut App| {
            panel
                .update(cx, |panel, cx| panel.decide_current(decision, window, cx))
                .ok();
        }
    };
    let mut answers = vec![
        Button::new("permission-deny")
            .label(if plan { "Keep planning" } else { "Deny" })
            .small()
            .ghost()
            .tooltip("Alt+N")
            .on_click(answer(PermissionDecision::Deny))
            .into_any_element(),
    ];
    let remember = can_remember(request);
    if remember {
        answers.push(
            Button::new("permission-always")
                .label("Allow for this session")
                .small()
                .secondary()
                .tooltip("Alt+S")
                .on_click(answer(PermissionDecision::AllowAlways))
                .into_any_element(),
        );
    }
    answers.push(
        Button::new("permission-once")
            .label(if plan { "Start working" } else { "Allow" })
            .small()
            .primary()
            .tooltip("Alt+Y")
            .on_click(answer(PermissionDecision::AllowOnce))
            .into_any_element(),
    );
    let title = if request.title.trim().is_empty() {
        "Allow this?".to_owned()
    } else {
        request.title.clone()
    };
    let heading = card_heading(
        &request.id,
        title,
        waiting,
        Glyph::Permission,
        color::permission(),
    );
    if request.resources.is_empty() {
        return h_flex()
            .items_center()
            .child(heading.flex_1())
            .children(answers);
    }
    let detail = detail(request, plan);
    let hint = if plan {
        "Alt+Y start · Alt+N keep planning"
    } else if !remember {
        "Alt+Y allow · Alt+N deny"
    } else {
        "Alt+Y allow · Alt+S session · Alt+N deny"
    };
    // The block has the card's whole width: the same room on both sides.
    v_flex()
        .child(heading)
        .child(detail)
        .child(card_answers(Some(hint.into()), answers))
}

/// The command, paths or plan being decided on, scrollable when long: what
/// is approved has to be readable to the end.
fn detail(request: &PermissionRequest, plan: bool) -> gpui_kit::Stateful<Div> {
    let content = request.resources.join("\n");
    let block = div()
        // Keyed by request, so the next one doesn't start scrolled down.
        .id(SharedString::from(format!(
            "permission-detail-{}",
            request.id
        )))
        .w_full()
        .min_w_0()
        .max_h(DETAIL_HEIGHT)
        .overflow_y_scroll()
        .px(space::s3())
        .py(space::s2())
        .rounded(radius::MD)
        .bg(color::sunken());
    if plan {
        block.child(chat_ui::transcript::agent_message_with_id(
            SharedString::from(format!("permission-plan-{}", request.id)),
            &content,
        ))
    } else {
        block
            .font_family(crate::ui::fonts::code())
            .text_size(text::xs())
            .line_height(relative(1.5))
            .text_color(color::text())
            .child(content)
    }
}
