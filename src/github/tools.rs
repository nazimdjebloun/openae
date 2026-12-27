//! What issue and pull request tabs share beyond reading: editing,
//! deleting and reacting to comments, and editing the item itself (its
//! title and description, labels, assignees, milestone and, for a pull
//! request, the reviewers asked).
//!
//! A tab implements [`Host`] and keeps a [`Tools`]; the functions here
//! render the pieces and make the writes through [`write::start`], so the
//! tab's one strip (see [`write::strip`]) says how each went.

use forge::{Comment, CommentKind, IssueEdit, Label, Milestone, Reaction, ReviewState};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, Focusable as _, FontWeight, SharedString, Task, Window, div, px,
};

use super::forge_store::ForgeStore;
use super::images::Images;
use super::panel::{Need, since};
use super::pr_panel::review_face;
use super::widgets::{
    avatar, comment_card, fact, framed, label_chip, person, prose, row_button, timeline_item,
};
use super::write::{self, Writes};
use crate::ui::glyph::{Glyph, resting};
use crate::ui::tokens;
use crate::ui::{self, Button, InteractionExt as _, color, radius, size, space, text, tight};

/// A tab with comments and an item to edit.
pub(crate) trait Host: Sized + 'static {
    /// The repo's GitHub side.
    fn forge_store(&self) -> &Entity<ForgeStore>;
    /// The tab's writes.
    fn tab_writes(this: &mut Self) -> &mut Writes;
    /// The write that says `busy` is going.
    fn writing(&self, busy: &str) -> bool;
    /// Its tools' state.
    fn tools(&self) -> &Tools;
    /// Its tools' state, to change.
    fn tools_mut(&mut self) -> &mut Tools;
    /// The issue's or pull request's number.
    fn item_number(&self) -> u64;
    /// Which permission its writes want.
    fn need(&self) -> Need;
    /// Reads the item again after a write.
    fn reread(&mut self, cx: &mut Context<Self>);

    /// The GitHub pictures its Markdown may show.
    fn images(&self, cx: &App) -> Images {
        Images::from_store(self.forge_store().read(cx), self.tools().images_version, cx)
    }
}

/// What the edit menus offer, read once a tab can edit.
#[derive(Clone, Default)]
pub(crate) struct Choices {
    labels: Vec<Label>,
    people: Vec<String>,
    milestones: Vec<Milestone>,
}

/// The editing state of a tab.
pub(crate) struct Tools {
    /// The comment being edited.
    editing_comment: Option<(CommentKind, u64)>,
    comment_box: Entity<TextareaState>,
    /// The title and description are being edited.
    editing: bool,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    choices: Option<Choices>,
    choices_error: Option<SharedString>,
    /// Reading them failed for a reason that may pass: read them again.
    choices_again: bool,
    /// Another number makes comment pictures load again after a refresh.
    images_version: u32,
    _choices_task: Option<Task<()>>,
}

impl Tools {
    pub(crate) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            editing_comment: None,
            comment_box: cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 16)),
            editing: false,
            title: cx.new(|cx| InputState::new(window, cx).placeholder("Title")),
            body: cx.new(|cx| {
                let mut state = TextareaState::new(window, cx).auto_grow(6, 30);
                state.set_placeholder("Describe it (Markdown)", window, cx);
                state
            }),
            choices: None,
            choices_error: None,
            choices_again: false,
            images_version: 0,
            _choices_task: None,
        }
    }

    /// Makes the next render load comment pictures again.
    pub(crate) fn reload_images(&mut self) {
        self.images_version = self.images_version.wrapping_add(1);
    }

    /// Something is being edited here, so closing would lose it.
    pub(crate) fn has_draft(&self, cx: &App) -> bool {
        self.editing || (self.editing_comment.is_some() && write::has_text(&self.comment_box, cx))
    }
}

