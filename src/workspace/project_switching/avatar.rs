use super::{
    AnyElement, FluentBuilder, FontWeight, InteractiveElement, IntoElement, ObjectFit,
    PROJECT_COLORS, ParentElement, PathBuf, Project, Rgba, SharedString, Styled, StyledImage,
    color, div, img, px, radius, size,
};

/// A project's face on the rail: its favicon or chosen image, or else its
/// initial on a rounded tile of its color. Dimmed at rest like the rail's
/// icons, full strength on hover and while open; faded with a warning dot
/// when its folder is gone.
pub(super) fn project_avatar(
    project: &Project,
    icon: Option<PathBuf>,
    active: bool,
    missing: bool,
) -> AnyElement {
    let tint = project_color(project.color_index());
    let initial: SharedString = project
        .monogram()
        .chars()
        .next()
        .map(String::from)
        .unwrap_or_else(|| "?".into())
        .into();
    let letter = if luminance(tint) > 0.6 {
        rgb(0.08, 0.08, 0.09)
    } else {
        rgb(1., 1., 1.)
    };
    let monogram = move || {
        div()
            .size(size::project_avatar())
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius::SM + px(1.))
            .bg(tint)
            .text_color(letter)
            .text_size(size::project_initial())
            .font_weight(FontWeight::MEDIUM)
            .line_height(size::project_avatar())
            .child(initial.clone())
            .into_any_element()
    };
    let face = match icon {
        Some(path) => img(path)
            .size(size::project_avatar())
            .rounded(radius::SM)
            .object_fit(ObjectFit::Contain)
            .with_fallback(monogram.clone())
            .into_any_element(),
        None => monogram(),
    };
    let rest = if missing {
        0.4
    } else if active {
        1.
    } else {
        0.78
    };
    div()
        .relative()
        .size(size::project_avatar())
        .flex_shrink_0()
        .opacity(rest)
        .when(!missing && !active, |avatar| {
            avatar.group_hover("rail-slot", |avatar| avatar.opacity(1.))
        })
        .child(face)
        .when(missing, |avatar| {
            avatar.child(
                div()
                    .absolute()
                    .right(px(-2.))
                    .bottom(px(-2.))
                    .size(px(7.))
                    .rounded_full()
                    .bg(color::warning()),
            )
        })
        .into_any_element()
}

fn rgb(r: f32, g: f32, b: f32) -> Rgba {
    Rgba { r, g, b, a: 1. }
}

pub(super) fn project_color(index: u8) -> Rgba {
    let c = PROJECT_COLORS[usize::from(index) % PROJECT_COLORS.len()];
    rgb(
        ((c >> 16) & 0xff) as f32 / 255.,
        ((c >> 8) & 0xff) as f32 / 255.,
        (c & 0xff) as f32 / 255.,
    )
}

fn luminance(color: Rgba) -> f32 {
    0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b
}
