use gpui_kit::Div;

use crate::chat::at_work::AtWork;

use super::{
    AnyElement, FluentBuilder, FontWeight, InteractiveElement, IntoElement, PROJECT_COLORS,
    ParentElement, PathBuf, Project, Rgba, SharedString, Styled, color, div, radius, size, ui,
};
use crate::ui::tight;

/// A project's face on the rail: its favicon or chosen image, or else two
/// letters on a rounded tile of its color. A little dimmed at rest, full
/// strength on hover and while open; faded with a warning dot when its folder
/// is gone. A dot in its top corner says what its agents do: a filled one
/// waits for the user, a hollow one works. One in the bottom corner says that
/// something `unsent` is typed in one of its chats.
pub(super) fn project_avatar(
    project: &Project,
    icon: Option<PathBuf>,
    active: bool,
    missing: bool,
    agents: AtWork,
    unsent: bool,
) -> AnyElement {
    let tint = project_color(project.color_index());
    let letters: SharedString = project.monogram().into();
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
            .rounded(radius::MD)
            .bg(tint)
            .text_color(letter)
            .text_size(size::project_letters())
            .font_weight(FontWeight::MEDIUM)
            .line_height(size::project_avatar())
            .child(letters)
            .into_any_element()
    };
    let face = match icon {
        Some(path) => ui::pictures::icon(&path, size::project_avatar(), radius::SM, monogram)
            .into_any_element(),
        None => monogram(),
    };
    let rest = if missing {
        0.4
    } else if active {
        1.
    } else {
        0.9
    };
    div()
        .relative()
        .size(size::project_avatar())
        .flex_shrink_0()
        .child(
            div()
                .size_full()
                .opacity(rest)
                .when(!missing && !active, |face| {
                    face.group_hover("rail-slot", |face| face.opacity(1.))
                })
                .child(face),
        )
        .children(agents_dot(agents))
        .children((unsent && !missing).then(|| {
            corner_dot(color::draft(), false)
                .bottom(-size::rail_agents() / 2. + size::rail_agents_edge())
        }))
        .when(missing, |avatar| {
            avatar.child(
                div()
                    .absolute()
                    .right(-tight::XXS)
                    .bottom(-tight::XXS)
                    .size(size::rail_dot())
                    .rounded_full()
                    .bg(color::warning()),
            )
        })
        .into_any_element()
}

/// The dot for what a project's agents do, over the avatar's top corner and
/// not dimmed with it.
fn agents_dot(agents: AtWork) -> Option<AnyElement> {
    let tint = if agents.waiting > 0 {
        color::info()
    } else if agents.working {
        color::text_secondary()
    } else {
        return None;
    };
    Some(
        corner_dot(tint, agents.waiting == 0)
            .top(-size::rail_agents() / 2. + size::rail_agents_edge())
            .into_any_element(),
    )
}

/// A dot over the avatar's right edge, cut out of it, for one of the corners
/// there; hollow with a `hole`.
fn corner_dot(tint: Rgba, hole: bool) -> Div {
    div()
        .absolute()
        .right(-size::rail_agents() / 2. + size::rail_agents_edge())
        .size(size::rail_agents())
        .p(size::rail_agents_edge())
        .rounded_full()
        .bg(color::window_opaque())
        .child(
            div()
                .size_full()
                .rounded_full()
                .when(hole, |dot| {
                    dot.border_color(tint).border(size::rail_agents_edge())
                })
                .when(!hole, |dot| dot.bg(tint)),
        )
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
