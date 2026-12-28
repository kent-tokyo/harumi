//! Tables drawn with ruled lines, or aligned in columns.

use super::layout::{Line, River, Word, lines, segments};
use super::text::{join, line_text};
use crate::VectorRule;

pub(super) struct Table {
    pub x0: f32,
    pub x1: f32,
    pub top: f32,
    pub bottom: f32,
    pub markdown: String,
}

#[derive(Clone, Copy)]
struct Segment {
    /// Position across the line (y of a horizontal rule, x of a vertical).
    at: f32,
    from: f32,
    to: f32,
}

const SNAP: f32 = 3.0;

fn split_rules(rules: &[VectorRule]) -> (Vec<Segment>, Vec<Segment>) {
    let (mut horizontal, mut vertical) = (Vec::new(), Vec::new());
    for r in rules {
        let (dx, dy) = ((r.x2 - r.x1).abs(), (r.y2 - r.y1).abs());
        if dy <= SNAP && dx > 8.0 {
            horizontal.push(Segment {
                at: (r.y1 + r.y2) / 2.0,
                from: r.x1.min(r.x2),
                to: r.x1.max(r.x2),
            });
        } else if dx <= SNAP && dy > 2.0 {
            vertical.push(Segment {
                at: (r.x1 + r.x2) / 2.0,
                from: r.y1.min(r.y2),
                to: r.y1.max(r.y2),
            });
        }
    }
    (merge(horizontal), merge(vertical))
}

/// Joins pieces of one line: borders are often drawn cell by cell.
fn merge(mut segments: Vec<Segment>) -> Vec<Segment> {
    segments.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut out = Vec::with_capacity(segments.len());
    let mut start = 0;
    for i in 1..=segments.len() {
        if i < segments.len() && segments[i].at - segments[i - 1].at <= SNAP / 2.0 {
            continue;
        }
        let band = &mut segments[start..i];
        start = i;
        band.sort_by(|a, b| a.from.total_cmp(&b.from));
        let mut run = band[0];
        for &next in &band[1..] {
            if next.from <= run.to + 2.0 * SNAP {
                run.to = run.to.max(next.to);
            } else {
                out.push(run);
                run = next;
            }
        }
        out.push(run);
    }
    out
}

/// Tables shaded instead of ruled draw each column border row by row: the
/// places where those pieces end are the row borders.
fn row_borders(rules: &[VectorRule]) -> Vec<Segment> {
    let pieces: Vec<&VectorRule> = rules
        .iter()
        .filter(|r| (r.x2 - r.x1).abs() <= SNAP && (r.y2 - r.y1).abs() > 8.0)
        .collect();
    let mut ends: Vec<(f32, f32)> = pieces
        .iter()
        .flat_map(|r| [(r.y1, r.x1), (r.y2, r.x1)])
        .collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut out = Vec::new();
    for row in ends.chunk_by(|a, b| b.0 - a.0 <= SNAP / 2.0) {
        let mut xs: Vec<f32> = row.iter().map(|e| e.1).collect();
        xs.sort_by(f32::total_cmp);
        xs.dedup_by(|a, b| *a - *b <= SNAP);
        if xs.len() >= 3 {
            out.push(Segment {
                at: row[0].0,
                from: xs[0],
                to: xs[xs.len() - 1],
            });
        }
    }
    if out.len() >= 5 { out } else { Vec::new() }
}

