//! Design tokens: the one place that decides color, type, spacing, radii,
//! sizes and motion. Views style themselves from these (directly or through
//! [`super::components`]), and [`super::theme`] maps the same values onto
//! gpui-kit's theme so library widgets match.
//!
//! Colors, spacing, text sizes, the shell's corner radius and its card gap
//! are runtime values read from [`super::runtime`], so changing the theme,
//! accent color, opacity, density, corner radius or type sizes in settings
//! updates the app live. Other radii and fixed shell sizes stay constants.
//!
//! The look is frosted glass in neutral greys: dark by default, with a light
//! palette and a choice of accent colors. The window backdrop is see-through,
//! the root paints a tint over it, and hairline borders separate surfaces
//! instead of heavy fills.

use gpui_kit::{Pixels, Rgba, px};

use super::runtime;

pub mod browser;
pub mod chat;
pub mod git;
pub mod github;
pub mod opening;
pub mod picture;
pub mod settings;
pub mod terminal;
pub mod usage;
pub mod worktrees;

pub mod color {
    use super::{Rgba, runtime};

    // Glass ------------------------------------------------------------------

    /// Tint painted over the window backdrop. Its alpha is the opacity
    /// setting: lower shows more of the desktop.
    pub fn window() -> Rgba {
        runtime::palette().window
    }

    /// The same tint, solid, for when the backdrop is opaque.
    pub fn window_opaque() -> Rgba {
        runtime::palette().window_opaque
    }

    // Surfaces, from lowest to highest ----------------------------------------

    /// Wells: the editor, code blocks, cards.
    pub fn sunken() -> Rgba {
        runtime::palette().sunken
    }

    /// The fill of the shell's two cards, the sidebar and the content.
    pub fn card() -> Rgba {
        runtime::palette().card
    }

    /// The same, solid, for what must hide what is behind it on a card.
    pub fn card_opaque() -> Rgba {
        let card = card();
        runtime::mix(window_opaque(), Rgba { a: 1., ..card }, card.a)
    }

    /// Panels at rest.
    pub fn panel() -> Rgba {
        runtime::palette().panel
    }

    /// Code blocks and tables in chat: the card they lie on, lifted a little
    /// toward the text's color.
    pub fn block_surface() -> Rgba {
        runtime::palette().block_surface
    }

    /// Table header rows, lifted once more from the table's body.
    pub fn block_surface_header() -> Rgba {
        runtime::palette().block_surface_header
    }

    /// Controls, the active tab, message bubbles, the composer.
    pub fn raised() -> Rgba {
        runtime::palette().raised
    }

    /// A control's fill under the pointer: the raised surface (an active
    /// tab's color), lifted away from the window — toward white on dark
    /// glass, toward black on light glass (where raised already sits near
    /// white, so lifting toward white would be invisible).
    pub fn control_hover() -> Rgba {
        if runtime::palette().appearance == runtime::Appearance::Dark {
            runtime::mix(raised(), white(), 0.18)
        } else {
            runtime::mix(raised(), BLACK, 0.05)
        }
    }

    /// Menus, popovers, tooltips. Nearly solid so text stays readable.
    pub fn overlay() -> Rgba {
        runtime::palette().overlay
    }

    /// Dialogs: the app's own panel color, solid, so a dialog reads as part
    /// of the window in any theme rather than a grey card over it.
    pub fn dialog() -> Rgba {
        Rgba { a: 1., ..panel() }
    }

    // Text --------------------------------------------------------------------

    pub fn text() -> Rgba {
        runtime::palette().text
    }

    pub fn text_secondary() -> Rgba {
        runtime::palette().text_secondary
    }

    pub fn text_tertiary() -> Rgba {
        runtime::palette().text_tertiary
    }

    pub fn text_disabled() -> Rgba {
        runtime::palette().text_disabled
    }

    // Lines -------------------------------------------------------------------

    pub fn border() -> Rgba {
        runtime::palette().border
    }

    /// Hairlines around glass panels and between sections.
    pub fn border_subtle() -> Rgba {
        runtime::palette().border_subtle
    }

    /// The edge of a settings card and the line between its rows: clearer
    /// than a hairline, short of a border that draws the eye.
    pub fn separator() -> Rgba {
        let strength = if runtime::palette().appearance == runtime::Appearance::Dark {
            0.11
        } else {
            0.09
        };
        Rgba {
            a: strength,
            ..text()
        }
    }

