//! A question in the drawer: one row per answer the agent wants, then Answer.

use gpui_kit::component::scroll::ScrollableElement as _;

use super::*;
use crate::ui::tight;
use crate::ui::tokens;

/// How tall the fields of a long question grow before they scroll. Less in a
/// low window, so the conversation is never pushed out of it.
fn fields_height(room: Pixels) -> Pixels {
    (room * 0.3).clamp(tokens::chat::FIELDS_LEAST, tokens::chat::FIELDS_MOST)
}

impl ChatPanel {
    /// Collects the answer sheet and sends it.
    pub(super) fn answer_current(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        let Some(question) = self
            .store
            .read(cx)
            .live(&self.conversation_id)
            .and_then(|live| live.pending_question().cloned())
        else {
            return;
        };
        let mut answers = self.answers.clone();
        for field in &question.fields {
            if let QuestionField::Text { key, number, .. } = field {
                let value = self
                    .question_inputs
                    .iter()
                    .find(|(field_key, _)| field_key == key)
                    .and_then(|(_, input)| {
                        let text = input.read(cx).value().trim().to_string();
                        (!text.is_empty()).then_some(text)
                    });
                if let Some(value) = value {
                    // Only where the provider wants a number: "007" typed
                    // into a text field stays what was typed.
                    let parsed = value
                        .parse::<f64>()
                        .ok()
                        .filter(|parsed| *number && parsed.is_finite());
                    answers.insert(
                        key.clone(),
                        parsed.map_or(FormValue::Text(value), FormValue::Number),
                    );
                }
            }
        }
        let question_id = question.id.clone();
        let conversation_id = self.conversation_id.clone();
        self.store.update(cx, |store, cx| {
            store.answer(&conversation_id, question_id, answers, cx);
        });
        self.note_answer(question.title, "Answered", true, cx);
        self.focus_composer(window, cx);
    }
}

/// A field's name, and the provider's help on it when there is some.
fn field_label(title: &str, help: Option<&String>) -> Div {
    v_flex()
        .min_w_0()
        .text_size(text::xs())
        .child(
            div()
                .text_color(color::text_secondary())
                .child(title.to_owned()),
        )
        .children(help.map(|help| div().text_color(color::text_tertiary()).child(help.clone())))
}

/// The question: one row per answer the agent wants, then Answer on a line of
/// its own, always in view under the ones that scroll. A single text field
/// shares its line with the button.
pub(super) fn question_card(
    panel: &ChatPanel,
    question: &Question,
    waiting: usize,
    room: Pixels,
    cx: &mut Context<ChatPanel>,
) -> Div {
    let heading = card_heading(
        &question.id,
        question.title.clone(),
        waiting,
        Glyph::Ask,
        color::info(),
    );
    let mut fields = Vec::with_capacity(question.fields.len());
    // One field that asks what the card already says needs no label.
    let alone = question.fields.len() == 1;
    let label = |title: &str, help: Option<&String>| {
        let repeats = alone && title.trim() == question.title.trim();
        (!repeats || help.is_some()).then(|| field_label(if repeats { "" } else { title }, help))
    };
    for field in &question.fields {
        let row: AnyElement =
            match field {
                QuestionField::Text {
                    key,
                    title,
                    description,
                    ..
                } => {
                    let input = panel
                        .question_inputs
                        .iter()
                        .find(|(field_key, _)| field_key == key)
                        .map(|(_, input)| input.clone());
                    v_flex()
                        .gap(tight::SM)
                        .children(label(title, description.as_ref()))
                        .children(input.map(|input| ui::field(&input, cx)))
                        .into_any_element()
                }
                QuestionField::Boolean {
                    key,
                    title,
                    description,
                    ..
                } => {
                    let checked = matches!(panel.answers.get(key), Some(FormValue::Bool(true)));
                    let answer = key.clone();
                    h_flex()
                        .gap(space::s3())
                        .items_center()
                        .child(field_label(title, description.as_ref()).flex_1())
                        .child(
                            ui::switch(
                                SharedString::from(format!("question-bool-{key}")),
                                checked,
                                title.clone(),
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.answers
                                        .insert(answer.clone(), FormValue::Bool(!checked));
                                    cx.notify();
                                },
                            )),
                        )
                        .into_any_element()
                }
                QuestionField::SingleChoice {
                    key,
                    title,
                    options,
                    description,
                    ..
                } => v_flex()
                    .gap(tight::SM)
                    .children(label(title, description.as_ref()))
                    .child(h_flex().w_full().flex_wrap().gap(space::s1()).children(
                        options.iter().map(|option| {
                            let chosen = matches!(
                                panel.answers.get(key),
                                Some(FormValue::Choices(choices)) if choices.first() == Some(option)
                            );
                            single_choice(key, option, chosen, cx)
                        }),
                    ))
                    .into_any_element(),
                QuestionField::MultiChoice {
                    key,
                    title,
                    options,
                    description,
                    ..
                } => v_flex()
                    .gap(tight::SM)
                    .children(label(title, description.as_ref()))
                    .child(h_flex().w_full().flex_wrap().gap(space::s1()).children(
                        options.iter().map(|option| {
                            let chosen = matches!(
                                panel.answers.get(key),
                                Some(FormValue::Choices(choices)) if choices.contains(option)
                            );
                            choice(key, option, chosen, cx)
                        }),
                    ))
                    .into_any_element(),
                QuestionField::Link { url, title, .. } => {
                    let open_url = url.clone();
                    h_flex()
                        .id("question-link")
                        .min_w_0()
                        .gap(space::s1())
                        .items_center()
                        .cursor_pointer()
                        .text_size(text::sm())
                        .text_color(color::info())
                        .on_click(move |_, _, cx| cx.open_url(&open_url))
                        .child(div().min_w_0().truncate().child(if title.is_empty() {
                            url.clone()
                        } else {
                            title.clone()
                        }))
                        .child(
                            Icon::new(Lucide::ExternalLink)
                                .size(size::chat_icon_xs())
                                .text_color(color::info()),
                        )
                        .into_any_element()
                }
            };
        fields.push(row);
    }
    let submit = Button::new("question-submit")
        .label("Answer")
        .small()
        .primary()
        .on_click(cx.listener(|this, _, window, cx| this.answer_current(window, cx)))
        .into_any_element();
    let card = v_flex().child(heading);
    if matches!(question.fields[..], [QuestionField::Text { .. }]) {
        return card.child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .justify_end()
                .items_end()
                .gap(space::s2())
                .children(fields.into_iter().map(|field| {
                    div()
                        .flex_1()
                        .min_w(tokens::chat::ANSWER_FIELD)
                        .child(field)
                }))
                .child(submit),
        );
    }
    let count = fields.len();
    let hint = (count > 2).then(|| SharedString::from(format!("{count} questions")));
    // The scrollbar runs in the drawer's own margin, so what is under it
    // ends where the button does.
    let margin = space::s3();
    let fields = v_flex()
        .id("question-fields")
        .w_full()
        .min_w_0()
        .max_h(fields_height(room))
        .overflow_y_scroll()
        .track_scroll(&panel.question_scroll)
        .pr(margin)
        .gap(space::s3())
        .children(
            fields
                .into_iter()
                .map(|field| div().w_full().min_w_0().flex_shrink_0().child(field)),
        );
    card.child(
        div()
            .relative()
            .min_w_0()
            .mr(-margin)
            .child(fields)
            .vertical_scrollbar(&panel.question_scroll),
    )
    .child(
        card_answers(hint, vec![submit])
            .mt(space::s1())
            .pt(space::s2())
            .border_t_1()
            .border_color(color::separator()),
    )
}