/// Sorted values with near neighbours merged.
fn snap(mut values: Vec<f32>) -> Vec<f32> {
    values.sort_by(f32::total_cmp);
    values.dedup_by(|a, b| *a - *b <= 2.0 * SNAP);
    values
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Tables whose cells are boxed by rules; returns them and the other words.
pub(super) fn ruled(mut words: Vec<Word>, rules: &[VectorRule]) -> (Vec<Table>, Vec<Word>) {
    let (mut horizontal, vertical) = split_rules(rules);
    // A table with many shaded rows and few rules needs the row borders; they
    // reach as far as the rules that were drawn.
    let ruled_rows = snap(horizontal.iter().map(|s| s.at).collect()).len();
    let mut borders = if ruled_rows <= 4 {
        row_borders(rules)
    } else {
        Vec::new()
    };
    for border in &mut borders {
        let (from, to) = (border.from, border.to);
        for h in horizontal.iter().filter(|h| h.from < to && h.to > from) {
            border.from = border.from.min(h.from);
            border.to = border.to.max(h.to);
        }
    }
    horizontal.extend(borders);
    let horizontal = merge(horizontal);
    let mut tables = Vec::new();
    if horizontal.is_empty() || vertical.is_empty() || horizontal.len() + vertical.len() > 4000 {
        return (tables, words);
    }
    let mut parent: Vec<usize> = (0..horizontal.len() + vertical.len()).collect();
    for (i, h) in horizontal.iter().enumerate() {
        for (j, v) in vertical.iter().enumerate() {
            if v.at >= h.from - SNAP
                && v.at <= h.to + SNAP
                && h.at >= v.from - SNAP
                && h.at <= v.to + SNAP
            {
                let a = find(&mut parent, i);
                let b = find(&mut parent, horizontal.len() + j);
                parent[a] = b;
            }
        }
    }
    let mut groups = std::collections::BTreeMap::new();
    for i in 0..parent.len() {
        let root = find(&mut parent, i);
        let group: &mut (Vec<Segment>, Vec<Segment>) = groups.entry(root).or_default();
        match i.checked_sub(horizontal.len()) {
            None => group.0.push(horizontal[i]),
            Some(j) => group.1.push(vertical[j]),
        }
    }
    for (mut h, v) in groups.into_values() {
        close_frame(&mut h, &v);
        let ys = snap(h.iter().map(|s| s.at).collect());
        let mut xs: Vec<f32> = v.iter().map(|s| s.at).collect();
        // Tables without side borders end where their rules do.
        xs.extend(h.iter().flat_map(|s| [s.from, s.to]));
        let xs = snap(xs);
        if ys.len() < 2 || xs.len() < 2 || ys.len() * xs.len() > 4000 {
            continue;
        }
        let (x0, x1) = (xs[0], xs[xs.len() - 1]);
        let (bottom, top) = (ys[0], ys[ys.len() - 1]);
        let (inside, rest): (Vec<_>, Vec<_>) = words.into_iter().partition(|w| {
            let x = (w.x0 + w.x1) / 2.0;
            let y = w.y + 0.3 * w.size;
            x > x0 && x < x1 && y > bottom && y < top
        });
        words = rest;
        let (ys, h) = split_bands(&inside, &xs, ys, h);
        let (xs, v) = split_figures(&inside, xs, v);
        match grid(&inside, &xs, &ys, &h, &v) {
            Some(markdown) => tables.push(Table {
                x0,
                x1,
                top,
                bottom,
                markdown,
            }),
            None => words.extend(inside),
        }
    }
    (tables, words)
}

/// A top or bottom border drawn as part of a frame leaves no rule of its own:
/// the column borders end where it is.
fn close_frame(h: &mut Vec<Segment>, v: &[Segment]) {
    if h.is_empty() || v.len() < 2 {
        return;
    }
    let (from, to) = h.iter().fold((f32::MAX, f32::MIN), |(lo, hi), s| {
        (lo.min(s.from), hi.max(s.to))
    });
    let (lowest, highest) = h.iter().fold((f32::MAX, f32::MIN), |(lo, hi), s| {
        (lo.min(s.at), hi.max(s.at))
    });
    // Every column border runs well past the outermost rule.
    let bottom = v
        .iter()
        .all(|s| s.from < lowest - 8.0)
        .then(|| v.iter().map(|s| s.from).fold(f32::MAX, f32::min));
    let top = v
        .iter()
        .all(|s| s.to > highest + 8.0)
        .then(|| v.iter().map(|s| s.to).fold(f32::MIN, f32::max));
    // Rules far apart next to a short end row enclose many rows that only
    // the text tells apart.
    let added: Vec<f32> = bottom
        .map(|y| lowest - y)
        .into_iter()
        .chain(top.map(|y| y - highest))
        .collect();
    let mut ys: Vec<f32> = h.iter().map(|s| s.at).collect();
    ys.sort_by(f32::total_cmp);
    let widest = ys.windows(2).map(|w| w[1] - w[0]).fold(0.0, f32::max);
    if added.iter().any(|&height| widest > 3.0 * height) {
        return;
    }
    h.extend(
        bottom
            .into_iter()
            .chain(top)
            .map(|at| Segment { at, from, to }),
    );
}

/// Adds row boundaries where rows are set apart by shading, not by rules:
/// a band whose lines each fill most columns holds one row per line.
fn split_bands(
    words: &[Word],
    xs: &[f32],
    mut ys: Vec<f32>,
    mut h: Vec<Segment>,
) -> (Vec<f32>, Vec<Segment>) {
    let columns = xs.len() - 1;
    let (x0, x1) = (xs[0], xs[columns]);
    let mut extra = Vec::new();
    for band in ys.windows(2) {
        let inside: Vec<Word> = words
            .iter()
            .filter(|w| {
                let y = w.y + 0.3 * w.size;
                y > band[0] && y <= band[1]
            })
            .cloned()
            .collect();
        let rows = lines(inside);
        // Wrapped cell text is set solid and leaves some column empty; shaded
        // rows are padded or fill every column.
        let padded = rows.windows(2).all(|w| w[0].y - w[1].y > 1.35 * w[1].size);
        let need = if padded {
            (columns * 3).div_ceil(5).max(3)
        } else {
            columns.max(3)
        };
        let full = rows.iter().filter(|line| {
            let mut used: Vec<usize> = line
                .words
                .iter()
                .map(|w| {
                    let middle = (w.x0 + w.x1) / 2.0;
                    xs[1..columns].iter().filter(|&&x| middle > x).count()
                })
                .collect();
            used.dedup();
            used.len() >= need
        });
        if rows.len() >= 3 && full.count() * 5 >= rows.len() * 4 {
            extra.extend(
                rows.windows(2)
                    .map(|w| (w[0].y + w[1].y) / 2.0 + 0.3 * w[1].size),
            );
        }
    }
    // Keep the grid small enough to fill cell by cell.
    if (ys.len() + extra.len()) * xs.len() > 4000 {
        return (ys, h);
    }
    h.extend(extra.iter().map(|&at| Segment {
        at,
        from: x0,
        to: x1,
    }));
    ys.extend(extra);
    ys.sort_by(f32::total_cmp);
    (ys, h)
}

/// Adds column borders inside a column that holds several columns of figures
/// with no rule between them.
fn split_figures(
    words: &[Word],
    mut xs: Vec<f32>,
    mut v: Vec<Segment>,
) -> (Vec<f32>, Vec<Segment>) {
    let figure = |w: &Word| {
        w.text.chars().any(|c| c.is_ascii_digit()) && !w.text.chars().any(char::is_alphabetic)
    };
    let mut extra = Vec::new();
    for band in xs.windows(2) {
        let column: Vec<Word> = words
            .iter()
            .filter(|w| {
                let x = (w.x0 + w.x1) / 2.0;
                x >= band[0] && x < band[1]
            })
            .cloned()
            .collect();
        let rows = lines(column);
        let figures: Vec<&Line> = rows
            .iter()
            .filter(|l| l.words.len() > 1 && l.words.iter().all(figure))
            .collect();
        if figures.len() < 4 || figures.len() * 10 < rows.len() * 7 {
            continue;
        }
        let top = figures
            .iter()
            .map(|l| l.y + l.size)
            .fold(f32::MIN, f32::max);
        let bottom = figures.iter().map(|l| l.y).fold(f32::MAX, f32::min);
        extra.extend(
            crossed_gaps(&figures, 0.6 * figures[0].size)
                .into_iter()
                .map(|at| Segment {
                    at,
                    from: bottom - 1.0,
                    to: top,
                }),
        );
    }
    // Keep the grid small enough to fill cell by cell.
    if (xs.len() + extra.len()) <= 64 {
        xs.extend(extra.iter().map(|s| s.at));
        xs.sort_by(f32::total_cmp);
        v.extend(extra);
    }
    (xs, v)
}

/// A cell of the output table: its text and how far it spans.
struct Cell {
    text: String,
    columns: usize,
    rows: usize,
}

fn covers(rules: &[Segment], at: f32, point: f32) -> bool {
    rules
        .iter()
        .any(|s| (s.at - at).abs() <= 2.0 * SNAP && s.from - SNAP <= point && s.to + SNAP >= point)
}

/// The grid between rule positions, joining cells with no rule between them.
fn grid(words: &[Word], xs: &[f32], ys: &[f32], h: &[Segment], v: &[Segment]) -> Option<String> {
    let columns = xs.len() - 1;
    let rows = ys.len() - 1;
    if rows < 2 || columns == 1 && rows < 4 {
        return None;
    }
    // Rules framing one column: the columns are set apart by space only.
    if columns == 1
        && let Some(markdown) = aligned_grid(words, f32::MAX)
    {
        return Some(markdown);
    }
    // Rows run top to bottom.
    let ys: Vec<f32> = ys.iter().rev().copied().collect();
    let mut taken = vec![false; columns * rows];
    let mut table: Vec<Vec<Cell>> = Vec::new();
    let (mut filled, mut total) = (0, 0);
    for r in 0..rows {
        let mut row = Vec::new();
        for c in 0..columns {
            if taken[r * columns + c] {
                continue;
            }
            let mid_y = (ys[r] + ys[r + 1]) / 2.0;
            let mut wide = 1;
            while c + wide < columns
                && !taken[r * columns + c + wide]
                && !covers(v, xs[c + wide], mid_y)
            {
                wide += 1;
            }
            let mid_x = (xs[c] + xs[c + 1]) / 2.0;
            let mut tall = 1;
            while r + tall < rows && !covers(h, ys[r + tall], mid_x) {
                tall += 1;
            }
            for dr in 0..tall {
                for dc in 0..wide {
                    taken[(r + dr) * columns + c + dc] = true;
                }
            }
            let cell: Vec<Word> = words
                .iter()
                .filter(|w| {
                    let x = (w.x0 + w.x1) / 2.0;
                    let y = w.y + 0.3 * w.size;
                    x >= xs[c] && x < xs[c + wide] && y <= ys[r] && y > ys[r + tall]
                })
                .cloned()
                .collect();
            let text = join(
                lines(cell)
                    .iter()
                    .map(line_text)
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str),
            );
            total += 1;
            filled += usize::from(!text.is_empty());
            row.push(Cell {
                text,
                columns: wide,
                rows: tall,
            });
        }
        table.push(row);
    }
    // A frame around a figure or a boxed paragraph is not a table, nor are
    // the gridlines of a chart with its few value labels.
    let chart = filled * 2 < total
        && table
            .iter()
            .flatten()
            .all(|c| !c.text.chars().any(char::is_alphabetic));
    (filled >= 3 && filled * 3 >= total && !chart && !contents(&table)).then(|| render(&table))
}