/// Reads the labels, people and milestones the edit menus offer, once.
pub(crate) fn load_choices<V: Host>(this: &mut V, cx: &mut Context<V>) {
    let read = this.tools().choices.is_some() && !this.tools().choices_again;
    if read || this.tools()._choices_task.is_some() {
        return;
    }
    let store = this.forge_store().read(cx);
    if !store.can_push() {
        return;
    }
    let (Some((_, repo)), Some(forge)) = (store.remote().cloned(), store.forge(cx)) else {
        return;
    };
    let task = cx.spawn(async move |this, cx| {
        let read = smol::unblock(move || {
            // The three choice lists are independent: fetch together.
            std::thread::scope(|scope| {
                let labels = scope.spawn(|| forge.labels(&repo));
                let people = scope.spawn(|| forge.assignable(&repo));
                let milestones = scope.spawn(|| forge.milestones(&repo));
                let labels = labels
                    .join()
                    .map_err(|_| forge::ForgeError::Decode("labels read failed".into()))?;
                let people = people
                    .join()
                    .map_err(|_| forge::ForgeError::Decode("people read failed".into()))?;
                let milestones = milestones
                    .join()
                    .map_err(|_| forge::ForgeError::Decode("milestones read failed".into()))?;
                Ok::<_, forge::ForgeError>(Choices {
                    labels: labels?,
                    people: people?,
                    milestones: milestones?,
                })
            })
        })
        .await;
        this.update(cx, |this, cx| {
            let tools = this.tools_mut();
            tools._choices_task = None;
            tools.choices_again = false;
            match read {
                Ok(choices) => {
                    tools.choices = Some(choices);
                    tools.choices_error = None;
                }
                Err(error) => {
                    tools.choices_again = error.is_transient();
                    tools.choices = Some(Choices::default());
                    tools.choices_error = Some(error.to_string().into());
                }
            }
            cx.notify();
        })
        .ok();
    });
    this.tools_mut()._choices_task = Some(task);
}

// Comments ------------------------------------------------------------------

fn kind_tag(kind: CommentKind) -> &'static str {
    match kind {
        CommentKind::Issue => "issue-comment",
        CommentKind::Review => "review-comment",
    }
}

/// Something said: who, when, and the words.
pub(crate) struct Said<'a> {
    pub(crate) kind: CommentKind,
    pub(crate) id: u64,
    pub(crate) author: &'a str,
    pub(crate) body: &'a str,
    pub(crate) reactions: &'a [(Reaction, u64)],
}

/// A comment in its pieces, for whatever frame it goes in.
pub(crate) struct CommentParts {
    /// React and, for its author, Edit and Delete.
    pub(crate) tools: Vec<AnyElement>,
    /// Its words, or the box they are edited in.
    pub(crate) body: AnyElement,
    /// The reactions it got.
    pub(crate) reactions: Option<AnyElement>,
}

