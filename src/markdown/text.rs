//! Paragraphs and headings from ordered lines.

use super::layout::{Column, Item, Line, Word};
use crate::reading_text::{is_cjk, is_rtl_line, visual_to_logical};

/// The most common font size, weighted by the number of characters.
pub(super) fn body_size(words: &[Word]) -> f32 {
    let mut sizes = std::collections::BTreeMap::new();
    for word in words {
        *sizes.entry((word.size * 2.0).round() as i32).or_insert(0) += word.text.chars().count();
    }
    sizes
        .into_iter()
        .max_by_key(|&(_, count)| count)
        .map_or(10.0, |(size, _)| size as f32 / 2.0)
}

/// Joins words with spaces, except between CJK characters.
pub(super) fn join<'a>(words: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for word in words {
        append(&mut out, word);
    }
    out
}

fn append(out: &mut String, next: &str) {
    let (Some(last), Some(first)) = (out.chars().next_back(), next.chars().next()) else {
        out.push_str(next);
        return;
    };
    // A word broken at the end of a line.
    let hyphenated = last == '-'
        && first.is_lowercase()
        && out.chars().rev().nth(1).is_some_and(char::is_alphabetic);
    if hyphenated {
        out.pop();
    } else if !(is_cjk(last) && is_cjk(first)) {
        out.push(' ');
    }
    out.push_str(next);
}

pub(super) fn line_text(line: &Line) -> String {
    let mut out = String::new();
    let mut end = f32::MAX;
    for word in &line.words {
        // Words split only by a font change are not separated by a space; a
        // space character separates them however narrow it is set.
        let tight = if word.spaced { 0.05 } else { 0.15 };
        if word.x0 - end < tight * word.size {
            out.push_str(&word.text);
        } else {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&word.text);
        }
        end = word.x1;
    }
    if is_rtl_line(&out) {
        visual_to_logical(&out)
    } else {
        out
    }
}

struct Paragraph {
    lines: Vec<Line>,
    /// Right edge of the column it came from.
    right: f32,
}

/// Whether most blocks of a page are entries ending in their page number, as
/// on a contents page.
fn contents_page(blocks: &[String]) -> bool {
    let entry = |block: &&String| {
        block.rsplit_once(' ').is_some_and(|(_, last)| {
            let page = last.trim_start_matches('.');
            (1..=4).contains(&page.len())
                && (page.chars().all(|c| c.is_ascii_digit())
                    || page.chars().all(|c| "ivx".contains(c)))
        })
    };
    let entries = blocks.iter().filter(entry).count();
    entries >= 8 && entries * 2 > blocks.len()
}

/// Markdown blocks of the ordered columns.
pub(super) fn blocks(columns: Vec<Column>, body: f32, margin: f32) -> Vec<String> {
    let mut out = Vec::new();
    for column in columns {
        let right = column
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text(l) => Some(l.x1),
                Item::Table(_) => None,
            })
            .fold(f32::MIN, f32::max);
        let pitch = line_pitch(&column.items);
        let mut paragraph: Option<Paragraph> = None;
        // Segments on one baseline are one line again outside tables.
        for item in merge_baselines(column.items) {
            match item {
                Item::Table(table) => {
                    out.extend(paragraph.take().map(|p| render(p, body, margin)));
                    out.push(table.markdown);
                }
                Item::Text(line) => match &mut paragraph {
                    Some(p) if continues(p, &line, pitch, body) => p.lines.push(line),
                    _ => {
                        out.extend(paragraph.take().map(|p| render(p, body, margin)));
                        paragraph = Some(Paragraph {
                            lines: vec![line],
                            right,
                        });
                    }
                },
            }
        }
        out.extend(paragraph.map(|p| render(p, body, margin)));
    }
    out.retain(|b| !b.is_empty());
    // Only the title of a contents page heads anything: its parts are entries.
    if contents_page(&out) {
        for block in out.iter_mut().filter(|b| b.starts_with('#')).skip(1) {
            *block = block.trim_start_matches('#').trim_start().to_string();
        }
    }
    for i in (1..out.len()).rev() {
        let number = out[i - 1].trim_start_matches('#').trim();
        let lone = number.len() <= 2 && number.chars().all(|c| c.is_ascii_digit());
        if lone && let Some(title) = out[i].strip_prefix('#') {
            let title = title.trim_start_matches('#').trim_start();
            let level = out[i].len() - out[i].trim_start_matches('#').len();
            out[i - 1] = format!("{} {number} {title}", "#".repeat(level));
            out.remove(i);
        }
    }
    out
}

fn merge_baselines(items: Vec<Item>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for item in items {
        if let (Some(Item::Text(last)), Item::Text(line)) = (out.last_mut(), &item)
            && (last.y - line.y).abs() <= 0.3 * last.size.max(line.size)
            && line.x0 >= last.x1
        {
            let mut words = std::mem::take(&mut last.words);
            words.extend(line.words.iter().cloned());
            *last = Line::new(words);
            continue;
        }
        out.push(item);
    }
    out
}