    /// A key cap's sides, firmer than a [`separator`] so it reads as a key.
    pub fn keycap_edge() -> Rgba {
        Rgba { a: 0.3, ..text() }
    }

    /// A card in the conversation (a message, the composer, an attachment):
    /// the raised surface, as see-through as the app is and a little less.
    pub fn chat_card() -> Rgba {
        let raised = raised();
        let window = window().a;
        if window < 1. {
            Rgba {
                a: raised.a.min(window * runtime::CHAT_CARD_GLASS),
                ..raised
            }
        } else {
            raised
        }
    }

    /// Laid over the glass of the settings window, so it shows less through
    /// than the app behind it and stays easy to read. Solid where the desktop
    /// doesn't blur behind windows.
    pub fn settings_veil() -> Rgba {
        if !crate::ui::window_effects::blur_available() {
            return window_opaque();
        }
        Rgba {
            a: 0.45,
            ..window_opaque()
        }
    }

    /// The dim over the window behind a dialog, dark enough that only the
    /// dialog asks for attention.
    pub fn dialog_backdrop() -> Rgba {
        let strength = if runtime::palette().appearance == runtime::Appearance::Dark {
            0.62
        } else {
            0.28
        };
        Rgba {
            a: strength,
            ..BLACK
        }
    }

    // Interaction -------------------------------------------------------------

    pub fn hover() -> Rgba {
        runtime::palette().hover
    }

    pub fn pressed() -> Rgba {
        runtime::palette().pressed
    }

    /// The number on a rail button that counts something ordinary, such as
    /// changed files. Solid, since it lies over the icon.
    pub fn rail_count() -> Rgba {
        runtime::mix(window_opaque(), text(), 0.28)
    }

    /// A selected row or rail item.
    pub fn selected() -> Rgba {
        runtime::palette().selected
    }

    /// Selected text.
    pub fn selection() -> Rgba {
        runtime::palette().selection
    }

    /// The cursor in a terminal.
    pub fn terminal_cursor() -> Rgba {
        runtime::palette().terminal_cursor
    }

    /// Line numbers beside code.
    pub fn line_number() -> Rgba {
        runtime::palette().line_number
    }

    // Accent ------------------------------------------------------------------

    pub fn accent() -> Rgba {
        runtime::palette().accent
    }

    pub fn accent_hover() -> Rgba {
        runtime::palette().accent_hover
    }

    pub fn accent_pressed() -> Rgba {
        runtime::palette().accent_pressed
    }

    /// Text and icons drawn on top of the accent.
    pub fn on_accent() -> Rgba {
        runtime::palette().on_accent
    }

    /// Text and icons drawn on top of an arbitrary fill, such as danger.
    pub fn on_fill(fill: Rgba) -> Rgba {
        runtime::on_color(fill)
    }

    // Status ------------------------------------------------------------------

    pub fn success() -> Rgba {
        runtime::palette().success
    }

    /// Finished, and not looked at yet: a lighter green than what is still
    /// going on has.
    pub fn done() -> Rgba {
        runtime::palette().done
    }

    pub fn warning() -> Rgba {
        runtime::palette().warning
    }

    pub fn danger() -> Rgba {
        runtime::palette().danger
    }

    pub fn info() -> Rgba {
        runtime::palette().info
    }

    /// A link: blue as on the web, whatever the accent.
    pub fn link() -> Rgba {
        info()
    }

    /// An agent asking for permission; a question is [`info`].
    pub fn permission() -> Rgba {
        runtime::palette().permission
    }

    /// A chat with something typed in it that was never sent.
    pub fn draft() -> Rgba {
        runtime::palette().draft
    }

    /// Scrollbar thumb at rest and under the pointer.
    pub fn scrollbar() -> Rgba {
        runtime::palette().scrollbar
    }

    pub fn scrollbar_hover() -> Rgba {
        runtime::palette().scrollbar_hover
    }

    // Git status --------------------------------------------------------------

    pub fn git_modified() -> Rgba {
        runtime::palette().git_modified
    }

    pub fn git_added() -> Rgba {
        runtime::palette().git_added
    }

    pub fn git_deleted() -> Rgba {
        runtime::palette().git_deleted
    }

