//! The pieces every GitHub surface is drawn from: the sidebar's lists, a
//! pull request's or issue's tab, and a CI run's. They follow the agent
//! sidebar's rows and the diff cards: one state glyph per thing, two lines
//! of text, hairline cards, and springs for whatever moves.
//!
//! They only draw. What a click does is the caller's.

mod facts;
mod folds;
mod header;
mod meter;
mod row;
mod sections;
mod skeletons;
mod tab_bar;
mod timeline;
mod verdict;

pub(crate) use facts::{
    avatar, copy_pill, fact, label_chip, label_tint, link, merged_tint, person, plain_pill,
    short_sha,
};
pub(crate) use folds::{Folds, fold};
pub(crate) use header::{Head, tab_header};
pub(crate) use meter::{check_meter, step_pips};
pub(crate) use row::{Row, row_button};
pub(crate) use sections::{
    banner, framed, group_label, page, placeholder, ruled, trouble, width_of,
};
pub(crate) use skeletons::{
    bar, skeleton_cards, skeleton_comments, skeleton_detail, skeleton_details, skeleton_list,
    skeleton_page,
};
pub(crate) use tab_bar::{ICON as TAB_ICON, TabItem, tab_bar};
pub(crate) use timeline::{comment_card, glyph_node, icon_node, prose, timeline_item};
pub(crate) use verdict::{check_verdict, verdict};