/// Typical distance between baselines of neighbouring lines.
fn line_pitch(items: &[Item]) -> f32 {
    let mut gaps: Vec<f32> = items
        .windows(2)
        .filter_map(|w| match (&w[0], &w[1]) {
            (Item::Text(a), Item::Text(b)) => Some((a.y - b.y) / a.size.max(b.size)),
            _ => None,
        })
        .filter(|g| (0.7..3.0).contains(g))
        .collect();
    gaps.sort_by(f32::total_cmp);
    gaps.get(gaps.len() / 3).copied().unwrap_or(1.2)
}

fn starts_item(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some('•' | '◦' | '▪' | '‣' | '·' | '●' | '○' | '■') => true,
        Some('-' | '–' | '*') => chars.next() == Some(' '),
        _ => false,
    }
}

fn continues(p: &Paragraph, line: &Line, pitch: f32, body: f32) -> bool {
    let Some(last) = p.lines.last() else {
        return false;
    };
    let size = last.size.max(line.size);
    let gap = (last.y - line.y) / size;
    if gap <= 0.0 || gap > pitch * 1.3 + 0.1 || (last.size - line.size).abs() > 0.08 * size {
        return false;
    }
    // A page number set far to the right ends a contents entry.
    if let [.., before, number] = last.words.as_slice()
        && number.x0 - before.x1 > 2.0 * size
        && number.text.chars().all(|c| c.is_ascii_digit())
    {
        return false;
    }
    // Wrapped headings are centred or aligned; body lines follow the margin.
    let large = size > body * 1.1;
    if last.bold() != line.bold() || starts_item(&line_text(line)) {
        return false;
    }
    if large {
        return true;
    }
    let ended = line_text(last)
        .trim_end()
        .ends_with(['.', '!', '?', ':', '。', '！', '？']);
    let short = last.x1 < p.right - 2.5 * size;
    let indented = line.x0 > last.x0 + 0.9 * size && p.lines.len() > 1;
    !(ended && (short || indented))
}

/// `1`, `2.3`, `A.1` or `IV.` before a capitalised title.
fn numbered(text: &str) -> bool {
    let Some((head, rest)) = text.split_once(' ') else {
        return false;
    };
    let head = head.trim_end_matches('.');
    let number = !head.is_empty()
        && head.len() <= 8
        && head.split('.').all(|part| {
            !part.is_empty()
                && (part.len() <= 2 && part.chars().all(|c| c.is_ascii_digit())
                    || part.chars().all(|c| "IVX".contains(c)))
        });
    number && rest.trim_start().starts_with(|c: char| c.is_uppercase())
}

/// "Figure 3: ..." and "Table 2. ..." are captions.
fn caption(text: &str) -> bool {
    ["Figure", "Fig.", "Table"].iter().any(|word| {
        text.strip_prefix(word)
            .is_some_and(|rest| rest.starts_with([':', ' ']))
    })
}

/// `margin` is the height above which a numbered line is a running head.
fn render(p: Paragraph, body: f32, margin: f32) -> String {
    let mut text = String::new();
    for line in &p.lines {
        append(&mut text, &line_text(line));
    }
    let size = p.lines.iter().map(|l| l.size).fold(0.0, f32::max);
    let ratio = size / body;
    let short = p.lines.len() <= 3 && text.chars().count() <= 150;
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let open = !text.ends_with(['.', ',', ';']);
    let bold = p.lines.iter().all(Line::bold);
    let number =
        |w: Option<&str>| w.is_some_and(|w| w.chars().all(|c| c.is_ascii_digit()) && w.len() <= 4);
    // A course or report code, such as `BIO181`.
    let code = text.rsplit(' ').next().is_some_and(|w| {
        w.starts_with(|c: char| c.is_ascii_uppercase()) && w.ends_with(|c: char| c.is_ascii_digit())
    });
    let running = p.lines.iter().all(|l| l.y > margin)
        && (number(text.split(' ').next()) || number(text.rsplit(' ').next()) || code);
    // The label of a contents page is often set like body text, and its
    // wording would otherwise pass for a table caption.
    let contents = ["contents", "table of contents"].contains(&text.trim().to_lowercase().as_str());
    let heading = contents
        || short
            && !running
            && letters >= 2
            && letters * 2 > text.chars().filter(|c| !c.is_whitespace()).count()
            && !starts_item(&text)
            && !caption(&text)
            && text.matches([',', '∗', '†']).count() < 3
            && (ratio >= 1.15
                || open && bold && p.lines.len() <= 2 && ratio > 0.95
                || open
                    && p.lines.len() == 1
                    && ratio > 0.95
                    && numbered(&text)
                    && !text.ends_with(|c: char| c.is_ascii_digit())
                    && letters < 60);
    if !heading {
        return text;
    }
    let level = if ratio >= 1.8 {
        1
    } else if ratio >= 1.5 {
        2
    } else if ratio >= 1.3 {
        3
    } else {
        4
    };
    format!("{} {text}", "#".repeat(level))
}
