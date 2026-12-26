//! Markdown from page layout: words, lines, reading order, tables, headings.

mod layout;
mod table;
mod text;

use crate::{Document, Error, Result, TextChar};
use layout::{Item, Word};

pub(crate) fn page_markdown(doc: &Document, page: u32) -> Result<String> {
    let page_id = doc
        .inner
        .get_pages()
        .get(&page)
        .copied()
        .ok_or(Error::PageNotFound(page))?;
    let (upright, rotated) = words(doc, page)?;
    let body = text::body_size(&upright);
    let rules = crate::extract::page_rules(&doc.inner, page_id);
    let (mut tables, rest) = table::ruled(upright, &rules);
    let rest = table::booktabs(rest, &rules, &mut tables);
    let lines = layout::lines(rest);
    let starts = layout::column_starts(&lines);
    let rivers = layout::rivers(&lines);
    let lines = table::aligned(lines, &starts, &rivers, &rules, &mut tables);
    let mut items: Vec<Item> = lines
        .into_iter()
        .flat_map(|line| layout::segments(line, &starts, &rivers))
        .map(Item::Text)
        .collect();
    items.extend(tables.into_iter().map(Item::Table));
    let ordered = layout::reading_order(items, body);
    let margin = doc.page_size(page)?.1 * 0.9;
    let mut blocks = text::blocks(ordered, body, margin);
    // Sideways text (margin stamps, rotated captions) follows the page text.
    for line in layout::lines(rotated) {
        blocks.push(text::join(line.words.iter().map(|w| w.text.as_str())));
    }
    Ok(blocks.join("\n\n"))
}

/// Bold faces whose names do not say so: URW "Medi", Computer Modern "BX".
fn heavy(name: &str) -> bool {
    name.contains("Medi") && !name.contains("Medium")
        || name.contains("CMBX")
        || name.ends_with("-B")
        || name.ends_with("Bd")
}

/// The visible words of a page: upright ones, and sideways ones turned
/// upright in their own frame.
fn words(doc: &Document, page: u32) -> Result<(Vec<Word>, Vec<Word>)> {
    let chars = doc.extract_text_chars(page)?;
    let bold: Vec<bool> = doc
        .extract_text_runs(page)?
        .iter()
        .map(|f| f.is_bold || heavy(&f.base_font))
        .collect();
    let (width, height) = doc.page_size(page)?;
    let mut seen = std::collections::HashSet::new();
    let mut upright = Vec::new();
    let mut rotated = Vec::new();
    let mut word: Option<Word> = None;
    let mut spaced = false;
    let mut push = |word: &mut Option<Word>| {
        if let Some(w) = word.take() {
            if w.rotation == 0.0 {
                upright.push(w);
            } else {
                rotated.push(w);
            }
        }
    };
    // Recognised text lies unseen under the picture of a scanned page: it is
    // the page's text where little else is drawn.
    let count = |hidden: bool| {
        chars
            .iter()
            .filter(|c| c.invisible == hidden && !c.text.trim().is_empty())
            .count()
    };
    let scanned = count(true) > 2 * count(false);
    // Some producers make the space between words with character spacing
    // (`Tc`) on the last letter instead. Text tracked apart letter by letter
    // is told by the run of letters that all carry it.
    let glyph = |c: &TextChar| {
        let [ax, ay, bx, by, ..] = c.quad;
        (bx - ax).hypot(by - ay)
    };
    let spaced_out =
        |c: &TextChar, em: f32| !c.vertical && c.advance - glyph(c) > em * c.font_size.abs();
    let mut ends: Vec<f32> = chars.iter().map(|c| c.advance).collect();
    let letters: Vec<usize> = (0..chars.len())
        .filter(|&i| !chars[i].text.trim().is_empty())
        .collect();
    for run in letters.chunk_by(|&a, &b| spaced_out(&chars[a], 0.08) && spaced_out(&chars[b], 0.08))
    {
        if run.len() < 3 {
            for &i in run.iter().filter(|&&i| spaced_out(&chars[i], 0.15)) {
                ends[i] = glyph(&chars[i]);
            }
        }
    }
    for (c, &advance) in chars.iter().zip(&ends) {
        let hidden = c.invisible && !scanned;
        if hidden
            || c.text
                .chars()
                .all(|ch| ch.is_whitespace() || ch.is_control())
        {
            push(&mut word);
            spaced |= !hidden && c.text.contains(' ');
            continue;
        }
        let [x, y] = c.origin;
        let size = c.font_size.abs().max(1.0);
        if x < -size || x > width + size || y < -size || y > height + size {
            continue;
        }
        // Fake bold draws the same glyph twice in one place.
        let step = (size * 0.1).max(0.5);
        if !seen.insert((
            c.text.clone(),
            (x / step).round() as i64,
            (y / step).round() as i64,
        )) {
            continue;
        }
        let rotation = (c.rotation_degrees / 90.0).round().rem_euclid(4.0) * 90.0;
        let (sin, cos) = rotation.to_radians().sin_cos();
        let along = x * cos + y * sin;
        let across = -x * sin + y * cos;
        let joins = word.as_ref().is_some_and(|w| {
            let gap = along - w.x1;
            w.rotation == rotation
                && (w.y - across).abs() < 0.3 * size
                && gap < 0.15 * size
                && gap > -0.6 * size
        });
        if !joins {
            push(&mut word);
        }
        if word.is_some() {
            spaced = false;
        }
        match &mut word {
            Some(w) => {
                w.text.push_str(&c.text);
                w.x1 = w.x1.max(along + advance);
                w.size = w.size.max(size);
            }
            None => {
                word = Some(Word {
                    text: c.text.clone(),
                    x0: along,
                    x1: along + advance,
                    y: across,
                    size,
                    bold: bold.get(c.fragment).copied().unwrap_or(false),
                    rotation,
                    spaced: std::mem::take(&mut spaced),
                });
            }
        }
    }
    push(&mut word);
    Ok((upright, rotated))
}
