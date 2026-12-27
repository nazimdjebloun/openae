//! An issue in a tab: its title and state, labels, assignees and
//! milestone, the description and the conversation. Read when opened and
//! again when the list shows it changed. Not saved with the layout.

use forge::{CloseReason, Comment, Issue, IssueState};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelState};
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString,
    Subscription, Window, div, px,
};

use super::forge_store::{ForgeChanged, ForgeStore};
use super::panel::{Need, explain, explain_write, issue_icon, since};
use super::reads::{Lane, Reads};
use super::tools::{self, Host, Meta, Tools};
use super::widgets::{
    Head, avatar, fact, framed, icon_node, merged_tint, page, placeholder, skeleton_comments,
    skeleton_details, skeleton_page, tab_header, timeline_item, trouble, width_of,
};
use super::write::{self, Writes};
use crate::tab::{TabActivated, TabPanel};
use crate::ui::glyph::Glyph;
use crate::ui::{self, Button, color, mark_chip, size, space, text, tight};

#[derive(Clone)]
struct Read {
    issue: Issue,
    comments: Vec<Comment>,
}

pub struct IssuePanel {
    store: Entity<ForgeStore>,
    number: u64,
    read: Option<Read>,
    error: Option<SharedString>,
    reads: Reads,
    /// There was no sign-in to read with: read once there is.
    waiting: bool,
    /// The reply box under the conversation.
    reply: Entity<TextareaState>,
    writes: Writes,
    tools: Tools,
    /// The conversation's scroll.
    scroll: ScrollHandle,
    /// There is room for the details beside the conversation.
    wide: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Host for IssuePanel {
    fn forge_store(&self) -> &Entity<ForgeStore> {
        &self.store
    }

    fn tab_writes(this: &mut Self) -> &mut Writes {
        &mut this.writes
    }

    fn writing(&self, busy: &str) -> bool {
        self.writes.doing(busy)
    }

    fn tools(&self) -> &Tools {
        &self.tools
    }

    fn tools_mut(&mut self) -> &mut Tools {
        &mut self.tools
    }

    fn item_number(&self) -> u64 {
        self.number
    }

    fn need(&self) -> Need {
        Need::Issues
    }

    fn reread(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        write::again_soon(cx, Self::refresh);
    }
}

impl EventEmitter<PanelEvent> for IssuePanel {}
impl EventEmitter<TabActivated> for IssuePanel {}

impl Focusable for IssuePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for IssuePanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "github-issue"
    }

    fn dump(&self, cx: &App) -> PanelState {
        let number = Some(self.number);
        self.store.read(cx).saved_tab(self.panel_name(), number, cx)
    }
}

impl IssuePanel {
    pub fn new(
        store: Entity<ForgeStore>,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let reply = write::reply_state("Leave a comment (Markdown)", window, cx);
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(TabActivated)),
            cx.subscribe(&reply, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&store, |this: &mut Self, store, _: &ForgeChanged, cx| {
                if this.waiting {
                    this.refresh(cx);
                    return;
                }
                let listed = store.read(cx).issues().value().and_then(|issues| {
                    issues
                        .iter()
                        .find(|issue| issue.number == this.number)
                        .map(|issue| issue.updated_at)
                });
                let shown = this.read.as_ref().map(|read| read.issue.updated_at);
                if let (Some(listed), Some(shown)) = (listed, shown)
                    && listed > shown
                {
                    this.refresh(cx);
                }
            }),
        ];
        let mut this = Self {
            store,
            number,
            read: None,
            error: None,
            reads: Reads::default(),
            waiting: false,
            reply,
            writes: Writes::default(),
            tools: Tools::new(window, cx),
            scroll: ScrollHandle::new(),
            wide: true,
            focus,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    pub fn store(&self) -> &Entity<ForgeStore> {
        &self.store
    }

    pub fn title(&self) -> SharedString {
        match &self.read {
            Some(read) => format!("#{} {}", self.number, read.issue.title.trim()).into(),
            None => format!("Issue #{}", self.number).into(),
        }
    }

    const READS: Lane<Self> = Lane {
        reads: |this| &mut this.reads,
        again: Self::refresh,
        done: |_, _| {},
    };

    /// The user asks for it anew: a read that looks stuck is given up.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if Self::READS.give_up(self) {
            self.store.read(cx).reconnect(cx);
        }
        self.error = None;
        self.refresh(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let client = self.store.read(cx).client(cx);
        self.waiting = client.is_err();
        let (repo, forge) = match client {
            Ok(client) => client,
            Err(note) => {
                self.error = Some(note);
                cx.notify();
                return;
            }
        };
        if !Self::READS.begin(self, cx) {
            return;
        }
        let number = self.number;
        Self::READS.read(
            self,
            cx,
            move || {
                // Issue and comments are independent reads: ask together.
                std::thread::scope(|scope| {
                    let issue = scope.spawn(|| forge.issue(&repo, number));
                    let comments = forge.comments(&repo, number);
                    let issue = issue
                        .join()
                        .map_err(|_| forge::ForgeError::Decode("issue read failed".into()))?;
                    Ok(Read {
                        issue: issue?,
                        comments: comments?,
                    })
                })
            },
            |this, answer, cx| match answer {
                Ok(read) => {
                    this.read = Some(read);
                    this.error = None;
                    this.tools_mut().reload_images();
                    tools::load_choices(this, cx);
                }
                Err(error) => this.error = Some(explain(&error, Need::Issues).into()),
            },
        );
        cx.notify();
    }
}