/// A ruled contents page: entries beside page numbers that only rise.
fn contents(table: &[Vec<Cell>]) -> bool {
    if table.iter().any(|row| row.len() != 2) {
        return false;
    }
    let pages: Vec<u32> = table
        .iter()
        .filter_map(|row| row[1].text.parse().ok())
        .collect();
    pages.len() >= 5 && pages.len() + 1 >= table.len() && pages.windows(2).all(|w| w[0] < w[1])
}

fn render(table: &[Vec<Cell>]) -> String {
    let spans = table.iter().flatten().any(|c| c.columns > 1 || c.rows > 1);
    let mut out = String::new();
    if spans {
        let escape = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        out.push_str("<table>\n");
        for row in table {
            out.push_str("<tr>");
            for cell in row {
                out.push_str("<td");
                if cell.columns > 1 {
                    out.push_str(&format!(" colspan=\"{}\"", cell.columns));
                }
                if cell.rows > 1 {
                    out.push_str(&format!(" rowspan=\"{}\"", cell.rows));
                }
                out.push_str(&format!(">{}</td>", escape(&cell.text)));
            }
            out.push_str("</tr>\n");
        }
        out.push_str("</table>");
    } else {
        for (i, row) in table.iter().enumerate() {
            out.push('|');
            for cell in row {
                out.push_str(&format!(" {} |", cell.text.replace('|', "\\|")));
            }
            out.push('\n');
            if i == 0 {
                out.push('|');
                out.push_str(&" --- |".repeat(row.len()));
                out.push('\n');
            }
        }
        out.pop();
    }
    out
}

