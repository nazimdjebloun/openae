//! The composer: the multiline message box anchored to the bottom of a chat
//! tab.
//!
//! One quiet card holds the auto-growing textarea and a compact toolbar with
//! the permission and model pickers, a shortcut hint and the send or
//! stop action. The card itself carries the focus border; there is no extra
//! outer form container.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, BoxShadow, ClickEvent, Div, Entity, FontWeight, Hsla,
    IntoElement, Pixels, Rgba, Role, SharedString, TestSupportExt as _, Window, div,
    ease_out_quint, point, px, relative,
};

use crate::chat::store::HarnessKind;
use crate::chat::ui::COLUMN_WIDTH;
use crate::chat::ui::brand::Harness;
use crate::chat::ui::harness_picker::HarnessPicker;
use crate::ui::glyph::{Glyph, drawing, glyph, on, once, pop, snap, swap};
use crate::ui::motion;
use crate::ui::pictures::{self, Picture, thumbnail};
use crate::ui::runtime::mix;
use crate::ui::tight;
use crate::ui::tokens;
use crate::ui::tokens::{color, radius, size, space, text};

/// A file or an open tab riding along with the message, as the composer's
/// card shows it.
#[derive(Clone)]
pub struct Attachment {
    /// The file, or for a tab what stands for it.
    pub path: std::path::PathBuf,
    pub name: SharedString,
    /// A short line under the name: the size, or a folder's contents.
    pub detail: SharedString,
    pub kind: AttachmentKind,
}

/// What an attachment is, which decides its card's icon and tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentKind {
    Pdf,
    Image,
    Folder,
    Spreadsheet,
    Code,
    Text,
    /// An open terminal.
    Terminal,
    /// An open browser page.
    Page,
    /// Another chat, with this agent.
    Chat(HarnessKind),
}

impl AttachmentKind {
    /// The kind a path reads as, by folder-ness and extension.
    pub fn from_path(path: &Path) -> Self {
        if path.is_dir() {
            return Self::Folder;
        }
        Self::from_name(path)
    }

    /// The kind a file's name reads as, without asking the disk.
    pub fn from_name(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref()
        {
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "avif") => {
                Self::Image
            }
            Some("pdf") => Self::Pdf,
            Some("csv" | "tsv" | "xls" | "xlsx" | "ods") => Self::Spreadsheet,
            Some(
                "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "py" | "go" | "java" | "c" | "h"
                | "cpp" | "hpp" | "cc" | "cs" | "rb" | "php" | "sh" | "json" | "yaml" | "yml"
                | "toml" | "md" | "html" | "htm" | "css" | "scss" | "sql" | "lua" | "swift" | "kt"
                | "scala" | "vue" | "svelte",
            ) => Self::Code,
            _ => Self::Text,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Image => "Image",
            Self::Folder => "Folder",
            Self::Spreadsheet => "Spreadsheet",
            Self::Code => "Code",
            Self::Text => "Text",
            Self::Terminal => "Terminal",
            Self::Page => "Browser page",
            Self::Chat(_) => "Chat",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Pdf | Self::Text => IconName::FileText,
            Self::Image => IconName::Image,
            Self::Folder => IconName::Folder,
            Self::Spreadsheet => IconName::FileSpreadsheet,
            Self::Code => IconName::FileCode,
            Self::Terminal => IconName::SquareTerminal,
            Self::Page => IconName::Globe,
            Self::Chat(_) => IconName::MessageSquare,
        }
    }

    fn tint(self) -> Hsla {
        match self {
            Self::Pdf => color::danger().into(),
            Self::Image => color::info().into(),
            Self::Folder => color::warning().into(),
            Self::Spreadsheet => color::success().into(),
            Self::Code => color::accent().into(),
            Self::Text => color::text_secondary().into(),
            Self::Terminal => color::success().into(),
            Self::Page | Self::Chat(_) => color::info().into(),
        }
    }
}

