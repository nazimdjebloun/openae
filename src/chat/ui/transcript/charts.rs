//! Charts in a reply. Agents draw them with characters in a fenced block;
//! a drawing [`parse`] understands becomes a real chart in the block's
//! place, and copies as the text it was. Other drawings stay text, with
//! their lines close enough to meet.

mod parse;

use gpui_kit::component::text::{MarkdownNode, MarkdownParseContext, TextView, markdown_ast};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Div, FontWeight, PathBuilder, Pixels, SharedString, Window, canvas, div,
    linear_color_stop, linear_gradient, point, px, relative,
};

use self::parse::{Bar, Chart, Figure, Spark, is_drawing};
use super::pinned::Pinned;
use super::{CODE_LINE, DRAWING_LINE, Follow, blocks, plain_markdown_view};
use crate::ui::copy_button;
use crate::ui::size;
use crate::ui::tight;
use crate::ui::tokens;
use crate::ui::tokens::{color, radius, space, text};

const CHART: &str = "chart";
const DRAWING: &str = "drawing";

/// The longest a bar grows, so its value stays near its name.
const BAR_WIDTH: Pixels = px(520.);
const BAR: Pixels = px(8.);
const PLOT_HEIGHT: Pixels = px(168.);
/// The most room one column of a plot takes.
const SLOT: Pixels = px(96.);
const TICK_LINE: Pixels = px(16.);
/// More ticks than this leave out every other one.
const MAX_TICKS: usize = 6;
/// Longer drawings are parsed in the background, a frame too late for the
/// card's height.
const MAX_DRAWING: usize = 3500;

/// `view` with its text charts drawn, and code blocks and tables able to
/// switch between wrapping and scrolling.
pub(super) fn drawn(view: TextView, key: &str, follow: Option<Follow>) -> TextView {
    let code_key = key.to_owned();
    let table_key = key.to_owned();
    let table_follow = follow;
    view.markdown_block_parser(read)
        .markdown_block_renderer(CHART, |node, _, _| match node.data::<Figure>() {
            Some(figure) => card(node, figure),
            None => div().into_any_element(),
        })
        .markdown_block_renderer(DRAWING, |node, _, _| {
            plain_markdown_view("drawing", fenced(node.as_text()), DRAWING_LINE)
                .text_size(text::base())
                .line_height(relative(CODE_LINE))
        })
        .markdown_block_parser(blocks::read)
        .markdown_block_renderer(blocks::CODE, move |node, window, cx| {
            blocks::render_code(node, &code_key, window, cx)
        })
        .markdown_block_renderer(blocks::TABLE, move |node, window, cx| {
            blocks::render_table(node, &table_key, table_follow.clone(), window, cx)
        })
}

fn fenced(text: &str) -> String {
    format!("~~~~text\n{text}\n~~~~")
}

/// The chart or drawing in a fenced block without a language of its own.
fn read(node: &markdown_ast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    let markdown_ast::Node::Code(code) = node else {
        return None;
    };
    let is_text = code.lang.as_deref().is_none_or(|lang| {
        ["text", "txt", "plain", "plaintext", "ascii", "chart"]
            .iter()
            .any(|name| lang.eq_ignore_ascii_case(name))
    });
    let source = cx.node_source(node)?;
    // Until the block is closed its rows are still arriving.
    let closed = source
        .trim_end()
        .rsplit_once('\n')
        .is_some_and(|(_, last)| last.contains("```") || last.contains("~~~"));
    if !is_text || !closed || !is_drawing(&code.value) {
        return None;
    }
    let node = match Figure::parse(&code.value) {
        Some(figure) => {
            let name = figure.title.clone().unwrap_or_else(|| "Chart".to_owned());
            MarkdownNode::new(CHART, figure).accessibility_label(name)
        }
        None if code.value.len() <= MAX_DRAWING && !code.value.contains("~~~~") => {
            MarkdownNode::new(DRAWING, ())
        }
        None => return None,
    };
    Some(node.text(code.value.clone()).markdown(source.to_owned()))
}