/// Tables set in the booktabs style: horizontal rules of one width above and
/// below, and columns separated by space only.
pub(super) fn booktabs(
    mut words: Vec<Word>,
    rules: &[VectorRule],
    tables: &mut Vec<Table>,
) -> Vec<Word> {
    let (mut horizontal, _) = split_rules(rules);
    horizontal.retain(|s| s.to - s.from >= 100.0);
    horizontal.sort_by(|a, b| b.at.total_cmp(&a.at));
    if horizontal.len() > 200 {
        return words;
    }
    let mut used = vec![false; horizontal.len()];
    for first in 0..horizontal.len() {
        if used[first] {
            continue;
        }
        let top = horizontal[first];
        let mut cluster = vec![top.at];
        used[first] = true;
        for (next, rule) in horizontal.iter().enumerate().skip(first + 1) {
            if used[next]
                || (rule.from - top.from).abs() > 2.0 * SNAP
                || (rule.to - top.to).abs() > 2.0 * SNAP
            {
                continue;
            }
            let above = cluster[cluster.len() - 1];
            if !tabular(&words, top.from, top.to, rule.at, above) {
                break;
            }
            cluster.push(rule.at);
            used[next] = true;
        }
        // Rows just outside mean the rules bound only part of a table.
        let size = words
            .iter()
            .find(|w| w.y > cluster[cluster.len() - 1] && w.y < cluster[0])
            .map_or(10.0, |w| w.size);
        let (high, low) = (cluster[0], cluster[cluster.len() - 1]);
        let beyond = |from: f32, to: f32| {
            words.iter().any(|a| {
                let y = a.y + 0.3 * a.size;
                y > from
                    && y < to
                    && a.x0 > top.from - SNAP
                    && a.x1 < top.to + SNAP
                    && words.iter().any(|b| {
                        (b.y - a.y).abs() < 1.0
                            && b.x0 - a.x1 > 1.5 * a.size
                            && b.x1 < top.to + SNAP
                    })
            })
        };
        if cluster.len() < 2
            || cluster.len() == 2
                && (beyond(high, high + 1.8 * size) || beyond(low - 1.8 * size, low))
        {
            continue;
        }
        let (x0, x1) = (top.from, top.to);
        let (inside, rest): (Vec<_>, Vec<_>) = words.into_iter().partition(|w| {
            let x = (w.x0 + w.x1) / 2.0;
            let y = w.y + 0.3 * w.size;
            x > x0 - SNAP && x < x1 + SNAP && y > low && y < high
        });
        words = rest;
        // Column edges come from the body: headers may span several columns.
        let body_top = if cluster.len() > 2 { cluster[1] } else { high };
        match aligned_grid(&inside, body_top) {
            Some(markdown) => tables.push(Table {
                x0,
                x1,
                top: high,
                bottom: low,
                markdown,
            }),
            None => words.extend(inside),
        }
    }
    words
}