/// How far a popup opened from the composer's toolbar sits above it: clear of
/// the whole card rather than over the input. Past the grown textarea (2 to 8
/// lines at the composer's line height, wrapped lines estimated from the
/// text's length) and the card's padding, with a small gap to its border.
pub fn popup_offset(input: Option<&Entity<TextareaState>>, cx: &App) -> Pixels {
    let lines = input.map_or(2, |input| {
        let value = input.read(cx).value();
        let wrapped = value.chars().count().div_ceil(90).max(1);
        value.lines().count().max(wrapped).clamp(2, 8)
    });
    tokens::chat::POPUP_ABOVE + text::base() * 1.65 * lines as f32
}

/// The composer card: the auto-growing input and a toolbar (attach,
/// permissions, model, send) inside one raised, heavily rounded card, with a
/// quiet footer row under it: what the agent may do unasked (`note`) on the
/// left, the shortcut hint on the right. Attached files wait in a tray the
/// card sits in the lower part of. `drawer` stands on the card's top edge.
///
/// `on_send`, `on_stop`, `on_attach` and `on_remove_attachment` are the
/// chat's own actions. `place` picks the folder of a chat that hasn't begun.
#[allow(clippy::too_many_arguments)]
pub fn composer(
    input: &Entity<TextareaState>,
    picker: &Entity<HarnessPicker>,
    mode_picker: Option<AnyElement>,
    permission_picker: Option<AnyElement>,
    place: Option<AnyElement>,
    running: bool,
    can_send: bool,
    focused: bool,
    attachments: &[Attachment],
    hint_override: Option<SharedString>,
    on_send: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_stop: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_attach: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_remove_attachment: impl Fn(usize, &ClickEvent, &mut Window, &mut App) + 'static,
    note: Option<(SharedString, Rgba)>,
    drawer: Option<AnyElement>,
) -> AnyElement {
    let on_remove_attachment: OnRemove = std::rc::Rc::new(on_remove_attachment);
    let hint: SharedString = if let Some(hint) = hint_override {
        hint
    } else if running {
        SharedString::from("Agent is working — stop to interrupt")
    } else {
        SharedString::from("Enter to send · Shift+Enter for new line")
    };

    let action = SendButton {
        running,
        can_send,
        on_send: Box::new(on_send),
        on_stop: Box::new(on_stop),
    };

    let attach_button = div()
        .id("chat-attach")
        .role(Role::Button)
        .aria_label("Attach files or folders")
        .tab_index(0)
        .focus_visible(|button| button.border_2().border_color(color::accent()))
        .flex_shrink_0()
        .size(size::chat_action())
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .text_color(color::text_secondary())
        .hover(|button| button.bg(color::hover()).text_color(color::text()))
        .on_click(on_attach)
        .tooltip(move |window, cx| Tooltip::new("Attach files or folders").build(window, cx))
        .child(
            Icon::new(IconName::Paperclip)
                .size(size::icon_sm())
                .text_color(color::text_secondary()),
        );

    let toolbar = h_flex()
        .w_full()
        .min_w_0()
        .min_h(size::chat_composer_bar())
        .px(space::s2())
        .pb(space::s2())
        .gap(space::s1())
        .items_center()
        .child(attach_button)
        .children(mode_picker)
        .children(permission_picker)
        .children(place)
        // The picker is the flexible middle item (its trigger slot, see
        // `HarnessPicker`), with the pill justified to the end of it.
        .child(picker.clone())
        .child(action);

    // Not clipped: the card's light reaches past the room around it.
    v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .items_center()
        .px(space::s4())
        .pb(space::s4())
        .pt(space::s2())
        .children(drawer.map(|drawer| {
            div()
                .w_full()
                .min_w_0()
                .max_w(COLUMN_WIDTH)
                .flex_shrink_0()
                .child(drawer)
        }))
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .max_w(COLUMN_WIDTH)
                .rounded(CARD_RADIUS)
                // The tray runs on behind the card, which is see-through:
                // ending it part way down would draw a line across the input.
                .when(!attachments.is_empty(), |tray| {
                    tray.relative()
                        .bg(color::panel())
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(CARD_RADIUS)
                                .border_1()
                                .border_color(color::border_subtle()),
                        )
                        .child(attachment_tray(attachments, &on_remove_attachment))
                })
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .rounded(CARD_RADIUS)
                        .border_1()
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .px(space::s3())
                                .pt(space::s3())
                                .pb(space::s1())
                                .child(
                                    Textarea::new(input)
                                        .appearance(false)
                                        .bordered(false)
                                        .small()
                                        .text_size(text::base())
                                        .line_height(relative(1.65)),
                                ),
                        )
                        .child(toolbar)
                        .with_spring("composer-edge", snap(on(focused)), |card, v| {
                            // In use it is lifted rather than outlined: a
                            // lighter fill, a faint edge and a trace of light
                            // around it.
                            let lit = v.clamp(0., 1.);
                            card.bg(mix(color::chat_card(), color::overlay(), 0.5 * lit))
                                .border_color(mix(
                                    color::border_subtle(),
                                    color::accent(),
                                    0.12 * lit,
                                ))
                                .shadow(vec![BoxShadow {
                                    color: color::accent().opacity(0.015 * lit).into(),
                                    offset: point(px(0.), px(0.)),
                                    blur_radius: tokens::chat::COMPOSER_SHADOW,
                                    spread_radius: px(0.),
                                    inset: false,
                                }])
                        }),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .max_w(COLUMN_WIDTH)
                .px(space::s1())
                .pt(space::s1())
                .gap(space::s2())
                .items_center()
                .text_size(text::xs())
                .child(
                    div()
                        .id("composer-note")
                        .flex_1()
                        .min_w_0()
                        .children(note.map(|(words, tint)| {
                            swap(
                                format!("composer-note-{words}"),
                                div().truncate().text_color(tint).child(words),
                            )
                        })),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(color::text_tertiary())
                        .child(hint),
                ),
        )
        .into_any_element()
}