/// The card a chart sits in: the one code has.
fn card(node: &MarkdownNode, figure: &Figure) -> AnyElement {
    let source = node.as_text().to_owned();
    let place = node.source_range().map_or(0, |range| range.start);
    v_flex()
        .id(("chart", place))
        .relative()
        .w_full()
        .min_w_0()
        .gap(space::s3())
        .px(space::s4())
        .py(tokens::chat::CHART_PADDING)
        .bg(color::block_surface())
        .border_1()
        .border_color(color::border_subtle())
        .rounded(radius::LG)
        .text_size(text::sm())
        .line_height(relative(1.5))
        .children(figure.title.clone().map(|title| {
            div()
                .pr(tokens::chat::CHART_CORNER)
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(title)
        }))
        .child(match &figure.chart {
            Chart::Bars { bars, track } => match bars.as_slice() {
                [bar] if *track => gauge(bar),
                _ => bar_rows(bars, *track),
            },
            Chart::Sparks(rows) => spark_rows(rows),
            Chart::Heat {
                columns,
                rows,
                legend,
            } => heat(columns, rows, legend),
            Chart::Line {
                axis,
                points,
                labels,
            } => line(axis, points, labels),
            Chart::Columns { axis, columns } => column_plot(axis, columns),
        })
        .children(figure.notes.iter().map(|note| quiet(note.clone())))
        .child(Pinned::over_card(copy_button(
            "copy-chart",
            "Copy as text",
            move |_| source.clone(),
        )))
        .into_any_element()
}

fn quiet(words: impl Into<SharedString>) -> Div {
    div()
        .text_size(text::xs())
        .line_height(TICK_LINE)
        .text_color(color::text_tertiary())
        .child(words.into())
}

// Rows ----------------------------------------------------------------------

fn row_height() -> Pixels {
    (text::sm() * 1.75).round()
}

/// One column of a chart made of rows. The columns are side by side, so
/// each is as wide as its widest cell and the rows line up.
fn column(cells: impl Iterator<Item = AnyElement>) -> Div {
    v_flex().flex_shrink_0().children(cells.map(|cell| {
        h_flex()
            .h(row_height())
            .items_center()
            .whitespace_nowrap()
            .child(cell)
    }))
}

fn label_column<'a>(labels: impl Iterator<Item = &'a String>) -> Div {
    column(labels.map(|label| {
        div()
            .text_color(color::text_secondary())
            .child(label.clone())
            .into_any_element()
    }))
}

fn value_column<'a>(values: impl Iterator<Item = &'a String>) -> Div {
    column(values.map(|value| {
        div()
            .text_color(color::text())
            .child(value.clone())
            .into_any_element()
    }))
    .items_end()
}

/// A bar from its baseline, rounded at the end that says something.
fn bar(share: f32, track: bool) -> Div {
    h_flex()
        .w_full()
        .h(BAR)
        .when(track, |lane| {
            lane.bg(color::hover())
                .rounded(radius::SM)
                .overflow_hidden()
        })
        .when(share > 0., |lane| {
            lane.child(
                div()
                    .h_full()
                    .w(relative(share))
                    .min_w(tokens::chat::CHART_LEAST)
                    .rounded_r(radius::SM)
                    .when(track, |fill| fill.rounded_l(radius::SM))
                    .bg(color::accent()),
            )
        })
}

fn bar_rows(bars: &[Bar], track: bool) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(space::s3())
        .child(label_column(bars.iter().map(|bar| &bar.label)))
        .child(
            v_flex()
                .flex_1()
                .min_w(tokens::chat::CHART_VALUE)
                .max_w(BAR_WIDTH)
                .children(bars.iter().map(|row| {
                    h_flex()
                        .w_full()
                        .h(row_height())
                        .items_center()
                        .child(bar(row.share, track))
                })),
        )
        .child(value_column(bars.iter().map(|bar| &bar.value)))
        .into_any_element()
}