pub(crate) fn comment_parts<V: Host>(
    this: &V,
    said: &Said<'_>,
    cx: &mut Context<V>,
) -> CommentParts {
    let Said {
        kind,
        id,
        author,
        body,
        reactions,
    } = *said;
    let tag = kind_tag(kind);
    let key = id as usize;
    let tools = this.tools();
    if tools.editing_comment == Some((kind, id)) {
        let busy = this.writing("Saving the comment…");
        let buttons = vec![
            Button::new((tag, key))
                .label("Save")
                .primary()
                .small()
                .loading(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    save_comment(this, kind, id, window, cx);
                }))
                .into_any_element(),
            Button::new(("comment-cancel", key))
                .label("Cancel")
                .small()
                .ghost()
                .on_click(cx.listener(|this: &mut V, _, _, cx| {
                    this.tools_mut().editing_comment = None;
                    cx.notify();
                }))
                .into_any_element(),
        ];
        return CommentParts {
            tools: Vec::new(),
            body: write::composer(&tools.comment_box, buttons),
            reactions: None,
        };
    }
    let signed_in = this.forge_store().read(cx).login(cx);
    let pills: Vec<AnyElement> = reactions
        .iter()
        .map(|(reaction, count)| {
            let reaction = *reaction;
            h_flex()
                .id((tag, key * 16 + reaction as usize))
                .h(size::label_pill())
                .px(tight::LG)
                .gap(tight::MD)
                .items_center()
                .rounded_full()
                .border_1()
                .border_color(color::border_subtle())
                .text_size(text::xs())
                .text_color(color::text_secondary())
                .clickable_row()
                .child(reaction.emoji())
                .child(count.to_string())
                .on_click(cx.listener(move |this, _, window, cx| {
                    react(this, kind, id, reaction, window, cx);
                }))
                .into_any_element()
        })
        .collect();
    let mut tools: Vec<AnyElement> = Vec::new();
    if signed_in.is_some() {
        let weak = cx.entity().downgrade();
        tools.push(
            Button::new(("comment-react", key))
                .icon(Lucide::FaceSlightlySmilingPlus)
                .ghost()
                .xsmall()
                .tooltip("React")
                .dropdown_menu(move |mut menu, _, _| {
                    for reaction in Reaction::ALL {
                        let weak = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!(
                                "{} {}",
                                reaction.emoji(),
                                reaction.as_param()
                            ))
                            .on_click(move |_, window, cx| {
                                weak.update(cx, |this, cx| {
                                    react(this, kind, id, reaction, window, cx);
                                })
                                .ok();
                            }),
                        );
                    }
                    menu
                })
                .into_any_element(),
        );
    }
    if signed_in.as_deref() == Some(author) {
        let text = body.to_owned();
        tools.push(
            row_button(format!("comment-edit-{key}"), "Edit", Lucide::Pencil)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let tools = this.tools_mut();
                    tools.editing_comment = Some((kind, id));
                    let text = text.clone();
                    tools
                        .comment_box
                        .update(cx, |state, cx| state.set_value(text, window, cx));
                    let handle = tools.comment_box.focus_handle(cx);
                    window.focus(&handle, cx);
                    cx.notify();
                }))
                .into_any_element(),
        );
        let weak = cx.entity().downgrade();
        tools.push(
            row_button(format!("comment-delete-{key}"), "Delete", Lucide::Trash)
                .on_click(move |_, window, cx| {
                    let weak = weak.clone();
                    ui::confirm(
                        window,
                        cx,
                        "Delete this comment?",
                        "It is removed from GitHub for everyone.",
                        "Delete",
                        true,
                        move |window, cx| {
                            weak.update(cx, |this, cx| delete_comment(this, kind, id, window, cx))
                                .ok();
                        },
                    );
                })
                .into_any_element(),
        );
    }
    CommentParts {
        tools,
        body: prose((tag, key), body.to_owned(), &this.images(cx)),
        reactions: (!pills.is_empty()).then(|| {
            h_flex()
                .gap(space::s1())
                .items_center()
                .flex_wrap()
                .children(pills)
                .into_any_element()
        }),
    }
}

/// A comment in the conversation, as an event of its timeline.
pub(crate) fn comment_event<V: Host>(
    this: &V,
    comment: &Comment,
    last: bool,
    cx: &mut Context<V>,
) -> AnyElement {
    let parts = comment_parts(
        this,
        &Said {
            kind: CommentKind::Issue,
            id: comment.id,
            author: &comment.author,
            body: &comment.body,
            reactions: &comment.reactions,
        },
        cx,
    );
    timeline_item(
        avatar(&comment.author, 24.),
        comment_card(
            &comment.author,
            "commented",
            since(comment.created_at),
            parts.tools,
            parts.body,
            parts.reactions,
        ),
        last,
    )
}

/// The item's own description, as the first event of its conversation, or
/// the form that edits it.
pub(crate) fn description<V: Host>(
    this: &V,
    author: &str,
    body: Option<&str>,
    ago: String,
    last: bool,
    cx: &mut Context<V>,
) -> AnyElement {
    let form = edit_form(this, cx);
    let written = body.filter(|body| !body.trim().is_empty());
    let content = match (form, written) {
        (Some(form), _) => form,
        (None, Some(body)) => comment_card(
            author,
            "opened this",
            ago,
            Vec::new(),
            prose(
                ("item-body", this.item_number() as usize),
                body.to_owned(),
                &this.images(cx),
            ),
            None,
        ),
        (None, None) => comment_card(
            author,
            "opened this",
            ago,
            Vec::new(),
            div()
                .text_size(text::sm())
                .text_color(color::text_tertiary())
                .child("No description.")
                .into_any_element(),
            None,
        ),
    };
    timeline_item(avatar(author, 24.), content, last)
}