/// One option to pick alone.
fn single_choice(
    key: &str,
    option: &str,
    chosen: bool,
    cx: &mut Context<ChatPanel>,
) -> impl IntoElement + use<> {
    let (field, picked) = (key.to_owned(), option.to_owned());
    h_flex()
        .id(SharedString::from(format!(
            "question-choice-{key}-{option}"
        )))
        .role(gpui_kit::Role::CheckBox)
        .aria_label(option.to_owned())
        .min_w_0()
        .max_w_full()
        .min_h(size::control())
        .px(space::s2())
        .py(tight::SM)
        .gap(space::s2())
        .items_center()
        .rounded(radius::MD)
        .cursor_pointer()
        .bg(if chosen {
            color::accent().opacity(0.12)
        } else {
            color::hover()
        })
        .hover(move |row| {
            row.bg(if chosen {
                color::accent().opacity(0.18)
            } else {
                color::selected()
            })
        })
        .text_size(text::sm())
        .text_color(if chosen {
            color::text()
        } else {
            color::text_secondary()
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.answers
                .insert(field.clone(), FormValue::Choices(vec![picked.clone()]));
            cx.notify();
        }))
        .child(ui::check_box(
            SharedString::from(format!("question-check-{key}-{option}")),
            if chosen {
                ui::Picked::All
            } else {
                ui::Picked::None
            },
        ))
        .child(div().min_w_0().child(option.to_owned()))
}

/// One option to pick, with any others.
fn choice(
    key: &str,
    option: &str,
    chosen: bool,
    cx: &mut Context<ChatPanel>,
) -> impl IntoElement + use<> {
    let (field, picked) = (key.to_owned(), option.to_owned());
    h_flex()
        .id(SharedString::from(format!(
            "question-choice-{key}-{option}"
        )))
        .role(gpui_kit::Role::CheckBox)
        .aria_label(option.to_owned())
        .min_w_0()
        .max_w_full()
        .min_h(size::control())
        .px(space::s2())
        .py(tight::SM)
        .gap(space::s2())
        .items_center()
        .rounded(radius::MD)
        .cursor_pointer()
        .bg(if chosen {
            color::accent().opacity(0.12)
        } else {
            color::hover()
        })
        .hover(move |row| {
            row.bg(if chosen {
                color::accent().opacity(0.18)
            } else {
                color::selected()
            })
        })
        .text_size(text::sm())
        .text_color(if chosen {
            color::text()
        } else {
            color::text_secondary()
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            let entry = this
                .answers
                .entry(field.clone())
                .or_insert_with(|| FormValue::Choices(Vec::new()));
            if let FormValue::Choices(choices) = entry {
                if choices.contains(&picked) {
                    choices.retain(|choice| *choice != picked);
                } else {
                    choices.push(picked.clone());
                }
            }
            cx.notify();
        }))
        .child(ui::check_box(
            SharedString::from(format!("question-check-{key}-{option}")),
            if chosen {
                ui::Picked::All
            } else {
                ui::Picked::None
            },
        ))
        .child(div().min_w_0().child(option.to_owned()))
}
