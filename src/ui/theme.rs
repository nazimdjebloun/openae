//! Applies the design tokens to the window and to gpui-kit's theme.

use std::sync::Arc;

use gpui_kit::component::highlighter::{SyntaxColors, ThemeStyle};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, Window, WindowAppearance, WindowBackgroundAppearance, px};
use settings::BackdropPref;

use super::runtime::{self, Appearance};
use super::tokens::{color, radius};
use super::window_effects;

/// What shows through the window behind the app.
///
/// Follows the backdrop setting. Override with
/// `OPENAE_BACKDROP=blur|mica|mica-alt|transparent|opaque`.
pub fn backdrop() -> WindowBackgroundAppearance {
    match std::env::var("OPENAE_BACKDROP").as_deref() {
        Ok("mica") => WindowBackgroundAppearance::MicaBackdrop,
        Ok("mica-alt") => WindowBackgroundAppearance::MicaAltBackdrop,
        Ok("transparent") => WindowBackgroundAppearance::Transparent,
        Ok("opaque") => WindowBackgroundAppearance::Opaque,
        Ok("blur") => WindowBackgroundAppearance::Blurred,
        _ => match runtime::with(|runtime| runtime.backdrop) {
            BackdropPref::Acrylic => WindowBackgroundAppearance::Blurred,
            BackdropPref::Mica => WindowBackgroundAppearance::MicaBackdrop,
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
    runtime::apply(settings, system_is_light(window));
    apply(cx);
    let appearance = backdrop();
    window.set_background_appearance(appearance);
    // Switching materials leaves DWM state behind that can stop the new one
    // from showing; this puts it right again.
    window_effects::set_backdrop(window, appearance);
}

/// Loads the active theme and points every gpui-kit color and font at our
/// runtime.
pub fn install(cx: &mut App) {
    apply(cx);
}

/// Fills the syntax names the bundled theme leaves unnamed, from the
/// palette and from the theme's own colors where a name means the same
/// thing. An unnamed name resolves to no style, which paints the token as
/// plain text — no highlighting at all, in languages where such tokens are
/// most of the file (variables and punctuation in JavaScript).
fn fill_syntax_gaps(syntax: &mut gpui_kit::component::highlighter::SyntaxColors) {
    let tinted = |color: Rgba| {
        serde_json::from_value::<ThemeStyle>(serde_json::json!({
            "color": runtime::format_hex(color, false)
        }))
        .ok()
    };
    let or = |slot: &mut Option<ThemeStyle>, fallback: Option<ThemeStyle>| {
        if slot.is_none() {
            *slot = fallback;
        }
    };
    or(&mut syntax.variable, tinted(color::text()));
    or(&mut syntax.operator, tinted(color::text_secondary()));
    or(&mut syntax.label, tinted(color::text_secondary()));
    or(&mut syntax.punctuation, tinted(color::text_tertiary()));
    or(
        &mut syntax.punctuation_bracket,
        tinted(color::text_tertiary()),
    );
    or(
        &mut syntax.punctuation_delimiter,
        tinted(color::text_tertiary()),
    );
    or(
        &mut syntax.punctuation_list_marker,
        tinted(color::text_tertiary()),
    );
    or(
        &mut syntax.punctuation_special,
        tinted(color::text_tertiary()),
    );
    or(&mut syntax.preproc, syntax.keyword);
    or(&mut syntax.enum_, syntax.type_);
    or(&mut syntax.variant, syntax.type_);
}

/// One syntax style in a single taught color, for slots the bundled theme
/// leaves unnamed.
fn tinted_style(color: Rgba) -> Option<ThemeStyle> {
    serde_json::from_value::<ThemeStyle>(serde_json::json!({
        "color": runtime::format_hex(color, false)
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
        serde_json::json!(runtime::format_hex(color, false)),
    );
    if let Ok(restyled) = serde_json::from_value::<ThemeStyle>(value) {
        *slot = Some(restyled);
    }
}

/// Points the bundled syntax colors at the active palette. The bundled
/// light theme's comments are electric blue and its keywords pure blue;
/// the bundled dark theme fits only its own background. Deriving the core
/// slots from the palette's info/success/warning/accent roles keeps code
/// readable and in keeping with every built-in palette, preset and saved
/// theme, while slots the palette says nothing about (punctuation,
/// emphasis) keep the bundled treatment.
fn recolor_syntax(syntax: &mut SyntaxColors) {
    let (accent, info, success, warning, danger) = (
        color::accent(),
        color::info(),
        color::success(),
        color::warning(),
        color::danger(),
    );
    let (text, secondary, tertiary) = (
        color::text(),
        color::text_secondary(),
        color::text_tertiary(),
    );
    let type_color = runtime::mix(info, accent, 0.45);
    recolor(&mut syntax.keyword, info);
    recolor(&mut syntax.preproc, info);
    recolor(&mut syntax.tag, info);
    for slot in [
        &mut syntax.string,
        &mut syntax.string_escape,
        &mut syntax.string_regex,
        &mut syntax.string_special,
        &mut syntax.string_special_symbol,
        &mut syntax.text_literal,
        &mut syntax.text_code_span,
    ] {
        recolor(slot, success);
    }
    for slot in [
        &mut syntax.number,
        &mut syntax.boolean,
        &mut syntax.constant,
        &mut syntax.title,
    ] {
        recolor(slot, warning);
    }
    for slot in [
        &mut syntax.type_,
        &mut syntax.enum_,
        &mut syntax.variant,
        &mut syntax.constructor,
    ] {
        recolor(slot, type_color);
    }
    recolor(&mut syntax.function, runtime::mix(text, info, 0.55));
    recolor(&mut syntax.property, runtime::mix(text, secondary, 0.5));
    recolor(
        &mut syntax.attribute,
        runtime::mix(warning, secondary, 0.35),
    );
    recolor(&mut syntax.comment, tertiary);
    recolor(&mut syntax.comment_doc, tertiary);
    recolor(&mut syntax.hint, tertiary);
    recolor(&mut syntax.variable, text);
    recolor(
        &mut syntax.variable_special,
        runtime::mix(text, danger, 0.4),
    );
    recolor(&mut syntax.operator, secondary);
    recolor(&mut syntax.label, secondary);
    recolor(&mut syntax.embedded, secondary);
    recolor(&mut syntax.link_text, accent);
    recolor(&mut syntax.link_uri, accent);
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
        // The dim behind dialogs. A black veil, not the
        // near-opaque window tint: enough to set off a dialog that wears the
        // panels' own color.
        k.overlay = c(match runtime.palette.appearance {
            Appearance::Dark => Rgba {
                r: 0.,
                g: 0.,
                b: 0.,
                a: 0.4,
            },
            Appearance::Light => Rgba {
                r: 0.,
                g: 0.,
                b: 0.,
                a: 0.12,
            },
        });

        // Text. `muted` is also the surface of fenced code blocks and table
        // headers, so it follows the window transparency like the chat
        // surfaces.
        k.muted = c(color::block_surface());
        k.muted_foreground = c(color::text_secondary());
        k.link = c(color::accent());
        k.link_hover = c(color::accent_hover());
        k.link_active = c(color::accent_pressed());

        // Interaction.
        k.accent = c(color::hover());
        k.accent_foreground = c(color::text());
        k.ring = c(color::accent());
        k.caret = c(color::accent());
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
        // White on the soft danger red, whatever the accent is: the accent's
        // own on-color is dark on the default light-grey accent and made
        // danger labels unreadable against the red.
        k.button_danger_foreground = c(Rgba {
            r: 1.,
            g: 1.,
            b: 1.,
            a: 1.,
        });

        // Status.
        k.danger = c(color::danger());
        k.warning = c(color::warning());
        k.success = c(color::success());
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
        fill_syntax_gaps(&mut highlight.style.syntax);
        recolor_syntax(&mut highlight.style.syntax);
        // The bundled theme colors keywords, strings and functions, but
        // leaves variables, operators, punctuation and preprocessor lines
        // unnamed — and an unnamed token paints as plain text, which reads
        // as no highlighting at all in languages (JavaScript, JSON) where
        // those tokens are most of the file. Fill what is missing from the
        // palette, and from the theme's own colors where a name means the
        // same thing.
        let syntax = &mut highlight.style.syntax;
        let hex = |color: Rgba| runtime::format_hex(color, false);
        let tinted = |color: Rgba| {
            serde_json::from_value::<ThemeStyle>(serde_json::json!({ "color": hex(color) })).ok()
        };
        let (keyword, type_, text_tertiary, text_secondary) = (
            syntax.keyword,
            syntax.type_,
            tinted(color::text_tertiary()),
            tinted(color::text_secondary()),
        );
        let fill = |slot: &mut Option<ThemeStyle>, style: Option<ThemeStyle>| {
            if slot.is_none() {
                *slot = style;
            }
        };
        fill(&mut syntax.variable, tinted(color::text()));
        fill(&mut syntax.operator, text_secondary);
        fill(&mut syntax.label, text_secondary);
        fill(&mut syntax.punctuation, text_tertiary);
        fill(&mut syntax.punctuation_bracket, text_tertiary);
        fill(&mut syntax.punctuation_delimiter, text_tertiary);
        fill(&mut syntax.punctuation_list_marker, text_tertiary);
        fill(&mut syntax.punctuation_special, text_tertiary);
        fill(&mut syntax.preproc, keyword);
        fill(&mut syntax.enum_, type_);
        fill(&mut syntax.variant, type_);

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
    let base = &mut gpui_kit::base::Theme::global_mut(cx).tokens.colors;
    base.background = base.background.opacity(0.);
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
