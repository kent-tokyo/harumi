//! Plain text in reading order: lines, word spaces, vertical columns and
//! right-to-left scripts.
//!
//! [`Document::extract_text`] concatenates fragments exactly as the content
//! stream emits them. This module groups the same fragments into lines,
//! inserts a space where the gap between two fragments is a word gap, starts a
//! new line for each baseline (or vertical column), and turns the visual
//! order of Arabic and Hebrew lines into logical order.

use crate::{Document, Result, TextFragment};

/// Gap (in em) above which two Latin fragments on one line are separate words.
const WORD_GAP_EM: f32 = 0.15;
/// Gap (in em) between two CJK characters that counts as a space. CJK text has
/// no word spaces, and justified lines spread characters apart.
const CJK_GAP_EM: f32 = 1.0;
/// Baselines closer than this (in em of the larger font) are one line, so a
/// raised superscript stays on its line.
const SAME_LINE_EM: f32 = 0.5;
/// Consecutive lines closer than this (in em) and overlapping along the
/// baseline belong to one block, whose lines are read top to bottom.
const BLOCK_GAP_EM: f32 = 3.0;

impl Document {
    /// Extracts the text of a page as lines in reading order.
    ///
    /// Returns what a viewer shows: text drawn by annotation appearances (form
    /// field values, free text) is included, text outside the visible page is
    /// dropped, and text drawn twice in one place (fake bold) appears once.
    /// Unlike [`extract_text`](Document::extract_text), which concatenates
    /// text runs as the content stream emits them, this method:
    ///
    /// - starts a new line (`\n`) for each baseline, or for each column of
    ///   vertical (top-to-bottom) text, so columns read right to left;
    /// - inserts a space between fragments on the same line whose gap is a
    ///   word gap (0.15 em for Latin text, 1 em between CJK characters), unless
    ///   one side already has whitespace;
    /// - returns lines in right-to-left scripts (Arabic, Hebrew) in logical
    ///   order, keeping embedded left-to-right runs such as numbers readable.
    ///
    /// Blocks (runs of nearby lines that overlap horizontally) keep the order
    /// in which the content stream reaches them, which for most producers is
    /// the reading order of columns; lines inside a block are read top to
    /// bottom (right to left for vertical columns).
    ///
    /// # Errors
    /// Returns an error if the page cannot be read.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// let doc = Document::from_file("example.pdf")?;
    /// for line in doc.extract_text_ordered(1)?.lines() {
    ///     println!("{line}");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn extract_text_ordered(&self, page: u32) -> Result<String> {
        let page_id =
            crate::extract::find_page(&self.inner, page).ok_or(crate::Error::PageNotFound(page))?;
        Ok(order_fragments(
            &crate::extract::extract_visible_text_from_page(&self.inner, page_id)?,
        ))
    }
}

struct Piece<'a> {
    text: &'a str,
    start: f32,
    end: f32,
    size: f32,
}

struct Line<'a> {
    rotation: f32,
    across: f32,
    size: f32,
    pieces: Vec<Piece<'a>>,
}

/// Project the box onto the reading axis. When text runs down the page
/// the top edge is the start, even though the box origin is at its bottom.
fn frame(f: &TextFragment) -> (f32, f32, f32) {
    let (sin, cos) = f.rotation_degrees.to_radians().sin_cos();
    let dx = f.width.max(0.0) * cos;
    let dy = f.height.max(0.0) * sin;
    let along = f.x * cos + f.y * sin;
    let across = -f.x * sin + f.y * cos;
    (
        along + dx.min(0.0) + dy.min(0.0),
        across,
        dx.abs() + dy.abs(),
    )
}

fn angle_eq(a: f32, b: f32) -> bool {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d) < 1.0
}

pub(crate) fn order_fragments(frags: &[TextFragment]) -> String {
    let mut lines: Vec<Line<'_>> = Vec::new();
    for f in frags {
        if f.text.is_empty() {
            continue;
        }
        let (along, across, extent) = frame(f);
        let size = if f.font_size > 0.0 { f.font_size } else { 1.0 };
        let piece = Piece {
            text: &f.text,
            start: along,
            end: along + extent,
            size,
        };
        // Usually the fragment continues the latest line; look a few lines
        // back too so a superscript or a footnote marker rejoins its line.
        let hit = lines.iter_mut().rev().take(4).find(|l| {
            angle_eq(l.rotation, f.rotation_degrees)
                && (l.across - across).abs() <= SAME_LINE_EM * l.size.max(size)
        });
        match hit {
            Some(line) => line.pieces.push(piece),
            None => lines.push(Line {
                rotation: f.rotation_degrees,
                across,
                size,
                pieces: vec![piece],
            }),
        }
    }
    sort_lines_in_blocks(&mut lines);
    let mut out = String::new();
    for line in &mut lines {
        let text = line_text(&mut line.pieces);
        if text.trim().is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(text.trim_end());
    }
    out
}

fn extent(line: &Line<'_>) -> (f32, f32) {
    line.pieces
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p.start), hi.max(p.end))
        })
}

