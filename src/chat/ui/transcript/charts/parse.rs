//! Reads the charts agents draw with characters: bars, gauges, sparklines,
//! heatmaps, line plots and column plots.
//!
//! A drawing is only taken when every line of it is understood. Anything
//! else stays the text it is, so nothing the agent wrote goes missing.

/// A chart, with the words around it.
#[derive(Clone, Debug, PartialEq)]
pub struct Figure {
    pub title: Option<String>,
    /// Lines under the drawing.
    pub notes: Vec<String>,
    pub chart: Chart,
}

/// Every height and length is a share of the full one, 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub enum Chart {
    Bars {
        bars: Vec<Bar>,
        /// The drawing shows what is left to the full length.
        track: bool,
    },
    Sparks(Vec<Spark>),
    Heat {
        /// Empty, or one name for each column.
        columns: Vec<String>,
        rows: Vec<HeatRow>,
        legend: Vec<(f32, String)>,
    },
    Line {
        axis: Vec<(f32, String)>,
        points: Vec<(f32, f32)>,
        labels: Vec<(f32, String)>,
    },
    Columns {
        axis: Vec<(f32, String)>,
        columns: Vec<(String, f32)>,
    },
}

/// A row's name and the level of each cell.
pub type HeatRow = (String, Vec<f32>);

#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub label: String,
    pub share: f32,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spark {
    pub label: String,
    pub levels: Vec<f32>,
    pub value: String,
}

/// More lines than this is a dump, not a chart.
const MAX_LINES: usize = 60;
/// A longer label is a sentence.
const MAX_LABEL: usize = 40;
/// How far a bar may be drawn from what its number says before the numbers
/// are not what it shows (a log scale).
const DRAWN_SLACK: f64 = 0.12;
/// A flat stretch of a line longer than this was meant flat. A shorter one
/// is a slope drawn in steps.
const FLAT: usize = 12;

const RISING: &str = "▁▂▃▄▅▆▇█";
const PARTIAL: &str = "▏▎▍▌▋▊▉";
const FULL: &str = "█■▰▮▓▇";
const TRACK: &str = "░▒□▱▯";
const AXIS: &str = "┤┼├│┃└╰┴";

impl Figure {
    /// The chart `text` draws, if all of it is one.
    pub fn parse(text: &str) -> Option<Self> {
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty() && !is_rule(line))
            .collect();
        if lines.len() > MAX_LINES || text.contains('\t') {
            return None;
        }
        let first = lines.iter().position(|line| is_drawn(line))?;
        let last = lines.iter().rposition(|line| is_drawn(line))?;
        let (lead, body, tail) = (&lines[..first], &lines[first..=last], &lines[last + 1..]);
        plot(lead, body, tail)
            .or_else(|| heat(lead, body, tail))
            .or_else(|| figure(lead, tail, rows(body)?))
    }
}

/// Whether `text` holds a drawing at all: blocks, or lines that have to meet
/// the ones above and below.
pub fn is_drawing(text: &str) -> bool {
    text.lines().any(is_drawn)
}

fn figure(lead: &[&str], tail: &[&str], chart: Chart) -> Option<Figure> {
    if lead.len() > 2 || tail.len() > 3 {
        return None;
    }
    let words: Vec<&str> = lead.iter().map(|line| line.trim()).collect();
    Some(Figure {
        title: (!words.is_empty()).then(|| words.join(" · ")),
        notes: tail.iter().map(|line| line.trim().to_owned()).collect(),
        chart,
    })
}

fn is_mark(c: char) -> bool {
    [RISING, PARTIAL, FULL, TRACK]
        .iter()
        .any(|set| set.contains(c))
}

fn is_drawn(line: &str) -> bool {
    line.chars()
        .any(|c| is_mark(c) || ('\u{2500}'..='\u{257f}').contains(&c))
}

/// A line drawn across, which says nothing.
fn is_rule(line: &str) -> bool {
    line.trim().chars().all(|c| "─━═-=".contains(c))
}