impl IssuePanel {
    fn reply_text(&self, cx: &App) -> String {
        self.reply.read(cx).value().trim().to_owned()
    }

    fn landed(&mut self, done: &str, clear: bool, window: &mut Window, cx: &mut Context<Self>) {
        if clear {
            self.reply
                .update(cx, |reply, cx| reply.set_value("", window, cx));
        }
        self.writes.set_done(done.to_owned());
        self.refresh(cx);
        write::again_soon(cx, Self::refresh);
    }

    fn comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.reply_text(cx);
        if body.is_empty() {
            return;
        }
        let (number, store) = (self.number, self.store.clone());
        write::start(
            self,
            Self::tab_writes,
            &store,
            "Commenting…",
            Need::Issues,
            window,
            cx,
            move |forge, repo| forge.add_comment(repo, number, &body),
            |this, _, window, cx| this.landed("Commented", true, window, cx),
        );
    }

    /// Asks, then closes: like the pull-request close, never one misclick
    /// (and a comment in the box is posted as part of the same act).
    fn confirm_close(&mut self, reason: CloseReason, window: &mut Window, cx: &mut Context<Self>) {
        let commented = !self.reply_text(cx).trim().is_empty();
        let this = cx.weak_entity();
        ui::confirm(
            window,
            cx,
            "Close this issue?",
            if commented {
                "The comment in the box is posted, then the issue is \
                 closed. It can be reopened later."
            } else {
                "The issue is closed. It can be reopened later."
            },
            "Close issue",
            true,
            move |window, cx| {
                this.update(cx, |this, cx| this.set_open(false, reason, window, cx))
                    .ok();
            },
        );
    }

    /// Closes (as `reason`) or reopens; a comment in the box goes first.
    fn set_open(
        &mut self,
        open: bool,
        reason: CloseReason,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = self.reply_text(cx);
        let (number, store) = (self.number, self.store.clone());
        let done = match (open, reason) {
            (true, _) => "Reopened",
            (false, CloseReason::Completed) => "Closed as completed",
            (false, CloseReason::NotPlanned) => "Closed as not planned",
        };
        let commented = !body.is_empty();
        write::start(
            self,
            Self::tab_writes,
            &store,
            if open { "Reopening…" } else { "Closing…" },
            Need::Issues,
            window,
            cx,
            move |forge, repo| {
                if !commented {
                    return forge.set_issue_open(repo, number, open, reason).map(Ok);
                }
                forge.add_comment(repo, number, &body)?;
                // The comment is posted: a failure from here on must not
                // leave it in the box to be posted again.
                Ok(forge.set_issue_open(repo, number, open, reason))
            },
            move |this, changed, window, cx| {
                this.landed(done, commented, window, cx);
                if let Err(error) = changed {
                    let why = explain_write(&error, Need::Issues);
                    this.writes.set_error(format!(
                        "The comment was posted, but the issue wasn't changed: {why}"
                    ));
                }
            },
        );
    }

    /// The reply box and closing or reopening, for someone signed in.
    fn reply_box(&self, issue: &Issue, cx: &mut Context<Self>) -> Option<AnyElement> {
        let store = self.store.read(cx);
        let login = store.login(cx)?;
        let may_close = store.can_push() || login == issue.author;
        let empty = self.reply_text(cx).is_empty();
        let busy = self.writes.busy();
        let mut buttons: Vec<AnyElement> = vec![
            Button::new("issue-comment")
                .label("Comment")
                .primary()
                .small()
                .disabled(busy || empty)
                .loading(self.writes.doing("Commenting…"))
                .on_click(cx.listener(|this, _, window, cx| this.comment(window, cx)))
                .into_any_element(),
            div().flex_1().into_any_element(),
        ];
        if may_close {
            if issue.state == IssueState::Open {
                let this = cx.entity().downgrade();
                // The row runs from the right.
                buttons.push(
                    Button::new("issue-close-how")
                        .icon(Lucide::ChevronDown)
                        .small()
                        .ghost()
                        .disabled(busy)
                        .tooltip("Close as…")
                        .dropdown_menu(move |menu, _, _| {
                            let (done, not_planned) = (this.clone(), this.clone());
                            menu.item(PopupMenuItem::new("Close as completed…").on_click(
                                move |_, window, cx| {
                                    done.update(cx, |this, cx| {
                                        this.confirm_close(CloseReason::Completed, window, cx);
                                    })
                                    .ok();
                                },
                            ))
                            .item(
                                PopupMenuItem::new("Close as not planned…").on_click(
                                    move |_, window, cx| {
                                        not_planned
                                            .update(cx, |this, cx| {
                                                this.confirm_close(
                                                    CloseReason::NotPlanned,
                                                    window,
                                                    cx,
                                                );
                                            })
                                            .ok();
                                    },
                                ),
                            )
                        })
                        .into_any_element(),
                );
                buttons.push(
                    Button::new("issue-close")
                        .label(if empty {
                            "Close issue"
                        } else {
                            "Close with comment"
                        })
                        .small()
                        .ghost()
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm_close(CloseReason::Completed, window, cx);
                        }))
                        .into_any_element(),
                );
            } else {
                buttons.push(
                    Button::new("issue-reopen")
                        .label("Reopen issue")
                        .small()
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_open(true, CloseReason::Completed, window, cx);
                        }))
                        .into_any_element(),
                );
            }
        }
        Some(tools::pinned(write::composer(&self.reply, buttons)))
    }
}