/// Sort each block of consecutive, nearby, overlapping lines from the first
/// line (largest `across`) to the last.
fn sort_lines_in_blocks(lines: &mut [Line<'_>]) {
    let mut start = 0;
    for i in 1..=lines.len() {
        let split = i == lines.len() || {
            let (a, b) = (&lines[i - 1], &lines[i]);
            let ((alo, ahi), (blo, bhi)) = (extent(a), extent(b));
            !angle_eq(a.rotation, b.rotation)
                || (a.across - b.across).abs() > BLOCK_GAP_EM * a.size.max(b.size)
                || ahi < blo
                || bhi < alo
        };
        if split {
            lines[start..i].sort_by(|a, b| b.across.total_cmp(&a.across));
            start = i;
        }
    }
}

fn line_text(pieces: &mut [Piece<'_>]) -> String {
    pieces.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut visual = String::new();
    let mut prev: Option<&Piece<'_>> = None;
    for p in pieces.iter() {
        if let Some(q) = prev {
            let gap = p.start - q.end;
            let em = q.size.max(p.size);
            let last = visual.chars().next_back();
            let first = p.text.chars().next();
            let threshold = match (last, first) {
                (Some(a), Some(b)) if is_cjk(a) && is_cjk(b) => CJK_GAP_EM,
                _ => WORD_GAP_EM,
            };
            let has_space =
                last.is_some_and(char::is_whitespace) || first.is_some_and(char::is_whitespace);
            if !has_space && gap > threshold * em {
                visual.push(' ');
            }
        }
        visual.push_str(p.text);
        prev = Some(p);
    }
    if is_rtl_line(&visual) {
        visual_to_logical(&visual)
    } else {
        visual
    }
}

fn is_rtl(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

pub(crate) fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3000..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}

pub(crate) fn is_rtl_line(s: &str) -> bool {
    let rtl = s.chars().filter(|&c| is_rtl(c)).count();
    let ltr = s
        .chars()
        .filter(|&c| c.is_alphabetic() && !is_rtl(c))
        .count();
    rtl > ltr
}

/// Reverse a visually ordered right-to-left line, then restore the order of
/// embedded runs that are not right-to-left (numbers, Latin words).
pub(crate) fn visual_to_logical(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    visual_to_logical_by(&chars, |&c| c).into_iter().collect()
}

/// [`visual_to_logical`] for items that carry a character.
pub(crate) fn visual_to_logical_by<T: Copy>(items: &[T], ch: impl Fn(&T) -> char) -> Vec<T> {
    let reversed: Vec<T> = items.iter().rev().copied().collect();
    let mut out = Vec::with_capacity(items.len());
    let mut i = 0;
    while i < reversed.len() {
        let c = ch(&reversed[i]);
        if is_rtl(c) || c.is_whitespace() {
            out.push(reversed[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < reversed.len() && !is_rtl(ch(&reversed[i])) && !ch(&reversed[i]).is_whitespace() {
            i += 1;
        }
        out.extend(reversed[start..i].iter().rev());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frag(text: &str, x: f32, y: f32, width: f32, rotation: f32) -> TextFragment {
        TextFragment {
            text: text.into(),
            x,
            y,
            width,
            height: 10.0,
            rotation_degrees: rotation,
            font_size: 10.0,
            font_name: "F1".into(),
            color: [0.0; 3],
            opacity: 1.0,
            invisible: false,
            is_bold: false,
            is_italic: false,
            font_family: String::new(),
            base_font: String::new(),
            space_advance: 0.0,
            tf_font_size: 10.0,
            tm_y_scale: 1.0,
            source_stream: None,
            source_op_start: None,
            source_op_end: None,
            source_xobject: None,
            tm_origin_x: None,
            tm_origin_y: None,
            tm_x_scale: None,
            tm_lm_x: None,
            tm_lm_y: None,
        }
    }

    #[test]
    fn word_gaps_and_lines() {
        let frags = [
            frag("Hel", 0.0, 700.0, 15.0, 0.0),
            frag("lo", 15.2, 700.0, 10.0, 0.0),
            frag("world", 28.0, 700.0, 25.0, 0.0),
            frag("next", 0.0, 688.0, 20.0, 0.0),
        ];
        assert_eq!(order_fragments(&frags), "Hello world\nnext");
    }

    #[test]
    fn lines_of_a_block_read_top_to_bottom() {
        // The content stream draws the lower line first.
        let frags = [
            frag("2 second", 0.0, 680.0, 40.0, 0.0),
            frag("1 first", 0.0, 696.0, 35.0, 0.0),
            frag("other column", 300.0, 690.0, 60.0, 0.0),
        ];
        assert_eq!(order_fragments(&frags), "1 first\n2 second\nother column");
    }

    #[test]
    fn superscript_stays_on_its_line() {
        let frags = [
            frag("Gal", 0.0, 700.0, 15.0, 0.0),
            frag("+", 16.0, 703.9, 5.0, 0.0),
            frag(",", 21.0, 700.0, 3.0, 0.0),
            frag("Eich", 27.0, 700.0, 20.0, 0.0),
        ];
        assert_eq!(order_fragments(&frags), "Gal+, Eich");
    }

    #[test]
    fn vertical_columns_read_right_to_left() {
        let frags = [
            frag("あいうえお", 233.9, 294.6, 9.2, 270.0),
            frag("日本語", 218.3, 296.4, 9.2, 270.0),
        ];
        assert_eq!(order_fragments(&frags), "あいうえお\n日本語");
    }

    #[test]
    fn arabic_visual_order_becomes_logical() {
        // Glyphs are shown left to right; the first word is rightmost.
        let frags = [
            frag("ﺔﻴﺑﺮﻌﻟا", 160.0, 700.0, 100.0, 0.0),
            frag(" ", 277.0, 700.0, 5.0, 0.0),
            frag("عاﻮﻧا", 288.0, 700.0, 60.0, 0.0),
            frag("12", 350.0, 700.0, 10.0, 0.0),
        ];
        assert_eq!(order_fragments(&frags), "12 اﻧﻮاع اﻟﻌﺮﺑﻴﺔ");
    }

    #[test]
    fn cjk_characters_do_not_get_spaces_from_tracking() {
        let frags = [
            frag("日本", 0.0, 700.0, 20.0, 0.0),
            frag("語", 23.0, 700.0, 10.0, 0.0),
        ];
        assert_eq!(order_fragments(&frags), "日本語");
    }
}