    pub fn git_renamed() -> Rgba {
        runtime::palette().git_renamed
    }

    pub fn git_untracked() -> Rgba {
        runtime::palette().git_untracked
    }

    pub fn git_conflicted() -> Rgba {
        runtime::palette().git_conflicted
    }

    /// Nothing: a border or fill kept for layout but not drawn.
    pub fn transparent() -> Rgba {
        runtime::palette().transparent
    }

    /// Pure white, for lifting a surface.
    fn white() -> Rgba {
        Rgba {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 1.,
        }
    }

    /// Pure black, for darkening a surface.
    const BLACK: Rgba = Rgba {
        r: 0.,
        g: 0.,
        b: 0.,
        a: 1.,
    };

    // Settings ----------------------------------------------------------------

    /// A block of grouped rows on glass, such as a settings group.
    pub fn group() -> Rgba {
        runtime::palette().group
    }

    /// The accent colors the settings offer, starting with the default.
    pub fn accent_choices() -> [Rgba; 6] {
        runtime::palette().accent_choices
    }

    /// The miniature windows on the theme picker, as `[backdrop, fill,
    /// hairline, popover]`.
    pub fn preview_dark() -> [Rgba; 4] {
        runtime::palette().preview_dark
    }

    pub fn preview_light() -> [Rgba; 4] {
        runtime::palette().preview_light
    }

    /// The three status dots in a miniature window's menu.
    pub fn preview_dots() -> [Rgba; 3] {
        runtime::palette().preview_dots
    }

    /// A switch's knob while the switch is on, sitting on the accent.
    pub fn switch_knob_on() -> Rgba {
        runtime::palette().switch_knob_on
    }

    // Dragging ----------------------------------------------------------------

    /// Where a dragged tab will land.
    pub fn drop() -> Rgba {
        runtime::palette().drop
    }

    /// The edge drawn around a drop target.
    pub fn drop_edge() -> Rgba {
        runtime::palette().drop_edge
    }
}

/// Corner radii.
pub mod radius {
    use super::{Pixels, px};

    /// Thin bars and marks.
    pub const XS: Pixels = px(2.);
    /// A small square of color.
    pub const DOT: Pixels = px(3.);
    pub const SM: Pixels = px(4.);
    pub const MD: Pixels = px(6.);
    pub const LG: Pixels = px(10.);
    pub const XL: Pixels = px(14.);

    /// Controls, menus and popovers (gpui-kit's theme radius).
    pub const MENU: Pixels = px(8.);
    /// A file card in a list, such as a changed file in Source Control.
    pub const CARD_ROW: Pixels = px(8.);

    /// The corner radius of the two cards the shell is made of, the sidebar
    /// and the content.
    pub const CARD: Pixels = px(18.);

    /// The shell's cards' corner radius; see [`CARD`].
    pub fn card() -> Pixels {
        CARD
    }
}

/// Spacing that follows the density setting.
fn density() -> f32 {
    runtime::with(|runtime| runtime.density)
}

/// Interface text scale (`ui_font_size / 13`).
fn ui_scale() -> f32 {
    runtime::with(|runtime| runtime.ui_scale)
}

/// The spacing scale. Use these for padding and gaps.
pub mod space {
    use super::{Pixels, density, px};

    pub fn s1() -> Pixels {
        px(4.) * density()
    }
    pub fn s2() -> Pixels {
        px(8.) * density()
    }
    pub fn s3() -> Pixels {
        px(12.) * density()
    }
    pub fn s4() -> Pixels {
        px(16.) * density()
    }
    pub fn s6() -> Pixels {
        px(24.) * density()
    }
    pub fn s8() -> Pixels {
        px(32.) * density()
    }
}

/// The gaps inside one control or line: between an icon and its label, two
/// lines of one entry, a pill's edge and its text. They keep their size at
/// every density, unlike [`space`], which sets things apart from each other.
pub mod tight {
    use super::{Pixels, px};

    pub const HAIR: Pixels = px(1.);
    pub const XXS: Pixels = px(2.);
    pub const XS: Pixels = px(3.);
    pub const SM: Pixels = px(4.);
    pub const MD: Pixels = px(5.);
    pub const LG: Pixels = px(6.);
}

/// The heights of the bars that stand in for text while it loads, by what the
/// text will be.
pub mod skeleton {
    use super::{Pixels, px};