/// `text` as a number and what is around it: "$12.4 M" is 12.4 of "$M".
fn number(text: &str) -> Option<(f64, String)> {
    let mut digits = String::new();
    let mut unit = String::new();
    let mut ended = false;
    for c in text.trim().chars() {
        match c {
            '0'..='9' | '.' if !ended => digits.push(c),
            ',' if !ended && !digits.is_empty() => {}
            // A second number: not one value.
            '0'..='9' => return None,
            _ => {
                ended = !digits.is_empty();
                if !c.is_whitespace() {
                    unit.push(c);
                }
            }
        }
    }
    Some((digits.parse().ok()?, unit))
}

/// The share a value says itself: "85 / 100" or "85%".
fn stated_share(value: &str) -> Option<f64> {
    let share = match value.split_once('/') {
        Some((part, whole)) => number(part)?.0 / number(whole)?.0,
        None => match number(value)? {
            (percent, unit) if unit == "%" => percent / 100.,
            _ => return None,
        },
    };
    (0. ..=1.).contains(&share).then_some(share)
}

/// The names in a line, each with the column its middle is over.
fn names(line: &str) -> Vec<(f32, String)> {
    let wide = line.trim().contains("  ");
    let chars: Vec<char> = line.chars().collect();
    let mut found: Vec<(usize, usize)> = Vec::new();
    for (at, _) in chars.iter().enumerate().filter(|(_, c)| **c != ' ') {
        match found.last_mut() {
            Some((_, end)) if at <= *end + usize::from(wide) => *end = at + 1,
            _ => found.push((at, at + 1)),
        }
    }
    found
        .into_iter()
        .map(|(start, end)| {
            let name = chars[start..end].iter().collect();
            ((start + end) as f32 / 2., name)
        })
        .collect()
}

// Rows ----------------------------------------------------------------------

/// One row: a name, a run of marks and a value, any of them missing.
struct Row {
    label: String,
    run: Vec<char>,
    value: String,
}

fn row(line: &str) -> Option<Row> {
    let start = line.find(is_mark).unwrap_or(line.len());
    let (label, rest) = line.split_at(start);
    if rest.is_empty() {
        // A row whose bar has no length: its name and value stand apart.
        let (label, value) = line.trim().rsplit_once("  ")?;
        return (value.contains(|c: char| c.is_ascii_digit()) && !is_drawn(label)).then(|| Row {
            label: label.trim().to_owned(),
            run: Vec::new(),
            value: value.trim().to_owned(),
        });
    }
    let end = rest.find(|c| !is_mark(c)).unwrap_or(rest.len());
    let (run, value) = rest.split_at(end);
    let label = label
        .trim_end_matches([' ', '[', '|', '│', '┃', '┤', '├', '▕', ':'])
        .trim_start();
    let value = value.trim_start_matches([']', '|', '│', '┃', '┤']).trim();
    (!is_drawn(label) && !is_drawn(value) && label.chars().count() <= MAX_LABEL).then(|| Row {
        label: label.to_owned(),
        run: run.chars().collect(),
        value: value.to_owned(),
    })
}

fn rows(body: &[&str]) -> Option<Chart> {
    let rows: Vec<Row> = body.iter().map(|line| row(line)).collect::<Option<_>>()?;
    let rising = |row: &Row| row.run.iter().any(|c| "▁▂▃▄▅▆".contains(*c));
    if rows.iter().any(rising) {
        sparks(rows)
    } else {
        bars(rows)
    }
}

fn sparks(rows: Vec<Row>) -> Option<Chart> {
    rows.into_iter()
        .map(|row| {
            let levels = row
                .run
                .iter()
                .map(|c| Some((RISING.chars().position(|level| level == *c)? + 1) as f32 / 8.))
                .collect::<Option<Vec<_>>>()?;
            (levels.len() >= 4).then_some(Spark {
                label: row.label,
                levels,
                value: row.value,
            })
        })
        .collect::<Option<_>>()
        .map(Chart::Sparks)
}