/// Whether the text between two rules is table rows rather than prose.
fn tabular(words: &[Word], x0: f32, x1: f32, low: f32, high: f32) -> bool {
    let inside: Vec<Word> = words
        .iter()
        .filter(|w| {
            let x = (w.x0 + w.x1) / 2.0;
            let y = w.y + 0.3 * w.size;
            x > x0 - SNAP && x < x1 + SNAP && y > low && y < high
        })
        .cloned()
        .collect();
    let rows = lines(inside);
    let gapped = rows
        .iter()
        .filter(|l| {
            l.words.len() <= 2
                || l.words
                    .windows(2)
                    .any(|w| w[1].x0 - w[0].x1 > 0.6 * w[1].size)
        })
        .count();
    rows.len() <= 2 || gapped * 2 >= rows.len()
}

fn aligned_grid(words: &[Word], body_top: f32) -> Option<String> {
    let rows = lines(words.to_vec());
    if rows.len() < 2 {
        return None;
    }
    let body: Vec<&Line> = rows.iter().filter(|l| l.y < body_top).collect();
    let basis: Vec<&Line> = if body.len() >= 2 {
        body
    } else {
        rows.iter().collect()
    };
    let size = rows[0].size;
    let mut spans: Vec<(f32, f32)> = basis
        .iter()
        .flat_map(|l| l.words.iter().map(|w| (w.x0, w.x1)))
        .collect();
    if basis.len() < 2 || spans.is_empty() {
        return None;
    }
    // A header alone may tell the columns apart when the body is empty.
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut edges = column_gaps(&spans, 0.6 * size);
    // A subheading or a note across the table hides the gaps below it.
    let through = crossed_gaps(&basis, 0.6 * size);
    if through.len() > edges.len() {
        edges = through;
    }
    if edges.is_empty() {
        spans = rows
            .iter()
            .flat_map(|l| l.words.iter().map(|w| (w.x0, w.x1)))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        edges = column_gaps(&spans, 0.6 * size);
    }
    let columns = edges.len() + 1;
    if !(2..=16).contains(&columns) {
        return None;
    }
    let mut grid: Vec<Vec<String>> = Vec::new();
    let mut previous_y = f32::MAX;
    for row in &rows {
        let close = previous_y - row.y <= 1.35 * size;
        previous_y = row.y;
        let mut cells: Vec<Vec<Word>> = vec![Vec::new(); columns];
        for word in &row.words {
            let middle = (word.x0 + word.x1) / 2.0;
            let column = edges.iter().filter(|&&e| middle > e).count();
            cells[column].push(word.clone());
        }
        let out: Vec<String> = cells
            .into_iter()
            .map(|c| {
                if c.is_empty() {
                    String::new()
                } else {
                    line_text(&Line::new(c))
                }
            })
            .collect();
        match grid.last_mut() {
            // A wrapped cell: the label column is empty.
            Some(previous) if out[0].is_empty() && close => {
                for (cell, more) in previous.iter_mut().zip(out) {
                    if !more.is_empty() {
                        if !cell.is_empty() {
                            cell.push(' ');
                        }
                        cell.push_str(&more);
                    }
                }
            }
            _ => grid.push(out),
        }
    }
    // Gridlines of a chart enclose axis numbers, with no header.
    if grid
        .first()
        .is_some_and(|r| !r.iter().any(|c| c.chars().any(char::is_alphabetic)))
    {
        return None;
    }
    // Chart axes and gridlines leave the first column mostly empty.
    if grid.iter().filter(|r| !r[0].is_empty()).count() * 2 < grid.len() {
        return None;
    }
    // Two columns of running text between page rules look like a table too.
    let running = |column: usize| {
        let cells = grid.iter().filter(|r| !r[column].is_empty()).count();
        let long = grid
            .iter()
            .filter(|r| r[column].split_whitespace().count() >= 5)
            .count();
        long * 2 > cells
    };
    if columns == 2 && rows.len() >= 12 && running(0) && running(1) {
        return None;
    }
    let filled = grid.iter().flatten().filter(|c| !c.is_empty()).count();
    let word_count: usize = words.len();
    if grid.len() < 2 || filled * 2 < grid.len() * columns || word_count > 6 * filled {
        return None;
    }
    let cells: Vec<Vec<Cell>> = grid
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|text| Cell {
                    text,
                    columns: 1,
                    rows: 1,
                })
                .collect()
        })
        .collect();
    (!contents(&cells)).then(|| render(&cells))
}

