//! Lines, column segments and reading order.

use super::table::Table;

#[derive(Debug, Clone)]
pub(super) struct Word {
    pub text: String,
    pub x0: f32,
    pub x1: f32,
    /// Baseline.
    pub y: f32,
    pub size: f32,
    pub bold: bool,
    pub rotation: f32,
    /// The page puts a space character before it.
    pub spaced: bool,
}

#[derive(Debug, Clone)]
pub(super) struct Line {
    pub words: Vec<Word>,
    pub x0: f32,
    pub x1: f32,
    pub y: f32,
    pub size: f32,
}

impl Line {
    pub fn new(mut words: Vec<Word>) -> Self {
        words.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let x0 = words.iter().map(|w| w.x0).fold(f32::MAX, f32::min);
        let x1 = words.iter().map(|w| w.x1).fold(f32::MIN, f32::max);
        // The longest word speaks for the line, not a superscript.
        let main = words
            .iter()
            .max_by(|a, b| (a.x1 - a.x0).total_cmp(&(b.x1 - b.x0)));
        let (y, size) = main.map_or((0.0, 1.0), |w| (w.y, w.size));
        Self {
            words,
            x0,
            x1,
            y,
            size,
        }
    }

    pub fn bold(&self) -> bool {
        self.words.iter().all(|w| w.bold)
    }
}

/// Groups words that share a baseline, top line first.
pub(super) fn lines(mut words: Vec<Word>) -> Vec<Line> {
    let caps = take_drop_caps(&mut words);
    words.sort_by(|a, b| b.y.total_cmp(&a.y));
    let mut groups: Vec<(f32, f32, Vec<Word>)> = Vec::new();
    for word in words {
        match groups.last_mut() {
            // A far larger size does not widen the reach over small lines.
            Some((y, size, group))
                if *y - word.y <= 0.45 * size.max(word.size).min(1.8 * size.min(word.size)) =>
            {
                if word.size > *size {
                    (*y, *size) = (word.y, word.size);
                }
                group.push(word);
            }
            _ => groups.push((word.y, word.size, vec![word])),
        }
    }
    let mut lines: Vec<Line> = groups.into_iter().map(|g| Line::new(g.2)).collect();
    for cap in caps {
        put_drop_cap(&mut lines, cap);
    }
    lines
}

/// A drop cap is one letter far larger than the text around it. It would pull
/// the lines beside it into one, so it joins its line after they are formed.
fn take_drop_caps(words: &mut Vec<Word>) -> Vec<Word> {
    let mut sizes: Vec<f32> = words.iter().map(|w| w.size).collect();
    sizes.sort_by(f32::total_cmp);
    let Some(&usual) = sizes.get(sizes.len() / 2) else {
        return Vec::new();
    };
    let is_cap = |w: &Word| {
        let mut chars = w.text.chars();
        w.size > 2.5 * usual
            && chars.next().is_some_and(char::is_uppercase)
            && chars.next().is_none()
    };
    // Text of the usual size runs beside it on at least two lines.
    let spans_lines = |cap: &Word| {
        let mut beside = words
            .iter()
            .filter(|w| w.size < 1.2 * usual && is_beside(cap, w.x0, w.y));
        beside
            .next()
            .is_some_and(|first| beside.any(|w| (w.y - first.y).abs() > 0.5 * usual))
            // Text printed over the letter marks it as a decoration.
            && !words.iter().any(|w| {
                w.size < 1.2 * usual
                    && w.x0 < cap.x1 - 0.1 * cap.size
                    && w.x1 > cap.x0 + 0.1 * cap.size
                    && w.y > cap.y
                    && w.y < cap.y + 0.6 * cap.size
            })
    };
    let caps: Vec<Word> = words
        .iter()
        .filter(|w| is_cap(w) && spans_lines(w))
        .cloned()
        .collect();
    words.retain(|w| !caps.iter().any(|c| c.x0 == w.x0 && c.y == w.y));
    caps
}

/// Whether text starting at `(x0, y)` runs beside the drop cap.
fn is_beside(cap: &Word, x0: f32, y: f32) -> bool {
    y > cap.y - 0.2 * cap.size
        && y < cap.y + 0.9 * cap.size
        && x0 > cap.x0
        && x0 - cap.x1 < 0.5 * cap.size
}

/// Puts a drop cap before the first word of the topmost line beside it.
fn put_drop_cap(lines: &mut [Line], cap: Word) {
    let found = lines.iter_mut().find_map(|line| {
        let at = line.words.iter().position(|w| is_beside(&cap, w.x0, w.y))?;
        Some((line, at))
    });
    // `take_drop_caps` saw words beside the letter, so a line holds one.
    if let Some((line, at)) = found {
        let word = &mut line.words[at];
        word.text.insert_str(0, &cap.text);
        word.x0 = cap.x0;
        line.x0 = line.x0.min(cap.x0);
    }
}