    pub const META: Pixels = px(7.);
    pub const LINE: Pixels = px(8.);
    pub const TITLE: Pixels = px(9.);
    pub const PAGE_TITLE: Pixels = px(13.);
    pub const HEADING: Pixels = px(14.);
}

/// Font sizes, scaled by the interface font size setting. Sizes snap to
/// whole pixels: a fractional size (14.7px from a scaled setting) makes
/// the text rasterizer hint glyphs at subpixel offsets, which reads as
/// washed-out edges; whole pixels at the default setting are unchanged.
pub mod text {
    use super::{Pixels, px, ui_scale};

    fn scaled(base: f32) -> Pixels {
        (px(base) * ui_scale()).round()
    }

    /// Hints, captions and small labels. Never below 11 px, even at the
    /// smallest interface font setting.
    pub fn xs() -> Pixels {
        let size = scaled(12.);
        if size < px(11.) { px(11.) } else { size }
    }
    /// Descriptions and secondary rows.
    pub fn sm() -> Pixels {
        scaled(13.)
    }
    /// Body text across the app.
    pub fn base() -> Pixels {
        scaled(14.)
    }
    /// Page and dialog titles.
    pub fn lg() -> Pixels {
        scaled(17.)
    }
}

/// Fixed sizes of the shell and its controls. Row heights, gaps and tabs
/// follow the density setting; the shell's own frame stays put.
pub mod size {
    use super::{Pixels, density, px, runtime, text};