impl IssuePanel {
    fn header(&self, issue: &Issue, cx: &mut Context<Self>) -> AnyElement {
        let (icon, tint) = issue_icon(issue);
        let state = mark_chip(
            match issue.state {
                IssueState::Open => "Open",
                IssueState::Closed => "Closed",
                IssueState::NotPlanned => "Not planned",
            },
            Icon::new(icon).size(size::icon_xs()).text_color(tint),
            tint.into(),
        );
        let may_edit = {
            let store = self.store.read(cx);
            store.can_push() || store.login(cx).as_deref() == Some(issue.author.as_str())
        };
        let mut buttons = Vec::new();
        if may_edit {
            buttons.push(tools::edit_button::<Self>(
                issue.title.clone(),
                issue.body.clone().unwrap_or_default(),
                |_| {},
                cx,
            ));
        }
        let (url, link) = (issue.url.clone(), issue.url.clone());
        buttons.push(
            ui::icon_button("issue-refresh", Lucide::RefreshCw, "Refresh")
                .on_click(cx.listener(|this, _, _, cx| this.restart(cx)))
                .into_any_element(),
        );
        buttons.push(
            ui::copy_button("issue-copy", "Copy link", move |_| link.clone()).into_any_element(),
        );
        buttons.push(
            ui::icon_button("issue-web", Lucide::ExternalLink, "Open on GitHub")
                .on_click(move |_, _, cx| cx.open_url(&url))
                .into_any_element(),
        );
        let who = h_flex()
            .gap(tight::LG)
            .items_center()
            .child(avatar(&issue.author, 18.))
            .child(div().text_color(color::text()).child(issue.author.clone()));
        let mut facts = vec![
            who.into_any_element(),
            fact(Lucide::Clock, format!("opened {}", since(issue.created_at))).into_any_element(),
        ];
        if issue.comments > 0 {
            facts.push(
                fact(
                    Lucide::MessageSquare,
                    match issue.comments {
                        1 => "1 comment".to_owned(),
                        count => format!("{count} comments"),
                    },
                )
                .into_any_element(),
            );
        }
        tab_header(Head {
            id: "issue",
            state,
            title: issue.title.trim().to_owned().into(),
            number: format!("#{}", issue.number),
            updating: self.reads.going(),
            tools: buttons,
            facts,
            actions: Vec::new(),
        })
    }