/// The strip at an attachment's right end, which takes it out.
#[derive(Clone, Copy)]
pub struct Removal<'a> {
    pub at: usize,
    /// What taking it out is called.
    pub words: &'static str,
    pub icon: IconName,
    pub on_remove: &'a OnRemove,
}

/// Takes the attachment at an index out of the message.
pub type OnRemove = std::rc::Rc<dyn Fn(usize, &ClickEvent, &mut Window, &mut App)>;

/// Opens an attachment: its picture, or the chat it is.
pub type OnOpen = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

/// The corners of the input's card and of the tray around it.
pub const CARD_RADIUS: Pixels = px(20.);

/// The height of an attachment's chip, and of the picture in it.
const CHIP: Pixels = px(52.);
const CHIP_THUMB: Pixels = px(40.);
/// The size the icons are drawn for: at any other, their lines fall between
/// pixels and blur.
const CHIP_ICON: Pixels = px(24.);

/// The attached files over the input. They wrap, and past two rows the tray
/// scrolls rather than push the conversation away.
fn attachment_tray(attachments: &[Attachment], on_remove: &OnRemove) -> impl IntoElement {
    // A click on one picture can step on to the others.
    let shown: Vec<usize> = (0..attachments.len())
        .filter(|&ix| shows_picture(&attachments[ix]))
        .collect();
    let pictures: std::rc::Rc<[Picture]> =
        shown.iter().map(|&ix| picture(&attachments[ix])).collect();
    div()
        .id("composer-tray")
        .w_full()
        .max_h(CHIP * 2. + space::s2() * 3.)
        .overflow_y_scroll()
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(space::s2())
                .p(space::s2())
                .children(attachments.iter().enumerate().map(|(ix, attachment)| {
                    let on_open = shown.iter().position(|&at| at == ix).map(|at| -> OnOpen {
                        let pictures = pictures.clone();
                        std::rc::Rc::new(move |window, cx| {
                            pictures::open(pictures.to_vec(), at, window, cx);
                        })
                    });
                    let removal = Removal {
                        at: ix,
                        words: "Remove attachment",
                        icon: IconName::Close,
                        on_remove,
                    };
                    attachment_card(attachment, Some(removal), on_open).with_animation(
                        SharedString::from(format!("attached-{}", attachment.path.display())),
                        once(220).with_easing(ease_out_quint()),
                        |card, t| card.top(motion::RISE * (1. - t)).opacity(t),
                    )
                })),
        )
}