/// One bar on a track: its value is the headline.
fn gauge(row: &Bar) -> AnyElement {
    v_flex()
        .w_full()
        .max_w(BAR_WIDTH)
        .gap(space::s2())
        .child(
            h_flex()
                .w_full()
                .items_baseline()
                .gap(space::s2())
                .when(!row.value.is_empty(), |words| {
                    words.child(
                        div()
                            .text_size(text::lg())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color::text())
                            .child(row.value.clone()),
                    )
                })
                .when(!row.label.is_empty(), |words| {
                    words.child(
                        div()
                            .text_color(color::text_secondary())
                            .child(row.label.clone()),
                    )
                }),
        )
        .child(bar(row.share, true))
        .into_any_element()
}

fn spark_rows(rows: &[Spark]) -> AnyElement {
    h_flex()
        .w_full()
        .items_start()
        .gap(space::s4())
        .child(label_column(rows.iter().map(|row| &row.label)))
        .child(column(rows.iter().map(|row| {
            let height = row_height() - tight::LG;
            h_flex()
                .h(height)
                .items_end()
                .gap(tight::XXS)
                .children(row.levels.iter().map(|level| {
                    div()
                        .w(tokens::chat::SPARK_BAR)
                        .h((height * *level).max(tokens::chat::CHART_LEAST))
                        .rounded_t(radius::XS)
                        .bg(color::accent())
                }))
                .into_any_element()
        })))
        .child(value_column(rows.iter().map(|row| &row.value)))
        .into_any_element()
}

// Heatmap -------------------------------------------------------------------

/// One hue, stronger with the level. Nothing still shows as a cell.
fn heat_color(level: f32) -> gpui_kit::Rgba {
    if level <= 0. {
        color::hover()
    } else {
        color::accent().opacity(level.powf(1.35))
    }
}

fn heat(columns: &[String], rows: &[(String, Vec<f32>)], legend: &[(f32, String)]) -> AnyElement {
    let named = |level: f32| {
        legend
            .iter()
            .find(|(at, name)| *at == level && !name.is_empty())
            .map(|(_, name)| name.clone())
    };
    let cell = || {
        div()
            .flex_1()
            .min_w(tokens::chat::HEAT_CELL_LEAST)
            .max_w(tokens::chat::HEAT_CELL_MOST)
    };
    let heads = (!columns.is_empty()).then(|| {
        h_flex().w_full().gap(tight::XXS).children(
            columns
                .iter()
                .map(|name| cell().flex().justify_center().child(quiet(name.clone()))),
        )
    });
    let cells = rows.iter().enumerate().map(|(row, (label, levels))| {
        h_flex()
            .w_full()
            .h(row_height())
            .py(tight::HAIR)
            .gap(tight::XXS)
            .children(levels.iter().enumerate().map(|(column, level)| {
                let place = [Some(label.clone()), columns.get(column).cloned()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" ");
                let tip = named(*level).map(|name| format!("{place} · {name}"));
                cell()
                    .id(("heat", row * levels.len() + column))
                    .h_full()
                    .rounded(radius::SM)
                    .bg(heat_color(*level))
                    .when_some(tip, |cell, tip| {
                        cell.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
            }))
    });
    v_flex()
        .w_full()
        .gap(space::s3())
        .child(
            h_flex()
                .w_full()
                .items_end()
                .gap(space::s3())
                .child(label_column(rows.iter().map(|(label, _)| label)))
                .child(v_flex().flex_1().min_w_0().children(heads).children(cells)),
        )
        .when(!legend.is_empty(), |chart| {
            chart.child(
                h_flex()
                    .flex_wrap()
                    .gap(space::s3())
                    .children(legend.iter().map(|(level, name)| {
                        h_flex()
                            .items_center()
                            .gap(tight::LG)
                            .child(
                                div()
                                    .size(size::color_dot())
                                    .rounded(radius::DOT)
                                    .bg(heat_color(*level)),
                            )
                            .when(!name.is_empty(), |item| item.child(quiet(name.clone())))
                    })),
            )
        })
        .into_any_element()
}

// Plots ---------------------------------------------------------------------

/// The ticks and hairlines of `axis` around `plot`, with `labels` under it.
fn framed(axis: &[(f32, String)], plot: impl IntoElement, labels: Option<Div>) -> AnyElement {
    let step = if axis.len() > MAX_TICKS { 2 } else { 1 };
    // Counted from the lowest, which is the one that has to stay.
    let ticks: Vec<&(f32, String)> = axis.iter().rev().step_by(step).collect();
    let widest = ticks
        .iter()
        .map(|(_, name)| name.chars().count())
        .max()
        .unwrap_or(0);
    let at = |height: f32| relative(1. - height);
    h_flex()
        .w_full()
        .items_start()
        .pt(TICK_LINE / 2.)
        .gap(space::s2())
        .when(widest > 0, |frame| {
            frame.child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .w((text::xs() * 0.65 * widest as f32).ceil())
                    .h(PLOT_HEIGHT)
                    .children(ticks.iter().map(|(height, name)| {
                        quiet(name.clone())
                            .absolute()
                            .right_0()
                            .top(at(*height))
                            .mt(-TICK_LINE / 2.)
                            .whitespace_nowrap()
                    })),
            )
        })
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(space::s2())
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(PLOT_HEIGHT)
                        .children(ticks.iter().map(|(height, _)| {
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top(at(*height))
                                .h(size::hairline())
                                .bg(color::border_subtle())
                        }))
                        .child(div().absolute().inset_0().child(plot)),
                )
                .children(labels),
        )
        .into_any_element()
}