/// Where a second column of text starts: many lines resume at one x after a
/// gap, even one narrower than a column break would otherwise need.
pub(super) fn column_starts(lines: &[Line]) -> Vec<f32> {
    let mut starts: Vec<f32> = lines
        .iter()
        .flat_map(|l| l.words.windows(2))
        .filter(|w| w[1].x0 - w[0].x1 > 0.8 * w[1].size)
        .map(|w| w[1].x0)
        .collect();
    // Lines that begin there count too: column baselines need not align.
    let margins: Vec<f32> = lines.iter().map(|l| l.x0).collect();
    let mut margins = margins;
    margins.sort_by(f32::total_cmp);
    starts.sort_by(f32::total_cmp);
    let mut out = Vec::new();
    for group in starts.chunk_by(|a, b| b - a <= 0.5) {
        let x = group[0];
        let aligned =
            margins.partition_point(|&m| m <= x + 1.5) - margins.partition_point(|&m| m < x - 1.5);
        if group.len() >= 3 && group.len() + aligned >= 8 {
            out.push(x);
        }
    }
    out
}

/// A blank strip that runs down between two columns of running text.
pub(super) struct River {
    x: f32,
    low: f32,
    high: f32,
}

/// Gutters too narrow to tell from a word space on any one line: blank strips
/// with several words to a side on many lines in a row.
pub(super) fn rivers(lines: &[Line]) -> Vec<River> {
    let mut out: Vec<River> = Vec::new();
    // Quadratic in the worst case; no real page has this many lines.
    if lines.len() > 2000 {
        return out;
    }
    for (i, first) in lines.iter().enumerate() {
        for pair in first.words.windows(2) {
            let (mut from, mut to) = (pair[0].x1, pair[1].x0);
            let least = 0.5 * first.size;
            if to - from < least || out.iter().any(|r| r.covers(from, to, first.y)) {
                continue;
            }
            let (mut full, mut low) = (0, first.y);
            for line in &lines[i..] {
                if low - line.y > 3.0 * line.size {
                    break;
                }
                // Narrow the strip to what this line leaves blank of it.
                let mut free = (from, from);
                let mut at = from;
                for word in line.words.iter().filter(|w| w.x1 > from && w.x0 < to) {
                    if word.x0 - at > free.1 - free.0 {
                        free = (at, word.x0);
                    }
                    at = at.max(word.x1);
                }
                if to - at > free.1 - free.0 {
                    free = (at, to);
                }
                if free.1 - free.0 < 0.8 * least {
                    break;
                }
                (from, to) = free;
                low = line.y;
                let left = line.words.iter().filter(|w| w.x1 <= from + 0.1).count();
                full += usize::from(left >= 3 && line.words.len() - left >= 3);
            }
            if full >= 8 {
                out.push(River {
                    x: (from + to) / 2.0,
                    low,
                    high: first.y,
                });
            }
        }
    }
    out
}

impl River {
    fn covers(&self, from: f32, to: f32, y: f32) -> bool {
        self.x > from && self.x < to && y <= self.high && y >= self.low
    }
}

/// Splits a line where the gap is too wide to be a word space.
pub(super) fn segments(line: Line, starts: &[f32], rivers: &[River]) -> Vec<Line> {
    let mut out = Vec::new();
    let mut current: Vec<Word> = Vec::new();
    let mut end = 0.0_f32;
    for word in line.words {
        let gap = word.x0 - end;
        let breaks = gap > 1.3 * word.size
            || gap > 0.8 * word.size && starts.iter().any(|s| (word.x0 - s).abs() <= 1.0)
            || rivers.iter().any(|r| r.covers(end, word.x0, line.y));
        // The indent after a list marker is not a column gap.
        let marker = current.len() == 1
            && matches!(
                current[0].text.as_str(),
                "•" | "◦" | "▪" | "‣" | "●" | "○" | "■"
            )
            && gap < 3.0 * word.size;
        if !current.is_empty() && breaks && !marker {
            out.push(Line::new(std::mem::take(&mut current)));
        }
        end = word.x1;
        current.push(word);
    }
    if !current.is_empty() {
        out.push(Line::new(current));
    }
    out
}

pub(super) enum Item {
    Text(Line),
    Table(Table),
}

impl Item {
    fn x0(&self) -> f32 {
        match self {
            Item::Text(l) => l.x0,
            Item::Table(t) => t.x0,
        }
    }

    fn x1(&self) -> f32 {
        match self {
            Item::Text(l) => l.x1,
            Item::Table(t) => t.x1,
        }
    }

    fn top(&self) -> f32 {
        match self {
            Item::Text(l) => l.y,
            Item::Table(t) => t.top,
        }
    }

    fn bottom(&self) -> f32 {
        match self {
            Item::Text(l) => l.y,
            Item::Table(t) => t.bottom,
        }
    }
}

/// Items of one column, in reading order.
pub(super) struct Column {
    pub items: Vec<Item>,
}

/// Recursive column split: find a gutter that few items cross, read what is
/// above each crossing item left column first, then the crossing item.
pub(super) fn reading_order(items: Vec<Item>, body: f32) -> Vec<Column> {
    let mut out = Vec::new();
    split(items, body, 0, &mut out);
    out
}

