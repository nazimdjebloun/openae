//! The conversation, its panels and the session list.

use gpui_kit::{Pixels, px};

/// The activity panel until its height is measured, and one row of it.
pub const PANEL_GUESS: Pixels = px(600.);
pub const ACTIVITY_ROW_GUESS: Pixels = px(56.);

/// How close to its end a console is kept there as it prints.
pub const CONSOLE_FOLLOWS: Pixels = px(24.);

/// The bar with a server's address, and the one that stops what runs.
pub const ADDRESS_BAR: Pixels = px(40.);
pub const STOP_BAR: Pixels = px(48.);

/// The room beside the words of the button that opens the activity panel.
pub const ACTIVITY_BUTTON_SIDES: Pixels = px(7.);

/// The mark and the words of an empty activity panel.
pub const BLANK_MARK: Pixels = px(44.);
pub const BLANK_WIDTH: Pixels = px(260.);

/// The fields of a long question before they scroll, in a low window and in a
/// tall one, and the narrowest one gets before it takes a line of its own.
pub const FIELDS_LEAST: Pixels = px(112.);
pub const FIELDS_MOST: Pixels = px(260.);
pub const ANSWER_FIELD: Pixels = px(220.);

/// The widest a conversation's title grows in its header.
pub const HEADER_TITLE: Pixels = px(300.);

/// The line a request leaves once it is answered.
pub const ANSWERED_LINE: Pixels = px(22.);

/// The narrowest the text of a waiting message gets.
pub const HELD_WORDS: Pixels = px(200.);

/// A row's sub-agent count, and the branch that leads to each sub-agent.
pub const AGENTS_PILL: Pixels = px(17.);
pub const AGENT_BRANCH: Pixels = px(8.);

/// The gap between a thread's mark and its text.
pub const THREAD_GAP: Pixels = px(10.);

/// How far past its edges the session list draws rows.
pub const LIST_AHEAD: Pixels = px(400.);

/// The names in the activity details.
pub const META_LABEL: Pixels = px(88.);

/// A provider's round mark, and the logo in it.
pub const PROVIDER_MARK: Pixels = px(24.);
pub const PROVIDER_LOGO: Pixels = px(20.);

/// What lies between the composer's text and a list over it.
pub const POPUP_ABOVE: Pixels = px(28.);

/// How far the composer's shadow reaches.
pub const COMPOSER_SHADOW: Pixels = px(8.);

/// An attachment's card, and the button that takes it away.
pub const ATTACHMENT_LEAST: Pixels = px(150.);
pub const ATTACHMENT_MOST: Pixels = px(232.);
pub const ATTACHMENT_REMOVE: Pixels = px(30.);

/// The model picker: its height, a provider's logo in it, the efforts beside
/// the models, and what is said after a model's name.
pub const PICKER_HEIGHT: Pixels = px(300.);
pub const PICKER_LOGO: Pixels = px(18.);
pub const EFFORTS_WIDTH: Pixels = px(92.);
pub const EFFORT_ROW: Pixels = px(26.);
pub const MODEL_NOTE: Pixels = px(104.);

/// The widest the model's and the mode's name grow in the composer.
pub const MODEL_PILL: Pixels = px(268.);
pub const MODE_PILL: Pixels = px(180.);

/// The room around the words of a code card, under its header.
pub const CODE_PADDING: Pixels = px(14.);

/// A chart's card, and what its title leaves free for the button in the corner.
pub const CHART_PADDING: Pixels = px(14.);
pub const CHART_CORNER: Pixels = px(32.);

/// The least a bar shows, and the room for its number.
pub const CHART_LEAST: Pixels = px(2.);
pub const CHART_VALUE: Pixels = px(40.);

/// A line in a chart, a bar of a small one, and the widest a column grows.
pub const CHART_LINE: Pixels = px(2.);
pub const SPARK_BAR: Pixels = px(6.);
pub const COLUMN_MOST: Pixels = px(32.);

/// A cell of a heat map.
pub const HEAT_CELL_LEAST: Pixels = px(8.);
pub const HEAT_CELL_MOST: Pixels = px(56.);

/// The button that goes to the newest message: its arrow, the room left of it,
/// and how far it comes up from.
pub const JUMP_ICON: Pixels = px(15.);
pub const JUMP_LEFT: Pixels = px(9.);
pub const JUMP_RISE: Pixels = px(14.);

/// The marks beside the conversation, one for each message, and the list they
/// open.
pub const RAIL_MARK: Pixels = px(2.);
pub const RAIL_STEP: Pixels = px(10.);
pub const RAIL_LIST_WIDTH: Pixels = px(280.);
pub const RAIL_LIST_HEIGHT: Pixels = px(320.);

/// The widest a tool's name grows before what it did.
pub const TOOL_NAME: Pixels = px(168.);
