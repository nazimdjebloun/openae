//! Graph lanes for a log: which column each commit's dot sits in, and the
//! lines into and out of each row, so the History tab can draw branches
//! and merges beside the commits.
//!
//! Works on the commits already loaded, newest first, as the log reads
//! them. A lane is a column waiting for a commit: a commit takes the lane
//! that waited for it (the leftmost, when several did: branches meeting),
//! hands that lane to its first parent, and opens lanes for its other
//! parents (or joins lanes already waiting for them). Lanes nobody waits
//! on any more close, and the rightmost empty ones are dropped, so the
//! graph stays as narrow as the history allows.

use crate::history::CommitSummary;
use crate::repo::CommitId;

/// A line through one row, from a lane at one end to a lane at the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    /// The lane it starts in.
    pub from: u16,
    /// The lane it ends in.
    pub to: u16,
    /// Which lane's color it takes.
    pub color: u16,
}

/// One commit's row of the graph.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GraphRow {
    /// The lane the commit's dot is in.
    pub node: u16,
    /// The color of the commit's lane.
    pub color: u16,
    /// Lines from the top of the row to its middle (`to` is the node for
    /// lines that end at the commit).
    pub top: Vec<Edge>,
    /// Lines from the middle of the row to its bottom (`from` is the node
    /// for lines to the commit's parents).
    pub bottom: Vec<Edge>,
    /// How many lanes the row spans.
    pub width: u16,
}

/// A lane: the commit it waits for, and its color.
#[derive(Debug, Clone, Copy)]
struct Lane {
    waits_for: CommitId,
    color: u16,
}

/// The graph rows for `commits`, newest first: one row per commit.
pub fn graph(commits: &[CommitSummary]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<Lane>> = Vec::new();
    let mut next_color: u16 = 0;
    let mut rows = Vec::with_capacity(commits.len());
    let lane_index = |ix: usize| u16::try_from(ix).unwrap_or(u16::MAX);
    for commit in commits {
        let waiting: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, lane)| lane.is_some_and(|lane| lane.waits_for == commit.id))
            .map(|(ix, _)| ix)
            .collect();
        let (node, color) = match waiting.first() {
            Some(&ix) => (ix, lanes[ix].map_or(0, |lane| lane.color)),
            None => {
                let ix = free_lane(&lanes, None);
                if ix == lanes.len() {
                    lanes.push(None);
                }
                next_color = next_color.wrapping_add(1);
                (ix, next_color - 1)
            }
        };
        let mut row = GraphRow {
            node: lane_index(node),
            color,
            ..GraphRow::default()
        };
        // Into the row: lanes meeting at the commit, and the others passing.
        for (ix, lane) in lanes.iter().enumerate() {
            let Some(lane) = lane else { continue };
            let to = if lane.waits_for == commit.id {
                node
            } else {
                ix
            };
            row.top.push(Edge {
                from: lane_index(ix),
                to: lane_index(to),
                color: lane.color,
            });
        }
        for &ix in &waiting {
            lanes[ix] = None;
        }
        // Out of the row: to the parents.
        for (nth, parent) in commit.parents.iter().enumerate() {
            let existing = lanes
                .iter()
                .position(|lane| lane.is_some_and(|lane| lane.waits_for == *parent));
            let (to, edge_color) = match (nth, existing) {
                // The first parent carries the commit's lane on, unless a
                // lane already waits for it to the left.
                (_, Some(ix)) if nth > 0 || ix < node => {
                    (ix, lanes[ix].map_or(color, |lane| lane.color))
                }
                (0, _) => {
                    lanes[node] = Some(Lane {
                        waits_for: *parent,
                        color,
                    });
                    (node, color)
                }
                _ => {
                    let ix = free_lane(&lanes, Some(node));
                    if ix == lanes.len() {
                        lanes.push(None);
                    }
                    let lane_color = next_color;
                    next_color = next_color.wrapping_add(1);
                    lanes[ix] = Some(Lane {
                        waits_for: *parent,
                        color: lane_color,
                    });
                    (ix, lane_color)
                }
            };
            row.bottom.push(Edge {
                from: row.node,
                to: lane_index(to),
                color: edge_color,
            });
        }
        // The lanes that only passed the commit go on down.
        let passing: Vec<Edge> = row
            .top
            .iter()
            .filter(|edge| edge.from == edge.to && edge.to != row.node)
            .copied()
            .collect();
        row.bottom.extend(passing);
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        let widest = row
            .top
            .iter()
            .chain(&row.bottom)
            .flat_map(|edge| [edge.from, edge.to])
            .chain([row.node])
            .max()
            .unwrap_or(0);
        row.width = widest + 1;
        rows.push(row);
    }
    rows
}

/// The leftmost empty lane other than `taken`, or one past the end.
fn free_lane(lanes: &[Option<Lane>], taken: Option<usize>) -> usize {
    lanes
        .iter()
        .enumerate()
        .position(|(ix, lane)| lane.is_none() && Some(ix) != taken)
        .unwrap_or(lanes.len())
}