fn save_comment<V: Host>(
    this: &mut V,
    kind: CommentKind,
    id: u64,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let body = this.tools().comment_box.read(cx).value().trim().to_owned();
    if body.is_empty() {
        return;
    }
    let (store, need) = (this.forge_store().clone(), this.need());
    write::start(
        this,
        V::tab_writes,
        &store,
        "Saving the comment…",
        need,
        window,
        cx,
        move |forge, repo| forge.edit_comment(repo, kind, id, &body),
        |this, (), _, cx| {
            this.tools_mut().editing_comment = None;
            V::tab_writes(this).set_done("Comment saved");
            this.reread(cx);
        },
    );
}

fn delete_comment<V: Host>(
    this: &mut V,
    kind: CommentKind,
    id: u64,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let (store, need) = (this.forge_store().clone(), this.need());
    write::start(
        this,
        V::tab_writes,
        &store,
        "Deleting the comment…",
        need,
        window,
        cx,
        move |forge, repo| forge.delete_comment(repo, kind, id),
        |this, (), _, cx| {
            V::tab_writes(this).set_done("Comment deleted");
            this.reread(cx);
        },
    );
}

fn react<V: Host>(
    this: &mut V,
    kind: CommentKind,
    id: u64,
    reaction: Reaction,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let (store, need) = (this.forge_store().clone(), this.need());
    write::start(
        this,
        V::tab_writes,
        &store,
        "Reacting…",
        need,
        window,
        cx,
        move |forge, repo| forge.react(repo, kind, id, reaction),
        move |this, (), _, cx| {
            V::tab_writes(this).set_done(format!("Reacted {}", reaction.emoji()));
            this.reread(cx);
        },
    );
}

// The item ------------------------------------------------------------------

/// What the item has now, beside what was said about it.
#[derive(Clone, Default)]
pub(crate) struct Meta {
    pub(crate) labels: Vec<Label>,
    pub(crate) assignees: Vec<String>,
    pub(crate) milestone: Option<String>,
    /// The reviewers asked, for a pull request.
    pub(crate) reviewers: Option<Vec<String>>,
    /// Each reviewer's last say.
    pub(crate) reviews: Vec<(String, ReviewState)>,
}

/// The pencil that starts editing the title and description. `show` brings
/// the form on screen, where the tab doesn't already.
pub(crate) fn edit_button<V: Host>(
    title: String,
    body: String,
    show: fn(&mut V),
    cx: &mut Context<V>,
) -> AnyElement {
    ui::icon_button("item-edit", Lucide::Pencil, "Edit title and description")
        .on_click(cx.listener(move |this: &mut V, _, window, cx| {
            let (title, body) = (title.clone(), body.clone());
            show(this);
            let tools = this.tools_mut();
            tools.editing = true;
            tools
                .title
                .update(cx, |state, cx| state.set_value(title, window, cx));
            tools
                .body
                .update(cx, |state, cx| state.set_value(body, window, cx));
            let handle = tools.title.focus_handle(cx);
            window.focus(&handle, cx);
            cx.notify();
        }))
        .into_any_element()
}

