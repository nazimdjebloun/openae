//! Applies the design tokens to the window and to gpui-kit's theme.

use std::sync::Arc;

use gpui_kit::component::highlighter::{SyntaxColors, ThemeStyle};
use gpui_kit::component::scroll::ScrollbarThumbStyle;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, Window, WindowAppearance, WindowBackgroundAppearance, px};
use settings::{BackdropPref, SyntaxRole};

use super::runtime::{self, Appearance, SyntaxPalette};
use super::tokens::{color, radius, size};
use super::window_effects;

/// What shows through the window behind the app.
///
/// Follows the backdrop setting. Override with
/// `OPENAE_BACKDROP=blur|mica|mica-alt|transparent|opaque`.
pub fn backdrop() -> WindowBackgroundAppearance {
    // On a desktop that can't blur behind a window, Glass is a blurred
    // wallpaper painted inside the window itself (`ui::wallpaper`), so the
    // window stays opaque.
    if super::wallpaper::active() {
        return WindowBackgroundAppearance::Opaque;
    }
    match std::env::var("OPENAE_BACKDROP").as_deref() {
        Ok("mica") => WindowBackgroundAppearance::MicaBackdrop,
        Ok("mica-alt") => WindowBackgroundAppearance::MicaAltBackdrop,
        Ok("transparent") => WindowBackgroundAppearance::Transparent,
        Ok("opaque") => WindowBackgroundAppearance::Opaque,
        Ok("blur") => WindowBackgroundAppearance::Blurred,
        _ => match runtime::with(|runtime| runtime.backdrop) {
            BackdropPref::Acrylic => WindowBackgroundAppearance::Blurred,
            // Elsewhere it would be see-through, with nothing blurred.
            BackdropPref::Mica if cfg!(windows) => WindowBackgroundAppearance::MicaBackdrop,
            BackdropPref::Mica => WindowBackgroundAppearance::Blurred,
            BackdropPref::Solid => WindowBackgroundAppearance::Opaque,
        },
    }
}

/// Whether the OS appearance is light.
pub fn system_is_light(window: &Window) -> bool {
    matches!(
        window.appearance(),
        WindowAppearance::Light | WindowAppearance::VibrantLight
    )
}

/// Applies `settings` to the process-wide runtime, gpui-kit's theme and
/// `window`'s backdrop. Called at launch and whenever settings change or the
/// OS appearance flips while following the system.
pub fn apply_live(settings: &settings::Settings, window: &mut Window, cx: &mut App) {
    crate::ui::components::set_icon_scale(window.scale_factor());
    let look = runtime::apply(settings, system_is_light(window));
    apply(cx);
    let appearance = backdrop();
    window.set_background_appearance(appearance);
    // Switching materials leaves DWM state behind that can stop the new one
    // from showing; this puts it right again.
    window_effects::set_backdrop(window, appearance);
    window_effects::set_dark(window, look == Appearance::Dark);
    super::wallpaper::ensure_loaded(cx);
}

/// Gives a window that is about to open the glass of the theme on show.
pub fn shade_glass(window: &Window) {
    let look = runtime::palette().appearance;
    window_effects::set_dark(window, look == Appearance::Dark);
}

/// Tells gpui-kit which code font to use before it starts and looks for one
/// itself. The bundled fonts must be loaded already.
pub fn name_code_font(cx: &mut App) {
    let mut theme = Theme::default();
    theme.mono_font_family = super::fonts::DEFAULT_CODE_FONT.into();
    cx.set_global(theme);
}

/// Loads the active theme and points every gpui-kit color and font at our
/// runtime.
pub fn install(cx: &mut App) {
    apply(cx);
}

/// One syntax style in a single taught color, for slots the bundled theme
/// leaves unnamed.
fn tinted_style(color: Rgba) -> Option<ThemeStyle> {
    serde_json::from_value::<ThemeStyle>(serde_json::json!({
        "color": runtime::format_hex(color, true)
    }))
    .ok()
}

/// Recolors one syntax slot from the active palette, keeping the bundled
/// style's font style and weight (its fields are private, so the swap goes
/// through JSON: serialize, replace `color`, deserialize). An unnamed slot
/// gets a plain tinted style.
fn recolor(slot: &mut Option<ThemeStyle>, color: Rgba) {
    let Some(style) = slot else {
        *slot = tinted_style(color);
        return;
    };
    let Ok(mut value) = serde_json::to_value(*style) else {
        return;
    };
    let Some(object) = value.as_object_mut() else {
        return;
    };
    object.insert(
        "color".to_owned(),
        serde_json::json!(runtime::format_hex(color, true)),
    );
    if let Ok(restyled) = serde_json::from_value::<ThemeStyle>(value) {
        *slot = Some(restyled);
    }
}