/// The filled and the empty length of a run: one kind of mark, an unfinished
/// one, then one kind of track. Two kinds would be two things in one bar.
fn lengths(run: &[char], kind: &mut Option<char>) -> Option<(f64, f64)> {
    let (mut filled, mut empty) = (0., 0.);
    let mut track = None;
    for &c in run {
        if let Some(eighths) = PARTIAL.chars().position(|part| part == c) {
            if track.is_some() || filled % 1. != 0. {
                return None;
            }
            filled += (eighths + 1) as f64 / 8.;
        } else if TRACK.contains(c) {
            if *track.get_or_insert(c) != c {
                return None;
            }
            empty += 1.;
        } else {
            if track.is_some() || filled % 1. != 0. || *kind.get_or_insert(c) != c {
                return None;
            }
            filled += 1.;
        }
    }
    Some((filled, empty))
}

fn bars(rows: Vec<Row>) -> Option<Chart> {
    let mut kind = None;
    let drawn = rows
        .iter()
        .map(|row| lengths(&row.run, &mut kind))
        .collect::<Option<Vec<_>>>()?;
    let track = drawn.iter().any(|(_, empty)| *empty > 0.);
    let longest = drawn.iter().map(|(filled, _)| *filled).fold(0., f64::max);
    let full = if track {
        drawn.iter().map(|(a, b)| a + b).fold(0., f64::max)
    } else {
        longest
    };
    // One bar compares with nothing, unless it has a track to fill.
    if longest <= 0. || (rows.len() == 1 && !track) {
        return None;
    }
    let mut shares: Vec<f64> = drawn.iter().map(|(filled, _)| filled / full).collect();
    // The numbers are finer than the characters, where both agree.
    if let Some(stated) = stated(&rows, track)
        && stated
            .iter()
            .zip(&shares)
            .all(|(stated, drawn)| (stated - drawn).abs() <= DRAWN_SLACK)
    {
        shares = stated;
    }
    let bars = rows
        .into_iter()
        .zip(shares)
        .map(|(row, share)| Bar {
            label: row.label,
            share: share as f32,
            value: row.value,
        })
        .collect();
    Some(Chart::Bars { bars, track })
}

/// The shares the rows' values give, when all of them give one.
fn stated(rows: &[Row], track: bool) -> Option<Vec<f64>> {
    if track {
        return rows.iter().map(|row| stated_share(&row.value)).collect();
    }
    let values = rows
        .iter()
        .map(|row| number(&row.value))
        .collect::<Option<Vec<_>>>()?;
    let most = values.iter().map(|(value, _)| *value).fold(0., f64::max);
    let same = values.windows(2).all(|pair| pair[0].1 == pair[1].1);
    (same && most > 0.).then(|| values.iter().map(|(value, _)| value / most).collect())
}

// Heatmaps ------------------------------------------------------------------

fn shade(c: char) -> Option<f32> {
    Some(match c {
        '·' | '.' | '-' => 0.,
        '░' => 0.25,
        '▒' => 0.5,
        '▓' => 0.75,
        '█' | '■' => 1.,
        _ => return None,
    })
}

/// A cell: one shade, however wide it is drawn.
fn cell(token: &str) -> Option<f32> {
    let first = token.chars().next()?;
    token.chars().all(|c| c == first).then(|| shade(first))?
}

/// A row of cells with room between them.
fn spaced_cells(line: &str) -> Option<HeatRow> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let cells = tokens
        .iter()
        .rev()
        .take_while(|token| cell(token).is_some())
        .count();
    let (label, cells) = tokens.split_at(tokens.len() - cells);
    let label = label.join(" ");
    let cells: Vec<f32> = cells.iter().filter_map(|token| cell(token)).collect();
    (cells.len() >= 3 && !is_drawn(&label)).then_some((label, cells))
}

/// A row of cells drawn without room between them, one character each.
fn packed_cells(line: &str) -> Option<HeatRow> {
    let row = row(line).filter(|row| row.value.is_empty() && row.run.len() >= 5)?;
    let cells = row.run.iter().map(|c| shade(*c)).collect::<Option<_>>()?;
    Some((row.label, cells))
}