/// Middles of the x ranges that no span covers, wider than `gap`.
fn column_gaps(sorted: &[(f32, f32)], gap: f32) -> Vec<f32> {
    let mut edges = Vec::new();
    let mut end = f32::MIN;
    for &(from, to) in sorted {
        if end > f32::MIN && from - end > gap {
            edges.push((from + end) / 2.0);
        }
        end = end.max(to);
    }
    edges
}

/// Column gaps that at most one line in six reaches across.
fn crossed_gaps(lines: &[&Line], gap: f32) -> Vec<f32> {
    let allowed = lines.len() / 6;
    let mut ends: Vec<(f32, i32)> = Vec::new();
    for line in lines {
        let mut spans: Vec<(f32, f32)> = line.words.iter().map(|w| (w.x0, w.x1)).collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Words of one cell cover the spaces between them.
        let mut merged: Vec<(f32, f32)> = Vec::new();
        for (from, to) in spans {
            match merged.last_mut() {
                Some(last) if from - last.1 <= gap => last.1 = last.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        for (from, to) in merged {
            ends.push((from, 1));
            ends.push((to, -1));
        }
    }
    ends.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
    let mut edges = Vec::new();
    let (mut covering, mut open, mut seen) = (0i32, None, false);
    for (at, step) in ends {
        covering += step;
        if covering as usize <= allowed {
            if seen {
                open = open.or(Some(at));
            }
        } else {
            seen = true;
            if let Some(from) = open.take()
                && at - from > gap
            {
                edges.push((from + at) / 2.0);
            }
        }
    }
    edges
}

/// A lone arabic or lower-case roman number, as contents pages end lines.
fn page_number(line: &Line) -> bool {
    let [word] = line.words.as_slice() else {
        return false;
    };
    word.text.len() <= 5
        && (word.text.chars().all(|c| c.is_ascii_digit())
            || word.text.chars().all(|c| "ivxl".contains(c)))
}

/// Column boundaries: x ranges that no segment of the rows covers.
fn column_edges(rows: &[Vec<Line>], gap: f32) -> Vec<f32> {
    let mut spans: Vec<(f32, f32)> = rows.iter().flatten().map(|l| (l.x0, l.x1)).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut edges = Vec::new();
    let mut end = f32::MIN;
    for (from, to) in spans {
        if edges.is_empty() {
            edges.push(from);
        } else if from - end > gap {
            edges.push((from + end) / 2.0);
        }
        end = end.max(to);
    }
    edges.push(end);
    let whole: Vec<Line> = rows
        .iter()
        .map(|r| Line::new(r.iter().flat_map(|l| l.words.clone()).collect()))
        .collect();
    let through = crossed_gaps(&whole.iter().collect::<Vec<_>>(), gap);
    // Only among figures: beside prose such a gap is just the next column.
    let words = whole.iter().map(|l| l.words.len()).sum::<usize>();
    let figures = whole
        .iter()
        .flat_map(|l| &l.words)
        .filter(|w| w.text.chars().any(|c| c.is_ascii_digit()))
        .count();
    if through.len() + 2 > edges.len() && figures * 4 >= words {
        let first = edges[0];
        edges = [vec![first], through, vec![end]].concat();
    }
    edges
}

/// The heights of charts: five or more evenly spaced rules of one width are
/// the gridlines behind a plot.
fn plots(horizontal: &[Segment]) -> Vec<(f32, f32)> {
    let mut rules: Vec<Segment> = horizontal
        .iter()
        .copied()
        .filter(|s| s.to - s.from >= 100.0)
        .collect();
    rules.sort_by(|a, b| a.from.total_cmp(&b.from).then(a.at.total_cmp(&b.at)));
    let mut out = Vec::new();
    for width in
        rules.chunk_by(|a, b| (b.from - a.from).abs() <= SNAP && (b.to - a.to).abs() <= SNAP)
    {
        let mut ys: Vec<f32> = width.iter().map(|s| s.at).collect();
        ys.sort_by(f32::total_cmp);
        if ys.len() < 5 {
            continue;
        }
        let step = ys[1] - ys[0];
        if step > SNAP && ys.windows(2).all(|w| (w[1] - w[0] - step).abs() <= 1.0) {
            out.push((ys[0], ys[ys.len() - 1]));
        }
    }
    out
}

/// Whether a line holds only the numbers of a chart.
fn on_plot(plots: &[(f32, f32)], line: &Line) -> bool {
    plots
        .iter()
        .any(|&(low, high)| line.y > low - line.size && line.y < high + line.size)
        && !line
            .words
            .iter()
            .any(|w| w.text.chars().any(char::is_alphabetic))
}

/// A caption or a source note stands between tables, not inside one.
fn ends_table(line: &Line) -> bool {
    let mut words = line.words.iter().map(|w| w.text.as_str());
    match words.next() {
        Some("Source:" | "Sources:") => true,
        Some("Table" | "Figure") => words.next().is_some_and(|number| {
            number.ends_with(['.', ':']) && number.starts_with(|c: char| c.is_ascii_digit())
        }),
        _ => false,
    }
}

/// Columns in which most lines break off mid-sentence and go on in lower
/// case on the next, over at least three such breaks.
fn flowing_columns(rows: &[Vec<Line>], edges: &[f32]) -> usize {
    let columns = edges.len() - 1;
    let mut last: Vec<Option<&Line>> = vec![None; columns];
    let mut breaks = vec![(0, 0); columns];
    for segment in rows.iter().flatten() {
        let middle = (segment.x0 + segment.x1) / 2.0;
        let column = edges[1..columns].iter().filter(|&&e| middle > e).count();
        if let Some(above) = last[column] {
            let open = above.words.len() >= 5
                && above
                    .words
                    .last()
                    .is_some_and(|w| !w.text.ends_with(['.', ':', ';', '!', '?', ')']));
            let goes_on = segment.words[0].text.starts_with(char::is_lowercase);
            breaks[column].0 += usize::from(open && goes_on);
            breaks[column].1 += 1;
        }
        last[column] = Some(segment);
    }
    breaks
        .iter()
        .filter(|&&(run_on, all)| run_on >= 3 && run_on * 2 >= all)
        .count()
}

/// Tables with no vertical rules: runs of lines split into aligned columns.
pub(super) fn aligned(
    all: Vec<Line>,
    starts: &[f32],
    rivers: &[River],
    rules: &[VectorRule],
    tables: &mut Vec<Table>,
) -> Vec<Line> {
    let (horizontal, _) = split_rules(rules);
    let plots = plots(&horizontal);
    // Lines of numbers on a chart are its labels: no table starts or runs on
    // through them.
    let split: Vec<Vec<Line>> = all
        .iter()
        .cloned()
        .map(|l| {
            let label = on_plot(&plots, &l);
            if label {
                vec![l]
            } else {
                segments(l, starts, rivers)
            }
        })
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < all.len() {
        if split[i].len() < 2 {
            out.push(all[i].clone());
            i += 1;
            continue;
        }
        // Extend over close lines; a single-segment line may be a wrapped cell.
        let mut end = i + 1;
        let mut last_multi = i + 1;
        while end < all.len() && all[end - 1].y - all[end].y <= 2.8 * all[end].size {
            if on_plot(&plots, &all[end]) || ends_table(&all[end]) {
                break;
            }
            if split[end].len() >= 2 {
                last_multi = end + 1;
            } else if end - last_multi >= 2 {
                break;
            }
            end += 1;
        }
        let end = last_multi;
        match table_of(&split[i..end], &horizontal) {
            Some(table) => tables.push(table),
            None => out.extend(all[i..end].iter().cloned()),
        }
        i = end;
    }
    out
}

fn table_of(rows: &[Vec<Line>], horizontal: &[Segment]) -> Option<Table> {
    let multi = rows.iter().filter(|r| r.len() >= 2).count();
    let size = rows[0][0].size;
    let top = rows[0][0].y + size;
    let bottom = rows[rows.len() - 1][0].y - 0.3 * size;
    let left = rows.iter().flatten().map(|l| l.x0).fold(f32::MAX, f32::min);
    let right = rows.iter().flatten().map(|l| l.x1).fold(f32::MIN, f32::max);
    let ruled = horizontal
        .iter()
        .filter(|s| s.at >= bottom - 2.0 * size && s.at <= top + 2.0 * size)
        .filter(|s| s.to.min(right) - s.from.max(left) >= 0.5 * (right - left))
        .count()
        >= 2;
    if multi < if ruled { 2 } else { 3 } {
        return None;
    }
    let full: Vec<Vec<Line>> = rows.iter().filter(|r| r.len() >= 2).cloned().collect();
    let edges = column_edges(&full, 0.8 * size);
    let columns = edges.len() - 1;
    if !(2..=12).contains(&columns) {
        return None;
    }
    // Two columns of running text look like a table; their cells are long.
    let cells = rows.iter().map(Vec::len).sum::<usize>();
    let words: usize = rows.iter().flatten().map(|l| l.words.len()).sum();
    let limit = if ruled { 10 } else { 5 };
    if words > limit * cells || !ruled && columns == 2 && words > 3 * cells {
        return None;
    }
    let mut long = vec![(0, 0); columns];
    for segment in rows.iter().flatten() {
        let middle = (segment.x0 + segment.x1) / 2.0;
        let column = edges[1..columns].iter().filter(|&&e| middle > e).count();
        long[column].0 += usize::from(segment.words.len() >= 4);
        long[column].1 += 1;
    }
    let prose = long.iter().filter(|(n, all)| *n * 2 > *all).count();
    if !ruled && prose >= 2 {
        return None;
    }
    // Sentences that run on from line to line in two columns are body text
    // beside or under a figure, whatever rules the figure draws nearby.
    if flowing_columns(rows, &edges) >= 2 {
        return None;
    }
    // Entries that are numbered down the left are a list or contents page.
    if !ruled && columns == 2 {
        let listed = rows
            .iter()
            .filter(|r| {
                r[0].words[0]
                    .text
                    .trim_end_matches('.')
                    .parse::<u32>()
                    .is_ok()
            })
            .count();
        let paged = rows
            .iter()
            .filter(|r| r.len() == 2 && r[0].words.len() > 1 && page_number(&r[1]))
            .count();
        // Page numbers that only rise also make a contents page.
        let pages: Vec<u32> = rows
            .iter()
            .filter(|r| r.len() == 2 && page_number(&r[1]))
            .filter_map(|r| r[1].words[0].text.parse().ok())
            .collect();
        let rising = rows.len() >= 4
            && rows.iter().all(|r| r.len() == 2 && page_number(&r[1]))
            && pages.windows(2).all(|w| w[0] <= w[1]);
        if listed * 2 > rows.len() && rows.iter().all(|r| r[0].words.len() > 1)
            || paged * 5 >= rows.len() * 4
            || rising
        {
            return None;
        }
    }
    // Where rows are padded apart, lines set solid belong to one cell.
    let gaps: Vec<f32> = rows.windows(2).map(|w| w[0][0].y - w[1][0].y).collect();
    let solid = gaps.iter().copied().fold(f32::MAX, f32::min);
    let padded = solid <= 1.3 * size && gaps.iter().any(|&g| g > 1.45 * solid);
    let mut grid: Vec<Vec<String>> = Vec::new();
    let mut previous_y = f32::MAX;
    for row in rows {
        let close = previous_y - row[0].y <= 1.5 * size;
        let wrapped = padded
            && previous_y - row[0].y <= 1.15 * solid
            && !row.iter().any(|segment| {
                segment
                    .words
                    .iter()
                    .any(|w| w.text.chars().any(|c| c.is_ascii_digit()))
            });
        previous_y = row[0].y;
        let mut out = vec![String::new(); columns];
        for segment in row {
            let middle = (segment.x0 + segment.x1) / 2.0;
            let column = edges[1..columns].iter().filter(|&&e| middle > e).count();
            let text = line_text(segment);
            if !out[column].is_empty() {
                out[column].push(' ');
            }
            out[column].push_str(&text);
        }
        match grid.last_mut() {
            // A wrapped cell: the label column is empty.
            Some(previous) if wrapped || out[0].is_empty() && close => {
                for (cell, more) in previous.iter_mut().zip(out) {
                    if !more.is_empty() {
                        if !cell.is_empty() {
                            cell.push(' ');
                        }
                        cell.push_str(&more);
                    }
                }
            }
            _ => grid.push(out),
        }
    }
    let filled = grid.iter().flatten().filter(|c| !c.is_empty()).count();
    if grid.len() < 2 || filled * 2 < grid.len() * columns {
        return None;
    }
    let cells: Vec<Vec<Cell>> = grid
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|text| Cell {
                    text,
                    columns: 1,
                    rows: 1,
                })
                .collect()
        })
        .collect();
    if contents(&cells) {
        return None;
    }
    Some(Table {
        x0: edges[0],
        x1: edges[columns],
        top: rows[0][0].y,
        bottom,
        markdown: render(&cells),
    })
}