/// Points the names gpui-kit colors code by at the theme's code colors. Chat
/// code blocks go by these names; file tabs and diffs have finer rules (see
/// `editor::highlight`).
fn recolor_syntax(syntax: &mut SyntaxColors, code: &SyntaxPalette) {
    use SyntaxRole::*;
    for (role, slots) in [
        (
            Keyword,
            vec![
                &mut syntax.keyword,
                &mut syntax.preproc,
                &mut syntax.operator,
                &mut syntax.title,
            ],
        ),
        (
            Type,
            vec![
                &mut syntax.type_,
                &mut syntax.enum_,
                &mut syntax.variant,
                &mut syntax.constructor,
                &mut syntax.text_literal,
                &mut syntax.text_code_span,
            ],
        ),
        (
            Function,
            vec![
                &mut syntax.function,
                &mut syntax.tag,
                &mut syntax.link_text,
                &mut syntax.link_uri,
            ],
        ),
        (
            String,
            vec![
                &mut syntax.string,
                &mut syntax.string_regex,
                &mut syntax.string_special,
                &mut syntax.string_special_symbol,
            ],
        ),
        (Number, vec![&mut syntax.number, &mut syntax.property]),
        (
            Constant,
            vec![
                &mut syntax.boolean,
                &mut syntax.constant,
                &mut syntax.string_escape,
            ],
        ),
        (
            Variable,
            vec![&mut syntax.variable, &mut syntax.variable_special],
        ),
        (Attribute, vec![&mut syntax.attribute, &mut syntax.label]),
        (
            Punctuation,
            vec![
                &mut syntax.punctuation,
                &mut syntax.punctuation_bracket,
                &mut syntax.punctuation_delimiter,
                &mut syntax.punctuation_list_marker,
                &mut syntax.punctuation_special,
                &mut syntax.embedded,
            ],
        ),
        (
            Comment,
            vec![
                &mut syntax.comment,
                &mut syntax.comment_doc,
                &mut syntax.hint,
            ],
        ),
    ] {
        for slot in slots {
            recolor(slot, code.get(role));
        }
    }
    for slot in [&mut syntax.comment, &mut syntax.comment_doc] {
        *slot = italic(code.get(Comment));
    }
}

/// An italic syntax style in `color`.
fn italic(color: Rgba) -> Option<ThemeStyle> {
    serde_json::from_value(serde_json::json!({
        "color": runtime::format_hex(color, true),
        "font_style": "italic",
    }))
    .ok()
}