/// The title and description boxes, while editing.
pub(crate) fn edit_form<V: Host>(this: &V, cx: &mut Context<V>) -> Option<AnyElement> {
    let tools = this.tools();
    if !tools.editing {
        return None;
    }
    let busy = this.writing("Saving…");
    Some(
        framed()
            .w_full()
            .p(space::s3())
            .gap(space::s2())
            .child(ui::field(&tools.title, cx))
            .child(ui::text_area(&tools.body, cx))
            .child(
                h_flex()
                    .gap(space::s2())
                    .child(
                        Button::new("item-save")
                            .label("Save")
                            .primary()
                            .small()
                            .loading(busy)
                            .on_click(cx.listener(|this: &mut V, _, window, cx| {
                                save_item(this, window, cx);
                            })),
                    )
                    .child(
                        Button::new("item-cancel")
                            .label("Cancel")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this: &mut V, _, _, cx| {
                                this.tools_mut().editing = false;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element(),
    )
}

fn save_item<V: Host>(this: &mut V, window: &mut Window, cx: &mut Context<V>) {
    let title = this
        .tools()
        .title
        .read(cx)
        .value()
        .replace(['\r', '\n'], " ")
        .trim()
        .to_owned();
    if title.is_empty() {
        V::tab_writes(this).set_error("A title is needed");
        cx.notify();
        return;
    }
    let body = this.tools().body.read(cx).value().to_string();
    let edit = IssueEdit {
        title: Some(title),
        body: Some(body),
        ..IssueEdit::default()
    };
    send_edit(this, edit, "Saved", window, cx, |this| {
        this.tools_mut().editing = false;
    });
}

fn send_edit<V: Host>(
    this: &mut V,
    edit: IssueEdit,
    done: &'static str,
    window: &mut Window,
    cx: &mut Context<V>,
    after: fn(&mut V),
) {
    let (store, need, number) = (this.forge_store().clone(), this.need(), this.item_number());
    write::start(
        this,
        V::tab_writes,
        &store,
        "Saving…",
        need,
        window,
        cx,
        move |forge, repo| forge.edit_issue(repo, number, &edit),
        move |this, (), _, cx| {
            after(this);
            V::tab_writes(this).set_done(done);
            this.reread(cx);
        },
    );
}

fn set_reviewers<V: Host>(
    this: &mut V,
    reviewer: String,
    asked: bool,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let (store, need, number) = (this.forge_store().clone(), this.need(), this.item_number());
    write::start(
        this,
        V::tab_writes,
        &store,
        "Asking for review…",
        need,
        window,
        cx,
        move |forge, repo| {
            let one = vec![reviewer];
            if asked {
                forge.set_reviewers(repo, number, &[], &one)
            } else {
                forge.set_reviewers(repo, number, &one, &[])
            }
        },
        move |this, (), _, cx| {
            V::tab_writes(this).set_done(if asked {
                "Review request removed"
            } else {
                "Review requested"
            });
            this.reread(cx);
        },
    );
}

/// A list toggled by one entry.
fn toggled(list: &[String], item: &str) -> Vec<String> {
    if list.iter().any(|entry| entry == item) {
        list.iter()
            .filter(|entry| *entry != item)
            .cloned()
            .collect()
    } else {
        let mut list = list.to_vec();
        list.push(item.to_owned());
        list
    }
}

/// The button that opens a section's menu.
fn menu_button(
    id: &'static str,
    tooltip: &'static str,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> AnyElement {
    Button::new(id)
        .icon(Lucide::Settings2)
        .xsmall()
        .ghost()
        .tooltip(tooltip)
        .dropdown_menu(menu)
        .into_any_element()
}

/// What a menu shows before the choices are read.
fn loading(menu: PopupMenu) -> PopupMenu {
    menu.item(PopupMenuItem::new("Loading…").disabled(true))
}

fn long(menu: PopupMenu) -> PopupMenu {
    menu.max_h(size::menu_height()).scrollable(true)
}

fn labels_menu<V: Host>(this: &V, labels: &[Label], cx: &Context<V>) -> AnyElement {
    let (weak, choices) = (cx.weak_entity(), this.tools().choices.clone());
    let current: Vec<String> = labels.iter().map(|label| label.name.clone()).collect();
    menu_button("item-labels", "Change labels", move |menu, _, _| {
        let Some(choices) = &choices else {
            return loading(menu);
        };
        let mut menu = long(menu);
        if choices.labels.is_empty() {
            menu = menu.item(PopupMenuItem::new("No labels in this repo").disabled(true));
        }
        for label in &choices.labels {
            let on = current.contains(&label.name);
            let next = toggled(&current, &label.name);
            let weak = weak.clone();
            menu = menu.item(PopupMenuItem::new(label.name.clone()).checked(on).on_click(
                move |_, window, cx| {
                    let edit = IssueEdit {
                        labels: Some(next.clone()),
                        ..IssueEdit::default()
                    };
                    weak.update(cx, |this, cx| {
                        send_edit(this, edit, "Labels changed", window, cx, |_| {});
                    })
                    .ok();
                },
            ));
        }
        menu
    })
}

fn assignees_menu<V: Host>(this: &V, assignees: &[String], cx: &Context<V>) -> AnyElement {
    let (weak, choices) = (cx.weak_entity(), this.tools().choices.clone());
    let current = assignees.to_vec();
    menu_button(
        "item-assignees",
        "Change who is assigned",
        move |menu, _, _| {
            let Some(choices) = &choices else {
                return loading(menu);
            };
            let mut menu = long(menu);
            for person in &choices.people {
                let on = current.contains(person);
                let next = toggled(&current, person);
                let weak = weak.clone();
                menu = menu.item(PopupMenuItem::new(person.clone()).checked(on).on_click(
                    move |_, window, cx| {
                        let edit = IssueEdit {
                            assignees: Some(next.clone()),
                            ..IssueEdit::default()
                        };
                        weak.update(cx, |this, cx| {
                            send_edit(this, edit, "Assignees changed", window, cx, |_| {});
                        })
                        .ok();
                    },
                ));
            }
            menu
        },
    )
}

fn milestone_menu<V: Host>(this: &V, current: Option<String>, cx: &Context<V>) -> AnyElement {
    let (weak, choices) = (cx.weak_entity(), this.tools().choices.clone());
    menu_button(
        "item-milestone",
        "Change the milestone",
        move |menu, _, _| {
            let Some(choices) = &choices else {
                return loading(menu);
            };
            let pick = |number: Option<u64>| {
                let weak = weak.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                    let edit = IssueEdit {
                        milestone: Some(number),
                        ..IssueEdit::default()
                    };
                    weak.update(cx, |this, cx| {
                        send_edit(this, edit, "Milestone changed", window, cx, |_| {});
                    })
                    .ok();
                }
            };
            let mut menu = long(menu).item(
                PopupMenuItem::new("No milestone")
                    .checked(current.is_none())
                    .on_click(pick(None)),
            );
            for milestone in &choices.milestones {
                menu = menu.item(
                    PopupMenuItem::new(milestone.title.clone())
                        .checked(current.as_deref() == Some(milestone.title.as_str()))
                        .on_click(pick(Some(milestone.number))),
                );
            }
            menu
        },
    )
}

fn reviewers_menu<V: Host>(this: &V, asked: &[String], cx: &Context<V>) -> AnyElement {
    let (weak, choices) = (cx.weak_entity(), this.tools().choices.clone());
    let login = this.forge_store().read(cx).login(cx);
    let current = asked.to_vec();
    menu_button("item-reviewers", "Ask for a review", move |menu, _, _| {
        let Some(choices) = &choices else {
            return loading(menu);
        };
        let mut menu = long(menu);
        // GitHub doesn't let the author be asked; the signed-in account is
        // left out too.
        let others: Vec<&String> = choices
            .people
            .iter()
            .filter(|person| Some(person.as_str()) != login.as_deref())
            .collect();
        if others.is_empty() {
            menu = menu.item(PopupMenuItem::new("No one else here can review").disabled(true));
        }
        for person in others {
            let asked = current.contains(person);
            let (weak, person) = (weak.clone(), person.clone());
            menu = menu.item(PopupMenuItem::new(person.clone()).checked(asked).on_click(
                move |_, window, cx| {
                    let person = person.clone();
                    weak.update(cx, |this, cx| {
                        set_reviewers(this, person, asked, window, cx);
                    })
                    .ok();
                },
            ));
        }
        menu
    })
}

/// A reviewer and where their review is.
fn reviewer(login: &str, state: Option<ReviewState>) -> AnyElement {
    let (kind, tint, words) = match state {
        Some(state) => review_face(state),
        None => (Glyph::Queued, color::text_tertiary(), "Hasn't reviewed yet"),
    };
    h_flex()
        .id(SharedString::from(format!("reviewer-{login}")))
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .items_center()
        .child(person(login).flex_1())
        .child(resting(kind, 14., tint))
        .tooltip(move |window, cx| Tooltip::new(words).build(window, cx))
        .into_any_element()
}

/// Who and what is attached to the item: reviewers, assignees, labels and
/// milestone, each with the menu that changes it where the account may. A
/// column beside the conversation when there is room (`wide`), a band over
/// it when there isn't.
pub(crate) fn details<V: Host>(
    this: &V,
    meta: &Meta,
    wide: bool,
    cx: &mut Context<V>,
) -> AnyElement {
    let can_push = this.forge_store().read(cx).can_push();
    let section = |title: &'static str, menu: Option<AnyElement>, content: Vec<AnyElement>| {
        let empty = content.is_empty();
        v_flex()
            .min_w_0()
            .p(space::s3())
            .gap(space::s2())
            .when(!wide, |section| {
                section.flex_1().min_w(tokens::github::DETAIL)
            })
            .child(
                h_flex()
                    .h(tokens::github::DETAIL_HEAD)
                    .items_center()
                    .text_size(text::xs())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color::text_tertiary())
                    .child(div().flex_1().child(title))
                    .children(menu),
            )
            .children(content)
            .when(empty, |section| {
                section.child(div().text_color(color::text_tertiary()).child("None"))
            })
    };
    let mut sections = Vec::new();
    if let Some(asked) = &meta.reviewers {
        let mut rows: Vec<AnyElement> = meta
            .reviews
            .iter()
            .filter(|(login, _)| !asked.contains(login))
            .map(|(login, state)| reviewer(login, Some(*state)))
            .collect();
        rows.extend(asked.iter().map(|login| reviewer(login, None)));
        sections.push(section(
            "Reviewers",
            can_push.then(|| reviewers_menu(this, asked, cx)),
            rows,
        ));
    }
    sections.push(section(
        "Assignees",
        can_push.then(|| assignees_menu(this, &meta.assignees, cx)),
        meta.assignees
            .iter()
            .map(|login| person(login).into_any_element())
            .collect(),
    ));
    let chips = (!meta.labels.is_empty()).then(|| {
        h_flex()
            .gap(space::s1())
            .flex_wrap()
            .children(
                meta.labels
                    .iter()
                    .map(|label| label_chip(&label.name, &label.color)),
            )
            .into_any_element()
    });
    sections.push(section(
        "Labels",
        can_push.then(|| labels_menu(this, &meta.labels, cx)),
        chips.into_iter().collect(),
    ));
    sections.push(section(
        "Milestone",
        can_push.then(|| milestone_menu(this, meta.milestone.clone(), cx)),
        meta.milestone
            .iter()
            .map(|milestone| {
                fact(Lucide::Milestone, milestone.clone())
                    .text_color(color::text())
                    .into_any_element()
            })
            .collect(),
    ));
    let error = this.tools().choices_error.clone().map(|error| {
        div()
            .px(space::s3())
            .pb(space::s3())
            .text_size(text::xs())
            .text_color(color::warning())
            .child(format!("Couldn't read the choices: {error}"))
    });
    let card = framed()
        .rounded(radius::LG)
        .text_size(text::sm())
        .text_color(color::text_secondary());
    if wide {
        let rows = sections.into_iter().enumerate().map(|(ix, section)| {
            section.when(ix > 0, |section| {
                section.border_t_1().border_color(color::border_subtle())
            })
        });
        card.w(px(DETAILS_WIDTH))
            .flex_shrink_0()
            .children(rows)
            .children(error)
            .into_any_element()
    } else {
        card.w_full()
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .flex_wrap()
                    .children(sections),
            )
            .children(error)
            .into_any_element()
    }
}

