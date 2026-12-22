//! What a view shows when it has nothing yet. gpui-component's `Empty`.

use gpui_kit::component::empty::{
    Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::*;

use crate::ui::tokens::{color, size};

pub fn empty_state(icon: IconName, title: &'static str, description: &'static str) -> Empty {
    Empty::new().size_full().header(
        EmptyHeader::new()
            .media(
                EmptyMedia::new()
                    .with_variant(EmptyMediaVariant::Icon)
                    .child(
                        Icon::new(icon)
                            .size(size::icon())
                            .text_color(color::text_secondary()),
                    ),
            )
            .title(EmptyTitle::new().child(title))
            .description(EmptyDescription::new().child(description)),
    )
}