/// Whether an attachment is a picture openAE can draw. Before its size is
/// known, a pasted one may not be written yet.
fn shows_picture(attachment: &Attachment) -> bool {
    attachment.kind == AttachmentKind::Image
        && !attachment.detail.is_empty()
        && pictures::is_picture(&attachment.path)
}

/// What the card of the file at `path` calls it.
pub fn file_name(path: &Path) -> SharedString {
    if host::pictures::is_kept(path) {
        return "Pasted image".into();
    }
    path.file_name()
        .map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
        .into()
}

/// The picture an attachment is, for the viewer.
pub fn picture(attachment: &Attachment) -> Picture {
    let path = attachment.path.clone();
    if host::pictures::is_kept(&path) {
        Picture::unnamed(path)
    } else {
        Picture::new(path)
    }
}

/// One attachment: the picture itself or its kind's icon, its name over its
/// size, and, when it can be taken out again, a strip on the right that does
/// so. `on_open` makes the rest of it a button.
pub fn attachment_card(
    attachment: &Attachment,
    removal: Option<Removal>,
    on_open: Option<OnOpen>,
) -> Div {
    let kind = attachment.kind;
    let round = radius::MENU;
    let thumb: AnyElement = if shows_picture(attachment) {
        div()
            .flex_shrink_0()
            .size(CHIP_THUMB)
            .rounded(round)
            .border_1()
            .border_color(color::border_subtle())
            .child(thumbnail(
                &attachment.path,
                CHIP_THUMB - tight::XXS,
                round - size::hairline(),
            ))
            .into_any_element()
    } else {
        h_flex()
            .flex_shrink_0()
            // As wide as the picture that may take its place.
            .w(if kind == AttachmentKind::Image {
                CHIP_THUMB
            } else {
                size::control_lg()
            })
            .h(CHIP_THUMB)
            .items_center()
            .justify_center()
            .child(match kind {
                // Its agent says more than one more speech bubble.
                AttachmentKind::Chat(agent) => {
                    Harness::from(agent).logo(CHIP_ICON).into_any_element()
                }
                _ => Icon::new(kind.icon())
                    .size(CHIP_ICON)
                    .text_color(kind.tint())
                    .into_any_element(),
            })
            .into_any_element()
    };
    let body = h_flex()
        .h_full()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(space::s2() + tight::XXS)
        .pl(tight::MD)
        .pr(space::s3())
        .child(thumb)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(text::sm())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text())
                        .child(attachment.name.clone()),
                )
                .when(!attachment.detail.is_empty(), |words| {
                    words.child(
                        div()
                            .truncate()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(attachment.detail.clone()),
                    )
                }),
        );
    let body = match on_open {
        Some(on_open) => body
            .id(SharedString::from(format!(
                "attached-open-{}",
                attachment.path.display()
            )))
            .role(Role::Button)
            .aria_label(format!("Open {}", attachment.name))
            .cursor_pointer()
            // The card clips to a rectangle, so what fills its corner has to
            // be round itself.
            .rounded_l(radius::XL - size::hairline())
            .when(removal.is_none(), |body| {
                body.rounded_r(radius::XL - size::hairline())
            })
            .hover(|body| body.bg(color::hover()))
            .on_click(move |_, window, cx| on_open(window, cx))
            .into_any_element(),
        None => body.into_any_element(),
    };
    h_flex()
        .relative()
        .flex_shrink_0()
        .h(CHIP)
        .min_w(tokens::chat::ATTACHMENT_LEAST)
        .max_w(tokens::chat::ATTACHMENT_MOST)
        .items_center()
        .rounded(radius::XL)
        .bg(color::chat_card())
        .border_1()
        .border_color(color::border_subtle())
        .overflow_hidden()
        .child(body)
        .children(removal.map(|removal| {
            let Removal {
                at, words, icon, ..
            } = removal;
            let on_remove = removal.on_remove.clone();
            div()
                .id(("chat-attach-remove", at))
                .role(Role::Button)
                .aria_label(format!("{words}: {}", attachment.name))
                .tab_index(0)
                .focus_visible(|button| button.border_color(color::accent()))
                .flex_shrink_0()
                .h_full()
                .w(tokens::chat::ATTACHMENT_REMOVE)
                .flex()
                .items_center()
                .justify_center()
                .border_l_1()
                .border_color(color::border_subtle())
                .rounded_r(radius::XL - size::hairline())
                .bg(color::sunken())
                .cursor_pointer()
                .hover(|button| button.bg(color::pressed()))
                .on_click(move |event, window, cx| on_remove(at, event, window, cx))
                .tooltip(move |window, cx| Tooltip::new(words).build(window, cx))
                .child(
                    Icon::new(icon)
                        .size(size::icon_sm())
                        .text_color(color::text_secondary()),
                )
        }))
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The round button that ends the toolbar. Sending turns it into stop: the
/// arrow leaves upward as the square lands, a ring leaves with the message,
/// and a halo turns around it while the agent works.
#[derive(IntoElement)]
struct SendButton {
    running: bool,
    can_send: bool,
    on_send: OnClick,
    on_stop: OnClick,
}