fn heat(lead: &[&str], body: &[&str], tail: &[&str]) -> Option<Figure> {
    let read = |cells: fn(&str) -> Option<HeatRow>| {
        let rows: Vec<HeatRow> = body.iter().map_while(|line| cells(line)).collect();
        (rows.len() >= 2).then_some(rows)
    };
    let rows = read(spaced_cells).or_else(|| {
        // Shades that only fall along the row are bars on their track.
        read(packed_cells).filter(|rows| {
            rows.iter()
                .any(|(_, cells)| !cells.is_sorted_by(|a, b| a >= b))
        })
    })?;
    let width = rows[0].1.len();
    if rows.iter().any(|(_, cells)| cells.len() != width) {
        return None;
    }
    let legend = match &body[rows.len()..] {
        [] => Vec::new(),
        [line] => legend(line)?,
        _ => return None,
    };
    let (columns, lead) = match lead.split_last() {
        Some((heads, above))
            if heads.starts_with(' ') && heads.split_whitespace().count() == width =>
        {
            (heads.split_whitespace().map(str::to_owned).collect(), above)
        }
        // Heads over some of the columns only: they can't be placed.
        Some((heads, _)) if heads.starts_with("   ") => return None,
        _ => (Vec::new(), lead),
    };
    let chart = Chart::Heat {
        columns,
        rows,
        legend,
    };
    figure(lead, tail, chart)
}

/// "legend: ░ low █ peak", or "Less ░▒▓█ More".
fn legend(line: &str) -> Option<Vec<(f32, String)>> {
    let mut items: Vec<(f32, String)> = Vec::new();
    let mut before = Vec::new();
    for token in line.split_whitespace() {
        if token.eq_ignore_ascii_case("legend:") || token.eq_ignore_ascii_case("legend") {
            continue;
        }
        if token
            .chars()
            .all(|c| c != '-' && c != '.' && shade(c).is_some())
        {
            items.extend(
                token
                    .chars()
                    .filter_map(shade)
                    .map(|level| (level, String::new())),
            );
        } else if is_drawn(token) {
            return None;
        } else if let Some((_, name)) = items.last_mut() {
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(token);
        } else {
            before.push(token);
        }
    }
    if !before.is_empty() {
        let first = items.first_mut().filter(|(_, name)| name.is_empty())?;
        first.1 = before.join(" ");
    }
    (items.len() >= 2).then_some(items)
}

// Plots ---------------------------------------------------------------------

/// A drawing beside a vertical axis.
fn plot(lead: &[&str], body: &[&str], tail: &[&str]) -> Option<Figure> {
    let mut at = None;
    let mut rows = body
        .iter()
        .map(|line| {
            let chars: Vec<char> = line.chars().collect();
            let axis = chars.iter().position(|c| AXIS.contains(*c))?;
            let label: String = chars[..axis].iter().collect();
            let label = label.trim().to_owned();
            let is_tick = label.is_empty() || (label.len() <= 12 && number(&label).is_some());
            (is_tick && *at.get_or_insert(axis) == axis)
                .then(|| (label, chars[axis + 1..].to_vec()))
        })
        .collect::<Option<Vec<_>>>()?;
    let left = at? + 1;

    let is_floor =
        |cells: &[char]| !cells.is_empty() && cells.iter().all(|c| "─━┬┴┼╴╶".contains(*c));
    let floor = rows
        .last()
        .is_some_and(|(_, cells)| is_floor(cells))
        .then(|| rows.pop())
        .flatten();
    let count = rows.len();
    if count < 3 {
        return None;
    }
    // How high a row is: counted from the floor, or from the lowest row.
    let height = |row: usize| match floor {
        Some(_) => (count - row) as f32 / count as f32,
        None => (count - 1 - row) as f32 / (count - 1) as f32,
    };
    let mut axis: Vec<(f32, String)> = rows
        .iter()
        .enumerate()
        .filter(|(_, (label, _))| !label.is_empty())
        .map(|(row, (label, _))| (height(row), label.clone()))
        .collect();
    axis.extend(
        floor
            .iter()
            .filter(|(label, _)| !label.is_empty())
            .map(|(label, _)| (0., label.clone())),
    );
    // The names under the floor start about where it does.
    let (labels, tail) = match tail.split_first() {
        Some((line, below))
            if floor.is_some() && line.len() - line.trim_start().len() + 2 >= left =>
        {
            (names(line), below)
        }
        _ => (Vec::new(), tail),
    };
    let labels: Vec<(f32, String)> = labels
        .into_iter()
        .map(|(middle, name)| ((middle - left as f32).max(0.), name))
        .collect();

    let cells: Vec<Vec<char>> = rows.into_iter().map(|(_, cells)| cells).collect();
    let chart = match line(&cells) {
        Some(points) => {
            let end = labels
                .iter()
                .map(|(x, _)| *x)
                .chain(points.last().map(|(x, _)| *x as f32))
                .fold(1., f32::max);
            Chart::Line {
                axis,
                points: points
                    .into_iter()
                    .map(|(x, row)| (x as f32 / end, height(row)))
                    .collect(),
                labels: labels
                    .into_iter()
                    .map(|(x, name)| (x / end, name))
                    .collect(),
            }
        }
        None => {
            let heights = columns(&cells)?;
            if heights.len() != labels.len() || floor.is_none() {
                return None;
            }
            Chart::Columns {
                axis,
                columns: labels
                    .into_iter()
                    .map(|(_, name)| name)
                    .zip(heights)
                    .collect(),
            }
        }
    };
    figure(lead, tail, chart)
}