fn line(axis: &[(f32, String)], points: &[(f32, f32)], labels: &[(f32, String)]) -> AnyElement {
    let points = points.to_vec();
    let plot = canvas(
        |_, _, _| {},
        move |bounds, (), window, _| paint_line(&points, bounds, window),
    )
    .size_full();
    let labels = (!labels.is_empty()).then(|| {
        div()
            .relative()
            .w_full()
            .h(TICK_LINE)
            .children(labels.iter().map(|(x, name)| {
                // Without a width of its own, its middle is where it stands.
                div()
                    .absolute()
                    .left(relative(*x))
                    .w(px(0.))
                    .flex()
                    .justify_center()
                    .child(quiet(name.clone()).flex_shrink_0().whitespace_nowrap())
            }))
    });
    // The last label is centered on the edge and needs the room.
    div()
        .w_full()
        .pr(space::s4())
        .child(framed(axis, plot, labels))
        .into_any_element()
}

fn paint_line(points: &[(f32, f32)], bounds: Bounds<Pixels>, window: &mut Window) {
    let at = |(x, y): (f32, f32)| {
        point(
            bounds.left() + bounds.size.width * x,
            bounds.bottom() - bounds.size.height * y,
        )
    };
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    let mut area = PathBuilder::fill();
    let mut stroke = PathBuilder::stroke(tokens::chat::CHART_LINE);
    area.move_to(at((first.0, 0.)));
    area.line_to(at(*first));
    stroke.move_to(at(*first));
    for point in &points[1..] {
        area.line_to(at(*point));
        stroke.line_to(at(*point));
    }
    area.line_to(at((last.0, 0.)));
    area.close();
    let tint = color::accent();
    if let Ok(area) = area.build() {
        window.paint_path(
            area,
            linear_gradient(
                180.,
                linear_color_stop(tint.opacity(0.16), 0.),
                linear_color_stop(tint.opacity(0.), 1.),
            ),
        );
    }
    if let Ok(stroke) = stroke.build() {
        window.paint_path(stroke, tint);
    }
}

fn column_plot(axis: &[(f32, String)], columns: &[(String, f32)]) -> AnyElement {
    let slot = || div().flex_1().min_w_0().max_w(SLOT).flex().justify_center();
    let bars = h_flex()
        .size_full()
        .items_end()
        .children(columns.iter().map(|(_, height)| {
            slot().h_full().items_end().child(
                div()
                    .w(relative(0.6))
                    .max_w(tokens::chat::COLUMN_MOST)
                    .h(relative(*height))
                    .rounded_t(radius::SM)
                    .bg(color::accent()),
            )
        }));
    let names = h_flex().w_full().children(
        columns
            .iter()
            .map(|(name, _)| slot().child(quiet(name.clone()).truncate())),
    );
    // No wider than its columns, so the hairlines end with them.
    div()
        .w_full()
        .max_w(SLOT * (columns.len() as f32 + 0.5))
        .child(framed(axis, bars, Some(names)))
        .into_any_element()
}
