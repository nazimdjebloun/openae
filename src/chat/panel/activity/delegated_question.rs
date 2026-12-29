//! A delegated child's structured question, answered in the child's own
//! card. Kept as its own entity so it does not share the parent's draft or
//! question fields.

use gpui_kit::{Context, Entity, Render, Window};

use super::super::*;
use crate::chat::store::ChatStore;
use crate::ui::tokens;

pub(in crate::chat::panel) struct DelegatedQuestion {
    store: Entity<ChatStore>,
    child: String,
    question_id: Option<String>,
    inputs: Vec<(String, Entity<InputState>)>,
    answers: BTreeMap<String, FormValue>,
    scroll: ScrollHandle,
    sent: bool,
}

impl DelegatedQuestion {
    pub(super) fn new(store: Entity<ChatStore>, child: String, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            child,
            question_id: None,
            inputs: Vec::new(),
            answers: BTreeMap::new(),
            scroll: ScrollHandle::new(),
            sent: false,
        }
    }

    fn sync(&mut self, question: &Question, window: &mut Window, cx: &mut Context<Self>) {
        if self.question_id.as_deref() == Some(question.id.as_str()) {
            return;
        }
        self.question_id = Some(question.id.clone());
        self.sent = false;
        self.scroll.set_offset(Default::default());
        self.inputs = question
            .fields
            .iter()
            .filter_map(|field| match field {
                QuestionField::Text { key, .. } => {
                    let input = cx.new(|cx| InputState::new(window, cx));
                    Some((key.clone(), input))
                }
                _ => None,
            })
            .collect();
        self.answers = question
            .fields
            .iter()
            .filter_map(|field| match field {
                QuestionField::Boolean {
                    key,
                    default: Some(default),
                    ..
                } => Some((key.clone(), FormValue::Bool(*default))),
                _ => None,
            })
            .collect();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(question) = self
            .store
            .read(cx)
            .live(&self.child)
            .and_then(|live| live.pending_question().cloned())
        else {
            return;
        };
        if self.question_id.as_deref() != Some(question.id.as_str()) {
            return;
        }
        let mut answers = self.answers.clone();
        for field in &question.fields {
            if let QuestionField::Text { key, number, .. } = field {
                let value = self
                    .inputs
                    .iter()
                    .find(|(field_key, _)| field_key == key)
                    .and_then(|(_, input)| {
                        let text = input.read(cx).value().trim().to_owned();
                        (!text.is_empty()).then_some(text)
                    });
                if let Some(value) = value {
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
        self.sent = true;
        let (child, question_id) = (self.child.clone(), question.id);
        self.store.update(cx, |store, cx| {
            store.answer(&child, question_id, answers, cx);
        });
        cx.notify();
    }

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
}

impl Render for DelegatedQuestion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let question = self
            .store
            .read(cx)
            .live(&self.child)
            .and_then(|live| live.pending_question().cloned());
        let Some(question) = question else {
            return v_flex().w_full().min_w_0().into_any_element();
        };
        self.sync(&question, window, cx);
        let alone = question.fields.len() == 1;
        let mut fields = Vec::new();
        for (ix, field) in question.fields.iter().enumerate() {
            let row: AnyElement = match field {
                QuestionField::Text {
                    key,
                    title,
                    description,
                    ..
                } => {
                    let input = self
                        .inputs
                        .iter()
                        .find(|(field_key, _)| field_key == key)
                        .map(|(_, input)| input.clone());
                    let repeats = alone && title.trim() == question.title.trim();
                    v_flex()
                        .gap(space::s1())
                        .when(!repeats || description.is_some(), |field| {
                            field.child(Self::field_label(
                                if repeats { "" } else { title },
                                description.as_ref(),
                            ))
                        })
                        .children(input.map(|input| ui::field(&input, cx)))
                        .into_any_element()
                }
                QuestionField::Boolean {
                    key,
                    title,
                    description,
                    ..
                } => {
                    let checked = matches!(self.answers.get(key), Some(FormValue::Bool(true)));
                    let answer = key.clone();
                    h_flex()
                        .gap(space::s3())
                        .items_center()
                        .child(Self::field_label(title, description.as_ref()).flex_1())
                        .child(
                            ui::switch(
                                SharedString::from(format!(
                                    "delegated-question-bool-{}-{key}",
                                    question.id
                                )),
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
                } => {
                    let repeats = alone && title.trim() == question.title.trim();
                    let key_for_answers = key.clone();
                    let choices = options.iter().enumerate().map(|(option_ix, option)| {
                        let chosen = matches!(
                            self.answers.get(key),
                            Some(FormValue::Choices(choices)) if choices.first() == Some(option)
                        );
                        let key = key_for_answers.clone();
                        let option = option.clone();
                        Button::new(SharedString::from(format!(
                            "delegated-question-choice-{}-{}-{ix}-{option_ix}",
                            question.id, key
                        )))
                        .label(option.clone())
                        .small()
                        .when(chosen, |button| button.primary())
                        .when(!chosen, |button| button.secondary())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.answers
                                .insert(key.clone(), FormValue::Choices(vec![option.clone()]));
                            cx.notify();
                        }))
                    });
                    v_flex()
                        .gap(space::s2())
                        .when(!repeats || description.is_some(), |field| {
                            field.child(Self::field_label(
                                if repeats { "" } else { title },
                                description.as_ref(),
                            ))
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap(space::s1())
                                .children(choices),
                        )
                        .into_any_element()
                }
                QuestionField::MultiChoice {
                    key,
                    title,
                    options,
                    description,
                    ..
                } => {
                    let repeats = alone && title.trim() == question.title.trim();
                    let key_for_answers = key.clone();
                    let choices = options.iter().enumerate().map(|(option_ix, option)| {
                        let chosen = matches!(
                            self.answers.get(key),
                            Some(FormValue::Choices(choices)) if choices.contains(option)
                        );
                        let key = key_for_answers.clone();
                        let option = option.clone();
                        Button::new(SharedString::from(format!(
                            "delegated-question-choice-{}-{}-{ix}-{option_ix}",
                            question.id, key
                        )))
                        .label(option.clone())
                        .small()
                        .when(chosen, |button| button.primary())
                        .when(!chosen, |button| button.secondary())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let entry = this
                                .answers
                                .entry(key.clone())
                                .or_insert_with(|| FormValue::Choices(Vec::new()));
                            if let FormValue::Choices(choices) = entry {
                                if let Some(at) = choices.iter().position(|known| known == &option)
                                {
                                    choices.remove(at);
                                } else {
                                    choices.push(option.clone());
                                }
                            }
                            cx.notify();
                        }))
                    });
                    v_flex()
                        .gap(space::s2())
                        .when(!repeats || description.is_some(), |field| {
                            field.child(Self::field_label(
                                if repeats { "" } else { title },
                                description.as_ref(),
                            ))
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap(space::s1())
                                .children(choices),
                        )
                        .into_any_element()
                }
                QuestionField::Link { url, title, .. } => {
                    let open = url.clone();
                    h_flex()
                        .id(SharedString::from(format!("delegated-question-link-{ix}")))
                        .min_w_0()
                        .gap(space::s1())
                        .items_center()
                        .cursor_pointer()
                        .text_size(text::sm())
                        .text_color(color::info())
                        .on_click(move |_, _, cx| cx.open_url(&open))
                        .child(div().min_w_0().truncate().child(if title.is_empty() {
                            url.clone()
                        } else {
                            title.clone()
                        }))
                        .into_any_element()
                }
            };
            fields.push(row);
        }
        let submit = Button::new(SharedString::from(format!(
            "delegated-question-submit-{}",
            question.id
        )))
        .label(if self.sent { "Sent" } else { "Answer" })
        .small()
        .primary()
        .on_click(cx.listener(|this, _, _, cx| {
            if !this.sent {
                this.submit(cx);
            }
        }))
        .into_any_element();
        v_flex()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .gap(space::s2())
            .p(space::s3())
            .border_t_1()
            .border_color(color::border_subtle())
            .bg(color::block_surface())
            .child(
                h_flex()
                    .gap(space::s2())
                    .items_start()
                    .child(div().flex_shrink_0().child(glyph(
                        "delegated-question-mark",
                        Glyph::Ask,
                        16.,
                        color::info(),
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(text::sm())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text())
                            .child(question.title.clone()),
                    ),
            )
            .child(
                v_flex()
                    .id("delegated-question-fields")
                    .w_full()
                    .min_w_0()
                    .max_h(tokens::chat::FIELDS_MOST)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .gap(space::s3())
                    .children(
                        fields
                            .into_iter()
                            .map(|field| div().w_full().min_w_0().flex_shrink_0().child(field)),
                    ),
            )
            .child(h_flex().w_full().justify_end().child(submit))
            .into_any_element()
    }
}