/// The conversation and the item's details: side by side when there is
/// room, else the details first.
pub(crate) fn beside(details: AnyElement, conversation: AnyElement, wide: bool) -> AnyElement {
    if wide {
        h_flex()
            .w_full()
            .items_start()
            .gap(space::s6())
            .child(v_flex().flex_1().min_w_0().child(conversation))
            .child(details)
            .into_any_element()
    } else {
        v_flex()
            .w_full()
            .gap(space::s4())
            .child(details)
            .child(conversation)
            .into_any_element()
    }
}

/// A tab's reply box: held at its bottom, as wide as the conversation.
pub(crate) fn pinned(reply: AnyElement) -> AnyElement {
    h_flex()
        .w_full()
        .flex_shrink_0()
        .justify_center()
        .border_t_1()
        .border_color(color::border_subtle())
        .child(
            div()
                .w_full()
                .max_w(px(CONVERSATION_WIDTH))
                .px(space::s4())
                .py(space::s3())
                .child(reply),
        )
        .into_any_element()
}

/// How wide the details are beside the conversation.
pub(crate) const DETAILS_WIDTH: f32 = 240.;

/// How wide a tab is before its details go beside the conversation.
pub(crate) const WIDE: f32 = 860.;

/// How wide a conversation and its details grow.
pub(crate) const CONVERSATION_WIDTH: f32 = 1040.;