    /// The description, then what was said, and how it ended.
    fn conversation(&self, read: &Read, cx: &mut Context<Self>) -> AnyElement {
        let issue = &read.issue;
        let over = match issue.state {
            IssueState::Open => None,
            IssueState::Closed => Some((Lucide::CircleCheck, merged_tint(), "Closed as completed")),
            IssueState::NotPlanned => Some((
                Lucide::CircleX,
                color::text_secondary(),
                "Closed as not planned",
            )),
        };
        let ends = over.is_none();
        let count = read.comments.len();
        let mut column = v_flex().w_full().min_w_0().child(tools::description(
            self,
            &issue.author,
            issue.body.as_deref(),
            since(issue.created_at),
            ends && count == 0,
            cx,
        ));
        for (ix, comment) in read.comments.iter().enumerate() {
            column = column.child(tools::comment_event(
                self,
                comment,
                ends && ix + 1 == count,
                cx,
            ));
        }
        column
            .children(over.map(|(icon, tint, words)| {
                timeline_item(
                    icon_node(icon, tint),
                    framed()
                        .px(space::s3())
                        .py(space::s2())
                        .text_size(text::sm())
                        .text_color(color::text())
                        .child(words)
                        .into_any_element(),
                    true,
                )
            }))
            .into_any_element()
    }
}

impl Render for IssuePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Measured before anything is read too, so what stands in for the
        // page takes the shape the page will.
        let view = cx.weak_entity();
        let room = width_of(move |width, window, cx| {
            let wide = width >= px(tools::WIDE);
            view.update(cx, |this, cx| {
                if this.wide != wide {
                    this.wide = wide;
                    cx.notify();
                    window.request_animation_frame();
                }
            })
            .ok();
        });
        let Some(read) = self.read.clone() else {
            let body = match self.error.clone() {
                Some(error) => placeholder(
                    Glyph::Error,
                    format!("Couldn't read issue #{}", self.number),
                    Some(error),
                    Some(
                        Button::new("issue-retry")
                            .label("Try again")
                            .retry()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.restart(cx)))
                            .into_any_element(),
                    ),
                ),
                None => skeleton_page(
                    0,
                    tools::CONVERSATION_WIDTH,
                    tools::beside(skeleton_details(self.wide), skeleton_comments(3), self.wide),
                ),
            };
            let slow = self.reads.slow() && self.error.is_none();
            return v_flex()
                .relative()
                .size_full()
                .track_focus(&self.focus)
                .child(room)
                .children(trouble(
                    None,
                    slow,
                    cx.listener(|this, _, _, cx| this.restart(cx)),
                ))
                .child(body)
                .into_any_element();
        };
        let issue = &read.issue;
        let strip = write::strip(self, Self::tab_writes, window, cx);
        let meta = Meta {
            labels: issue.labels.clone(),
            assignees: issue.assignees.clone(),
            milestone: issue.milestone.clone(),
            reviewers: None,
            reviews: Vec::new(),
        };
        let details = tools::details(self, &meta, self.wide, cx);
        let conversation = self.conversation(&read, cx);
        v_flex()
            .relative()
            .size_full()
            .min_w_0()
            .track_focus(&self.focus)
            .child(room)
            .child(self.header(issue, cx))
            .child(strip)
            .children(trouble(
                self.error.clone(),
                false,
                cx.listener(|this, _, _, cx| this.restart(cx)),
            ))
            .child(
                div()
                    .w_full()
                    .h(size::hairline())
                    .flex_shrink_0()
                    .bg(color::border_subtle()),
            )
            .child(page(
                "issue-scroll",
                &self.scroll,
                tools::CONVERSATION_WIDTH,
                tools::beside(details, conversation, self.wide),
            ))
            .children(self.reply_box(issue, cx))
            .into_any_element()
    }
}

impl TabPanel for IssuePanel {
    fn unsaved(&self, cx: &App) -> Option<SharedString> {
        let written = write::has_text(&self.reply, cx) || self.tools.has_draft(cx);
        written.then(|| "What you've written here hasn't been sent. It will be lost.".into())
    }

    fn tab_face(&self, _cx: &App) -> (SharedString, AnyElement) {
        let icon = match &self.read {
            Some(read) => {
                let (state, tint) = issue_icon(&read.issue);
                crate::tab::tab_icon(state).text_color(tint)
            }
            None => crate::tab::tab_icon(gpui_kit::assets::IconName::CircleDot),
        };
        (self.title(), icon.into_any_element())
    }
}