    /// The app's window the first time it opens, and the smallest it gets.
    pub fn app_window() -> gpui_kit::Size<Pixels> {
        gpui_kit::Size {
            width: px(1280.),
            height: px(820.),
        }
    }
    pub fn app_window_least() -> gpui_kit::Size<Pixels> {
        gpui_kit::Size {
            width: px(640.),
            height: px(400.),
        }
    }
    /// How far a window opens from the one it would lie right on.
    pub fn window_step() -> Pixels {
        px(32.)
    }
    /// A line that divides, one pixel thick.
    pub fn hairline() -> Pixels {
        px(1.)
    }
    /// The heights of pills, buttons and one-line rows.
    pub fn control_xs() -> Pixels {
        px(20.)
    }
    pub fn control_sm() -> Pixels {
        px(24.)
    }
    pub fn control() -> Pixels {
        px(28.)
    }
    pub fn control_lg() -> Pixels {
        px(32.)
    }
    pub fn control_xl() -> Pixels {
        px(36.)
    }
    /// A button that shows on a list row under the pointer.
    pub fn row_button() -> Pixels {
        px(18.)
    }
    /// A small square or dot that only shows a color.
    pub fn color_dot() -> Pixels {
        px(10.)
    }
    /// The widest a page that is read or filled in from top to bottom grows.
    pub fn reading_column() -> Pixels {
        px(720.)
    }
    /// The widest the words in the middle of an empty page grow.
    pub fn prompt() -> Pixels {
        px(420.)
    }
    /// The tallest a long menu grows before it scrolls.
    pub fn menu_height() -> Pixels {
        px(360.)
    }
    /// The tallest a commit's message grows above its files.
    pub fn commit_message() -> Pixels {
        px(140.)
    }
    /// What a resizable pane that takes the rest of the room may grow to.
    pub fn unlimited() -> Pixels {
        px(4000.)
    }
    /// The strip along the sidebar's edge that drags it wider.
    pub fn resize_handle() -> Pixels {
        px(10.)
    }
    /// The narrowest window whose status bar shows everything.
    pub fn status_bar_full() -> Pixels {
        px(900.)
    }
    /// The wordmark and the words where no project is open.
    pub fn start_wordmark() -> Pixels {
        px(72.)
    }
    pub fn start_words() -> Pixels {
        px(340.)
    }
    /// Gap between the window edge and panels. The gap between the sidebar
    /// and the content is [`card_gap`], which follows a setting.
    pub fn gutter() -> Pixels {
        px(8.)
    }
    /// The gap between the sidebar and the content card. Follows the
    /// sidebar gap setting: none, small, medium or large.
    pub fn card_gap() -> Pixels {
        px(runtime::with(|runtime| runtime.card_gap))
    }
    /// The icon rail on the far left, from the window's edge to the cards,
    /// so what is on it sits midway between the two.
    pub fn rail() -> Pixels {
        px(52.)
    }
    pub fn rail_button() -> Pixels {
        px(36.)
    }
    /// The bordered capsule around the panel buttons on the rail, sized to
    /// hold a [`rail_button`] per row with its padding and border.
    pub fn rail_tray() -> Pixels {
        px(42.)
    }
    /// The short divider between the panel buttons inside the rail capsule.
    pub fn rail_tray_divider() -> Pixels {
        px(16.)
    }
    /// The dot on a rail button that has something to show.
    pub fn rail_dot() -> Pixels {
        px(7.)
    }
    /// The number on a rail button that counts something: its height, the
    /// room beside the digits, and their size.
    pub fn rail_count() -> Pixels {
        px(14.)
    }
    pub fn rail_count_padding() -> Pixels {
        px(3.)
    }
    pub fn rail_count_text() -> Pixels {
        px(9.5)
    }
    /// The dot on a project's tile that says what its agents do, and the
    /// edge that lifts it off the avatar.
    pub fn rail_agents() -> Pixels {
        px(11.)
    }
    pub fn rail_agents_edge() -> Pixels {
        px(2.)
    }
    /// The bar beside the open project, at the window's edge.
    pub fn rail_mark() -> Pixels {
        px(18.)
    }
    pub fn rail_mark_width() -> Pixels {
        px(3.)
    }
    pub fn sidebar() -> Pixels {
        px(runtime::with(|runtime| runtime.sidebar_width))
    }
    /// A row in the file tree or session list, and the gap between rows.
    /// Grows with the interface font so larger text never clips.
    pub fn row() -> Pixels {
        let by_density = px(28.) * density();
        let by_text = text::base() * 1.75;
        if by_text > by_density {
            by_text
        } else {
            by_density
        }
    }
    pub fn row_gap() -> Pixels {
        px(2.) * density()
    }
    /// A commit in the History tab's log: its subject line and its
    /// author line, the gap between them, and padding above and below.
    /// Built from the text sizes, so a larger interface font grows the row
    /// rather than spilling out of it.
    pub fn commit_row() -> Pixels {
        commit_line() + commit_meta_line() + px(4.) + px(16.) * density()
    }
    /// A commit's subject line; tall enough for a [`label_pill`].
    ///
    /// [`label_pill`]: label_pill
    pub fn commit_line() -> Pixels {
        text::base() * 1.5
    }
    /// A commit's author line.
    pub fn commit_meta_line() -> Pixels {
        text::xs() * 1.5
    }
    /// A branch or tag label: its height, border included.
    pub fn label_pill() -> Pixels {
        (text::xs() * 1.7).round()
    }
    /// A file card in the Source Control list, and its group headers.
    pub fn card_row() -> Pixels {
        text::base() * 1.54 + px(10.) * density()
    }
    /// The tallest a CI run's step log grows before it scrolls itself, so
    /// one long log can't stretch the run page.
    pub fn log_height() -> Pixels {
        px(320.) * density()
    }
    /// A job's step-progress bar in the CI run view.
    pub fn progress_height() -> Pixels {
        px(3.)
    }
    /// Room kept clear for a full scrollbar beside content.
    pub fn scrollbar_lane() -> Pixels {
        px(16.)
    }
    /// A scrollbar's thumb and its gap from the edge. Together they stay
    /// under the 8 px a diff's row leaves after its code.
    pub fn scrollbar_thumb() -> Pixels {
        px(6.)
    }
    pub fn scrollbar_thumb_inset() -> Pixels {
        px(1.)
    }
    /// The space around a sidebar panel's cards, the same on every side.
    /// More than a scrollbar's thumb takes at the edge, so the thumb never
    /// touches a card.
    pub fn panel_inset() -> Pixels {
        px(11.)
    }
    /// Indentation per file-tree level.
    pub fn indent() -> Pixels {
        px(14.)
    }
    /// The tab strip: inset, a row of tabs, then the band for its slim
    /// scrollbar. Panel headers share this height so they line up.
    pub fn tab_strip() -> Pixels {
        // Whole pixels: the header insets derive from this, and a
        // fractional height rasterizes its top and right gaps unevenly.
        (tab_inset() + tab() + px(8.)).round()
    }
    pub fn tab() -> Pixels {
        let by_density = px(28.) * density();
        let by_text = text::base() * 1.75;
        if by_text > by_density {
            by_text
        } else {
            by_density
        }
    }
    /// The gap between a card's edge and the tabs in its corner.
    pub fn tab_inset() -> Pixels {
        px(6.)
    }
    /// A header's inset from its right edge to a 20 px action, the same as
    /// the inset above and below that action in the header's height.
    pub fn header_action_inset() -> Pixels {
        ((tab_strip() - px(20.)) / 2.).round()
    }
    /// The most a tab's label grows before it truncates with an ellipsis.
    pub fn tab_label_width() -> Pixels {
        px(200.) * density()
    }
    /// A slim scrollbar's thumb, at rest and under the pointer, and its gap
    /// from the edge.
    pub fn scrollbar_slim() -> Pixels {
        px(3.)
    }
    pub fn scrollbar_slim_hover() -> Pixels {
        px(5.)
    }
    pub fn scrollbar_slim_inset() -> Pixels {
        px(1.)
    }
    pub fn scrollbar_slim_lane() -> Pixels {
        px(6.)
    }
    /// The icon of a small button, or beside small text.
    pub fn icon_xs() -> Pixels {
        px(12.)
    }
    pub fn icon_sm() -> Pixels {
        px(13.)
    }
    /// The icon at the start of a row, or beside body text.
    pub fn icon_md() -> Pixels {
        px(14.)
    }
    pub fn icon() -> Pixels {
        px(16.)
    }
    /// An icon on the rail: a touch larger than inline icons, drawn with a
    /// thinner stroke.
    pub fn rail_icon() -> Pixels {
        px(18.)
    }
    pub fn icon_lg() -> Pixels {
        px(28.)
    }
    /// The command palette: its width, the tallest its list grows, and its
    /// gap from the top of the area it floats over.
    pub fn palette_width() -> Pixels {
        px(560.)
    }
    pub fn palette_list() -> Pixels {
        // Snapped so the row at the bottom is cut near its top edge rather
        // than half-shown: the list's rows start under the input row.
        px(342.)
    }
    pub fn palette_top() -> Pixels {
        px(56.)
    }
    /// The widest a dragged tab's preview is, and the room left after the
    /// last tab of a pane to drop one on.
    pub fn drag_preview() -> Pixels {
        px(180.)
    }
    pub fn tab_drop_space() -> Pixels {
        px(48.)
    }
    /// The width of the edge a drop target draws.
    pub fn drop_edge() -> Pixels {
        px(2.)
    }
    /// The dot after a folder with git changes inside, and the width kept
    /// for a file's status letter so names don't shift as letters change.
    pub fn git_dot() -> Pixels {
        px(6.)
    }
    pub fn toolbar() -> Pixels {
        px(32.)
    }
    /// A chat conversation's header bar.
    pub fn chat_header() -> Pixels {
        px(44.)
    }
    /// The unified activity panel's width, floating over the chat.
    pub fn activity_panel() -> Pixels {
        px(384.)
    }
    /// One thread row in the sidebar's session list, two lines tall:
    /// the title (with its state mark across from it) over provider
    /// marks and status on the left and the time on the right.
    pub fn chat_thread_row() -> Pixels {
        text::sm() * 1.45 + text::xs() * 1.45 + px(12.) * density()
    }
    /// One compact tool-call row in a chat activity group.
    pub fn chat_tool_row() -> Pixels {
        text::sm() * 1.6 + px(8.) * density()
    }
    /// A square action in the chat composer and inline chat affordances.
    pub fn chat_action() -> Pixels {
        px(28.)
    }
    /// The height of the composer's toolbar row.
    pub fn chat_composer_bar() -> Pixels {
        px(34.)
    }
    /// The tallest a fenced code block in a chat reply grows before it
    /// scrolls internally.
    pub fn chat_code_height() -> Pixels {
        px(360.) * density()
    }
    /// The leading mark in an empty conversation.
    pub fn chat_empty_icon() -> Pixels {
        px(22.)
    }
    /// A small inline icon (tool chevrons, status spinners).
    pub fn chat_icon_xs() -> Pixels {
        px(11.)
    }
    pub fn git_letter() -> Pixels {
        px(12.)
    }
    /// A project's avatar inside its rail square, and its two letters.
    pub fn project_avatar() -> Pixels {
        px(24.)
    }
    pub fn project_letters() -> Pixels {
        px(11.)
    }
    /// The settings window, and its category list.
    pub fn settings_window() -> gpui_kit::Size<Pixels> {
        gpui_kit::Size {
            width: px(1040.),
            height: px(720.),
        }
    }
    /// The usage overlay, a little narrower than Settings.
    pub fn usage_overlay() -> gpui_kit::Size<Pixels> {
        gpui_kit::Size {
            width: px(820.),
            height: px(680.),
        }
    }
    pub fn settings_nav() -> Pixels {
        px(216.)
    }
    /// The widest a settings page's column grows.
    pub fn settings_page() -> Pixels {
        px(720.)
    }
    /// The settings window's title rows, a category in its list, and the
    /// least height of a setting's row.
    pub fn settings_header() -> Pixels {
        px(56.)
    }
    pub fn settings_nav_item() -> Pixels {
        px(30.)
    }
    /// The wordmark in the title bar.
    pub fn wordmark() -> Pixels {
        px(19.)
    }
    pub fn settings_row() -> Pixels {
        px(56.) * density()
    }
    /// A setting's dropdown, and its slider.
    pub fn settings_field() -> Pixels {
        px(196.)
    }
    /// The default-model field, whose names are longer.
    pub fn settings_model_field() -> Pixels {
        px(260.)
    }
    /// A key cap, and its deeper bottom edge.
    pub fn keycap() -> Pixels {
        px(24.) * density().max(1.)
    }
    pub fn keycap_edge() -> Pixels {
        px(3.)
    }
    pub fn settings_slider() -> Pixels {
        px(150.)
    }
    /// A segment of a segmented control, and the inset of the segments.
    pub fn segment() -> Pixels {
        let by_density = px(24.) * density();
        let by_text = text::base() * 1.6;
        if by_text > by_density {
            by_text
        } else {
            by_density
        }
    }
    pub fn segment_inset() -> Pixels {
        px(2.)
    }
    /// The number shown between a stepper's buttons.
    pub fn stepper_value() -> Pixels {
        px(52.)
    }
    /// An accent swatch, and the ring drawn around the chosen one.
    pub fn swatch() -> Pixels {
        px(18.)
    }
    pub fn swatch_ring() -> Pixels {
        px(26.)
    }
    /// The height of a theme's miniature window on the theme picker.
    pub fn theme_preview() -> Pixels {
        px(108.)
    }
    /// The shared inline icon-button hit area (WCAG 2.5.8 floor is 24 px).
    pub fn icon_button() -> Pixels {
        px(24.)
    }
    /// A switch's track.
    pub fn switch_width() -> Pixels {
        px(32.)
    }
    pub fn switch_height() -> Pixels {
        px(18.)
    }
}