fn split(mut items: Vec<Item>, body: f32, depth: u8, out: &mut Vec<Column>) {
    items.sort_by(|a, b| {
        b.top()
            .total_cmp(&a.top())
            .then_with(|| a.x0().total_cmp(&b.x0()))
    });
    let Some(x) = (depth < 4).then(|| gutter(&items, body)).flatten() else {
        // A wide block above or below two columns hides their gutter.
        if let Some(at) = (depth < 4).then(|| band(&items, body)).flatten() {
            let below = items.split_off(at);
            split(items, body, depth + 1, out);
            split(below, body, depth + 1, out);
        } else if !items.is_empty() {
            out.push(Column { items });
        }
        return;
    };
    let (mut left, mut right) = (Vec::new(), Vec::new());
    // Whether the last column is a crossing item that nothing has followed.
    let mut run = false;
    for item in items {
        if item.x1() <= x {
            left.push(item);
        } else if item.x0() >= x {
            right.push(item);
        } else {
            // Crossing item: flush the columns above it, then emit it.
            let top = item.top();
            let above = |v: &mut Vec<Item>| {
                let (a, b): (Vec<_>, Vec<_>) =
                    std::mem::take(v).into_iter().partition(|i| i.top() > top);
                *v = b;
                a
            };
            let (l, r) = (above(&mut left), above(&mut right));
            let follows = run && l.is_empty() && r.is_empty();
            split(l, body, depth + 1, out);
            split(r, body, depth + 1, out);
            // Lines that cross together, like a wide caption, stay one column
            // so that they can form one paragraph.
            match out.last_mut() {
                Some(column) if follows => column.items.push(item),
                _ => out.push(Column { items: vec![item] }),
            }
            run = true;
        }
    }
    split(left, body, depth + 1, out);
    split(right, body, depth + 1, out);
}

/// Where to cut items, sorted from the top, at a blank band that leaves a
/// part with a gutter.
fn band(items: &[Item], body: f32) -> Option<usize> {
    let mut low = f32::MAX;
    let mut bands: Vec<(f32, usize)> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let gap = low - item.top();
        if i > 0 && gap > 2.0 * body {
            bands.push((gap, i));
        }
        low = low.min(item.bottom());
    }
    bands.sort_by(|a, b| b.0.total_cmp(&a.0));
    bands
        .into_iter()
        .take(4)
        .map(|(_, at)| at)
        .find(|&at| gutter(&items[..at], body).is_some() || gutter(&items[at..], body).is_some())
}

/// The x of a column gutter, if the items form two columns of running text.
fn gutter(items: &[Item], body: f32) -> Option<f32> {
    // Quadratic below; no real page has this many line segments.
    if !(6..=3000).contains(&items.len()) {
        return None;
    }
    let lo = items.iter().map(Item::x0).fold(f32::MAX, f32::min);
    let hi = items.iter().map(Item::x1).fold(f32::MIN, f32::max);
    let mut best: Option<(usize, f32, f32)> = None;
    for edge in items.iter().map(Item::x1) {
        let x = edge + 0.1;
        if x < lo + 0.25 * (hi - lo) || x > lo + 0.75 * (hi - lo) {
            continue;
        }
        let mut crossing = 0;
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for item in items {
            if item.x1() <= x {
                left.push(item);
            } else if item.x0() >= x {
                right.push(item);
            } else {
                crossing += 1;
            }
        }
        if left.len() < 3 || right.len() < 3 || crossing * 5 > items.len() * 2 {
            continue;
        }
        let width = right.iter().map(|i| i.x0()).fold(f32::MAX, f32::min) - edge;
        if width < 0.5 * body {
            continue;
        }
        let span = |v: &[&Item]| {
            let top = v.iter().map(|i| i.top()).fold(f32::MIN, f32::max);
            let bottom = v.iter().map(|i| i.bottom()).fold(f32::MAX, f32::min);
            (bottom, top)
        };
        let (a, b) = (span(&left), span(&right));
        if a.1.min(b.1) - a.0.max(b.0) < 3.0 * body {
            continue;
        }
        // Labels and numbers beside text are not a second column.
        // A narrow box of notes beside the text has few words to a line, but
        // many lines.
        let prose = |v: &[&Item]| {
            let long = |least: usize| {
                v.iter()
                    .filter(|i| {
                        matches!(i, Item::Table(_))
                            || matches!(i, Item::Text(l) if l.words.len() >= least
                                && l.words.iter().any(|w| w.text.chars().all(char::is_alphabetic)))
                    })
                    .count()
            };
            long(4) >= 3 || long(2) >= 10
        };
        if !prose(&left) || !prose(&right) {
            continue;
        }
        if best.is_none_or(|(c, w, _)| crossing < c || (crossing == c && width > w)) {
            best = Some((crossing, width, x));
        }
    }
    best.map(|b| b.2)
}