/// The turns of a line drawn with corners, as columns and rows. `None` for
/// anything but one line.
fn line(cells: &[Vec<char>]) -> Option<Vec<(usize, usize)>> {
    let width = cells.iter().map(Vec::len).max()?;
    // Where the line crosses each edge between two columns.
    let mut edges: Vec<Option<usize>> = vec![None; width + 1];
    for column in 0..width {
        let (mut from, mut to) = (None, None);
        for (row, cells) in cells.iter().enumerate() {
            let (left, right) = match cells.get(column).copied().unwrap_or(' ') {
                ' ' | '│' | '┃' => (false, false),
                '─' | '━' | '●' | '•' | '○' | '◆' => (true, true),
                '╯' | '╮' | '┘' | '┐' => (true, false),
                '╭' | '╰' | '┌' | '└' => (false, true),
                _ => return None,
            };
            if (left && from.replace(row).is_some()) || (right && to.replace(row).is_some()) {
                return None;
            }
        }
        if from.is_some() && edges[column].is_none() {
            edges[column] = from;
        }
        edges[column + 1] = to;
    }

    // Level stretches: first and last edge, and the row.
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    for (edge, row) in edges.iter().enumerate() {
        let Some(row) = *row else { continue };
        match runs.last_mut() {
            Some((_, end, level)) if *level == row => *end = edge,
            _ => runs.push((edge, edge, row)),
        }
    }
    let last = runs.len().checked_sub(1)?;
    let mut points = Vec::new();
    for (index, (start, end, row)) in runs.into_iter().enumerate() {
        let flat = end - start > FLAT;
        if flat || index == 0 {
            points.push((start, row));
        }
        if !flat && index != 0 && index != last {
            points.push(((start + end) / 2, row));
        }
        if (flat || index == last) && points.last() != Some(&(end, row)) {
            points.push((end, row));
        }
    }
    (points.len() >= 3).then_some(points)
}

/// The heights of columns standing apart.
fn columns(cells: &[Vec<char>]) -> Option<Vec<f32>> {
    let width = cells.iter().map(Vec::len).max()?;
    let mut heights: Vec<f32> = Vec::new();
    let mut inside = false;
    for column in 0..width {
        let mut height = 0.;
        let mut topped = false;
        for cells in cells.iter().rev() {
            let level = match cells.get(column).copied().unwrap_or(' ') {
                ' ' => {
                    topped = true;
                    continue;
                }
                '■' | '▓' | '▮' => 1.,
                c => (RISING.chars().position(|level| level == c)? + 1) as f32 / 8.,
            };
            // Something above a gap is not a column.
            if topped {
                return None;
            }
            height += level;
            topped = level < 1.;
        }
        let height = height / cells.len() as f32;
        if height == 0. {
            inside = false;
        } else if inside {
            // As wide as it is drawn, a column has one height.
            if heights.last() != Some(&height) {
                return None;
            }
        } else {
            heights.push(height);
            inside = true;
        }
    }
    (heights.len() >= 2).then_some(heights)
}