/// Animation timing. Durations collapse when the user turns on
/// "Reduce motion" in settings: one-shot transitions become 1 ms, and
/// looping pulse/spin animations stretch effectively to a standstill
/// instead of cycling faster.
pub mod motion {
    use std::time::Duration;

    use super::{Pixels, px, runtime};

    /// How far something comes from as it appears: a detail that settles
    /// under its row, a thing that slides in beside another, a card that
    /// rises into place, and a list that sweeps in.
    pub const SETTLE: Pixels = px(4.);
    pub const SLIDE: Pixels = px(6.);
    pub const RISE: Pixels = px(8.);
    pub const SWEEP: Pixels = px(10.);

    fn reduced() -> bool {
        runtime::with(|runtime| runtime.reduced_motion)
    }

    fn one_shot(ms: u64) -> Duration {
        if reduced() {
            Duration::from_millis(1)
        } else {
            Duration::from_millis(ms)
        }
    }

    fn looping(ms: u64) -> Duration {
        if reduced() {
            Duration::from_secs(3600)
        } else {
            Duration::from_millis(ms)
        }
    }

    pub fn fast() -> Duration {
        one_shot(120)
    }
    /// A menu or picker dropping open: seen to move, never waited for.
    pub fn menu() -> Duration {
        one_shot(90)
    }
    /// One cycle of a loading skeleton's breathing pulse.
    pub fn pulse() -> Duration {
        looping(1200)
    }
    /// A window fading its content in as it opens.
    pub fn window_open() -> Duration {
        one_shot(180)
    }
}