/// How often the turn started or stopped, so each leaves a ring of its own.
struct Turns {
    running: bool,
    count: usize,
}

impl RenderOnce for SendButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            running,
            can_send,
            on_send,
            on_stop,
        } = self;
        let turns =
            window.use_keyed_state("chat-send-turns", cx, |_, _| Turns { running, count: 0 });
        let turn = turns.update(cx, |turns, _| {
            if turns.running != running {
                turns.running = running;
                turns.count += 1;
            }
            turns.count
        });
        let lit = running || can_send;
        let ink = if lit {
            color::on_accent()
        } else {
            color::text_disabled()
        };
        let (id, label) = if running {
            ("chat-stop", "Stop")
        } else {
            ("chat-send", "Send")
        };
        let around = |inset: f32| div().absolute().inset(px(-inset));
        let side = f32::from(size::chat_action());
        let button = div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .test_support()
            .size_full()
            .rounded_full()
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx));
        let button = if lit {
            button
                .cursor_pointer()
                .hover(|button| button.bg(color::accent_hover()))
                .active(|button| button.bg(color::accent_pressed()))
                .on_click(if running { on_stop } else { on_send })
        } else {
            button
        };
        div()
            .relative()
            .flex_shrink_0()
            .size(px(side))
            .children((turn > 0 && running).then(|| {
                around(8.).child(glyph(
                    ("chat-send-ping", turn),
                    Glyph::Ping,
                    side + 16.,
                    color::accent(),
                ))
            }))
            .children(running.then(|| {
                around(4.).child(glyph(
                    "chat-send-halo",
                    Glyph::Halo,
                    side + 8.,
                    color::accent(),
                ))
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .bg(color::pressed())
                    .with_spring("chat-send-fill", snap(on(lit)), |fill, v| {
                        fill.bg(mix(color::pressed(), color::accent(), v.clamp(0., 1.)))
                    }),
            )
            .child(div().absolute().inset_0().child(button))
            .child(div().absolute().inset(px((side - 16.) / 2.)).with_spring(
                "chat-send-face",
                pop(on(running)),
                move |face, v| {
                    face.child(drawing(ink, move |pen| {
                        let left = (1. - v).clamp(0., 1.);
                        let up = -9. * v;
                        pen.line((8., 12.4 + up), (8., 4. + up), 1.7, left);
                        pen.trace(
                            &[(4.4, 7.4 + up), (8., 3.8 + up), (11.6, 7.4 + up)],
                            1.,
                            1.7,
                            left,
                        );
                        pen.square(3.6 * v.max(0.01), v.clamp(0., 1.));
                    }))
                },
            ))
    }
}