/// Re-applies the runtime to gpui-kit after a live settings change.
pub fn apply(cx: &mut App) {
    let runtime = runtime::snapshot();
    let mode = match runtime.palette.appearance {
        Appearance::Dark => ThemeMode::Dark,
        Appearance::Light => ThemeMode::Light,
    };
    // `change` loads the registered theme for the mode, so the colors and
    // fonts are set in a second pass with `update`.
    Theme::change(mode, None, cx);

    let window = if backdrop() == WindowBackgroundAppearance::Opaque {
        color::window_opaque()
    } else {
        color::window()
    };
    let c = |rgba: Rgba| -> Hsla { rgba.into() };
    let clear = c(Rgba {
        r: 0.,
        g: 0.,
        b: 0.,
        a: 0.,
    });

    // `Theme::update`, not `Theme::global_mut`: gpui-kit keeps each color
    // twice (as a color and as a paint token) and only `update` keeps both in
    // step. The window root paints the token, so a color set any other way
    // leaves the root opaque and the backdrop never shows.
    Theme::update(cx, |t| {
        let k = &mut t.colors;
        // Surfaces.
        k.background = c(window);
        k.foreground = c(color::text());
        k.border = c(color::border());
        k.window_border = clear;
        k.title_bar = clear;
        k.title_bar_border = clear;
        k.status_bar = clear;
        k.status_bar_border = clear;
        k.popover = c(color::overlay());
        k.popover_foreground = c(color::text());
        k.input = c(color::raised());
        k.overlay = c(color::dialog_backdrop());

        // Text. `muted` is also the surface of fenced code blocks and table
        // headers, so it follows the window transparency like the chat
        // surfaces.
        k.muted = c(color::block_surface());
        k.muted_foreground = c(color::text_secondary());
        k.link = c(color::link());
        k.link_hover = c(color::link());
        k.link_active = c(color::link());

        // Interaction.
        k.accent = c(color::hover());
        k.accent_foreground = c(color::text());
        k.ring = c(color::accent());
        k.caret = c(runtime.palette.cursor);
        k.selection = c(color::selection());
        k.list = clear;
        k.list_hover = c(color::hover());
        k.list_active = c(color::selected());
        k.list_active_border = clear;

        // Accent.
        k.primary = c(color::accent());
        k.primary_hover = c(color::accent_hover());
        k.primary_active = c(color::accent_pressed());
        k.primary_foreground = c(color::on_accent());
        k.secondary = c(color::raised());
        k.secondary_hover = c(color::hover());
        k.secondary_active = c(color::pressed());
        k.secondary_foreground = c(color::text());

        // Markdown table rows: hairlines and hover follow the app's glass
        // tokens instead of the theme's opaque fallbacks.
        k.table_hover = c(color::hover());
        k.table_row_border = c(color::border_subtle());
        k.table_head = c(color::block_surface_header());
        k.table_head_foreground = c(color::text());
        k.description_list_label = c(color::block_surface_header());
        k.description_list_label_foreground = c(color::text_secondary());

        // Buttons.
        k.button = c(color::raised());
        k.button_hover = c(color::hover());
        k.button_active = c(color::pressed());
        k.button_foreground = c(color::text());
        k.button_primary = c(color::accent());
        k.button_primary_hover = c(color::accent_hover());
        k.button_primary_active = c(color::accent_pressed());
        k.button_primary_foreground = c(color::on_accent());
        k.button_secondary = c(color::raised());
        k.button_secondary_hover = c(color::hover());
        k.button_secondary_active = c(color::pressed());
        k.button_secondary_foreground = c(color::text());
        k.button_danger = c(color::danger());
        // By the red itself, not the accent's own on-color: themes have
        // both deep reds and pale ones.
        k.button_danger_foreground = c(color::on_fill(color::danger()));

        // Status. A diff draws its washes from success and danger, so a
        // theme with bright ones can tone them down.
        let wash = runtime.palette.diff_wash;
        k.danger = c(color::danger()).opacity(wash);
        k.warning = c(color::warning());
        k.success = c(color::success()).opacity(wash);
        k.info = c(color::info());

        // Sidebar and tabs (used by gpui-kit's own widgets of those kinds).
        k.sidebar = c(color::panel());
        k.sidebar_border = c(color::border_subtle());
        k.sidebar_foreground = c(color::text());
        k.sidebar_accent = c(color::hover());
        k.sidebar_accent_foreground = c(color::text());
        k.tab_bar = clear;
        k.tab = clear;
        k.tab_active = c(color::raised());
        k.tab_foreground = c(color::text_secondary());
        k.tab_active_foreground = c(color::text());

        // Scrollbars.
        k.scrollbar = clear;
        k.scrollbar_thumb = c(color::scrollbar());
        k.scrollbar_thumb_hover = c(color::scrollbar_hover());

        // The code view sits on whatever surface holds it.
        let highlight = Arc::make_mut(&mut t.highlight_theme);
        highlight.style.editor_background = Some(clear);
        highlight.style.editor_gutter_background = Some(clear);
        recolor_syntax(&mut highlight.style.syntax, &runtime.palette.syntax);

        // Menus and popovers take this radius too: a little rounder than
        // the rows inside them reads as one soft surface. Buttons take the
        // larger radii as well (GPUI has no squircle corners, so a fuller
        // circular radius is the available stand-in).
        t.radius = radius::LG;
        t.radius_lg = radius::XL;
        t.shadow = false;

        // Typography from settings. A family that is not installed resolves
        // to one that is, so text never falls back to the platform's pick.
        t.font_family = crate::ui::fonts::ui().to_owned().into();
        t.mono_font_family = crate::ui::fonts::code().to_owned().into();
        t.mono_font_size = px(runtime.code_font_size);
    });

    // A markdown table that scrolls sideways fills the corners outside its
    // rounded frame with this color, to hide what scrolls under them. No
    // color is right there over glass: the window's own showed as dark
    // corners. Without one, the rows' own rounding keeps them clean.
    let base = gpui_kit::base::Theme::global_mut(cx);
    let colors = &mut base.tokens.colors;
    colors.background = colors.background.opacity(0.);

    // Close to the edge, so the thumb stays inside the padding a row of a
    // diff has there and never lies over its code.
    let slot = |thumb: ScrollbarThumbStyle| {
        thumb
            .width(size::scrollbar_thumb())
            .inset(size::scrollbar_thumb_inset())
    };
    let styles = base.scrollbar.styles().clone();
    base.scrollbar = base
        .scrollbar
        .clone()
        .with_styles(styles.thumb(slot).thumb_hover(slot).thumb_active(slot));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recolor_keeps_font_style_and_weight_and_only_swaps_the_color() {
        let mut slot = serde_json::from_value::<ThemeStyle>(serde_json::json!({
            "color": "#87b1f6",
            "font_style": "italic",
            "font_weight": 600,
        }))
        .ok();
        recolor(
            &mut slot,
            Rgba {
                r: 0x11 as f32 / 255.,
                g: 0x22 as f32 / 255.,
                b: 0x33 as f32 / 255.,
                a: 1.,
            },
        );
        let value = serde_json::to_value(slot.expect("a style")).expect("serializes");
        assert_eq!(value["font_style"], serde_json::json!("italic"));
        assert_eq!(value["font_weight"], serde_json::json!(600));
        assert_eq!(value["color"], serde_json::json!("#112233ff"));
    }

    #[test]
    fn recolor_names_an_unnamed_slot() {
        let mut slot = None;
        recolor(
            &mut slot,
            Rgba {
                r: 1.,
                g: 0.,
                b: 0.,
                a: 1.,
            },
        );
        let value = serde_json::to_value(slot.expect("a style")).expect("serializes");
        assert_eq!(value["color"], serde_json::json!("#ff0000ff"));
    }
}
