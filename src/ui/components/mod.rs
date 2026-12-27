//! The app's components: gpui-component widgets configured for openAE, one per
//! file. Colors reach the widgets through the theme (`ui::theme`); these
//! files pick the variant, size and layout so every view uses a widget the
//! same way. The few pieces gpui-component has no widget for (glass
//! surfaces, the panel header) are built from tokens here too.

mod action_menu;
mod button;
mod check_state;
mod chip;
mod command_palette;
mod controls;
mod counts;
mod dialog;
mod diff;
mod diff_card;
mod diff_steps;
mod dock;
mod empty_state;
mod field;
mod file_icon;
mod git_mark;
mod icon_button;
mod interaction;
mod lazy_rows;
mod list_item;
mod moves;
mod note;
mod section_header;
mod side_panel;
mod skeleton;
mod surface;
mod tabs;
mod text_prompt;
mod wordmark;

pub use action_menu::{ActionMenu, menu_at};
pub use button::Button;
pub use check_state::{check_state_icon, check_tint, status_chip};
pub use chip::{chip, count_pill, dot_chip, mark_chip, state_chip, wash_chip};
pub use command_palette::command_palette;
pub use controls::{SegmentItem, SegmentedControl, segmented_control, stepper, swatches, switch};
pub use counts::{Picked, check_box, line_counts, rolling};
pub use dialog::{
    CONFIRM_WIDTH, DIALOG_WIDTH, confirmation_card, dialog_frame, dialog_primary_button,
    dialog_secondary_button, styled_dialog,
};
pub use diff::{diff_toolbar, diff_view};
pub use diff_card::{
    DiffBody, DiffCard, DiffCards, MAX_EXPANDED, PatchRead, card_note, change_totals,
    diff_card_list, expand_label,
};
pub use diff_steps::{DiffChange, DiffSteps};
pub use dock::OpenAeDockSkin;
pub use empty_state::empty_state;
pub use field::{field, field_with, text_area};
pub use file_icon::{file_icon, folder_icon, set_scale as set_icon_scale, svg_image};
pub use git_mark::{git_color, git_mark};
pub use icon_button::{
    IconButton, RailState, RailTip, icon_button, icon_menu_button, icon_tray, rail_button,
    rail_count, rail_dot, rail_mark, rail_slot, rail_tray, rail_tray_button, toggle_button,
};
pub use interaction::InteractionExt;
pub use lazy_rows::lazy_rows;
pub use list_item::{list_item, two_line_row};
pub use moves::{CopyButton, chevron, copy_button, hold_button, icon_swap, retry_icon, unfold};
pub use note::{note, note_error, note_line};
pub use section_header::section_header;
pub use side_panel::{SLIDE, SidePanelState, side_panel, side_panel_header};
pub use skeleton::skeleton;
pub use surface::{card, main_card, main_card_corners};
pub use tabs::{TabEnd, tab, tab_strip};
pub use text_prompt::{
    Answer, PromptField, alert, alert_error, confirm, confirm_with_choice, decide, text_prompt,
};
pub use wordmark::wordmark;
