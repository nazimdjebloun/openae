//! Opening something new in a pane: the icons at the end of a tab strip, and the
//! same choices while nothing is open.

use gpui_kit::Action;
use gpui_kit::assets::IconName;
use gpui_kit::component::dock::PanelId;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, WeakEntity};

use super::{Workspace, dispatch};
use crate::commands::{NewBrowserTab, NewChat, NewTerminal};
use crate::ui::{self, Button, space};

/// What can be opened from nothing.
#[derive(Clone, Copy)]
enum NewTab {
    Chat,
    Terminal,
    Browser,
}

impl NewTab {
    const ALL: [Self; 3] = [Self::Chat, Self::Terminal, Self::Browser];

    fn id(self) -> &'static str {
        match self {
            Self::Chat => "tab-new-chat",
            Self::Terminal => "tab-new-terminal",
            Self::Browser => "tab-new-browser",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Chat => "New chat",
            Self::Terminal => "New terminal",
            Self::Browser => "New browser tab",
        }
    }

    /// The chat one is the rail's, so both read as chats.
    fn icon(self) -> Icon {
        match self {
            Self::Chat => Icon::empty().path("icons/rail-chat.svg"),
            Self::Terminal => Icon::new(IconName::SquareTerminal),
            Self::Browser => Icon::new(IconName::Globe),
        }
    }

    fn action(self) -> Box<dyn Action> {
        match self {
            Self::Chat => Box::new(NewChat),
            Self::Terminal => Box::new(NewTerminal),
            Self::Browser => Box::new(NewBrowserTab),
        }
    }
}

/// An icon for each, at the far right of the tabs of the pane showing `shown`. What is
/// clicked opens in that pane.
pub(super) fn icons(workspace: &WeakEntity<Workspace>, shown: Option<PanelId>) -> Vec<AnyElement> {
    NewTab::ALL
        .into_iter()
        .map(|new| {
            let workspace = workspace.clone();
            ui::icon_button(new.id(), new.icon(), new.label())
                .action(new.action())
                .on_click(move |_, window, cx| {
                    workspace
                        .update(cx, |this, cx| {
                            // New tabs go to the active pane: make it this one.
                            if shown.is_some() {
                                this.active_panel = shown;
                            }
                            match new {
                                NewTab::Chat => this.new_chat(window, cx),
                                NewTab::Terminal => this.new_terminal(window, cx),
                                NewTab::Browser => this.new_page(window, cx),
                            }
                        })
                        .ok();
                })
                .into_any_element()
        })
        .collect()
}

/// The same choices as buttons, for a project with no tab open: there is no
/// strip then to hold the icons.
pub(super) fn buttons() -> Div {
    h_flex()
        .flex_wrap()
        .justify_center()
        .gap(space::s2())
        .child(
            Button::new("empty-new-chat")
                .label(NewTab::Chat.label())
                .icon(NewTab::Chat.icon())
                .outline()
                .small()
                .on_click(dispatch(NewChat)),
        )
        .child(
            Button::new("empty-new-terminal")
                .label(NewTab::Terminal.label())
                .icon(NewTab::Terminal.icon())
                .outline()
                .small()
                .on_click(dispatch(NewTerminal)),
        )
        .child(
            Button::new("empty-new-browser")
                .label(NewTab::Browser.label())
                .icon(NewTab::Browser.icon())
                .outline()
                .small()
                .on_click(dispatch(NewBrowserTab)),
        )
}
