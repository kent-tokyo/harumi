//! Text search with positions.
//!
//! The glyphs of a page ([`Document::extract_text_chars`]) are grouped into
//! segments (runs of glyphs on one baseline), each segment is linked to the
//! one that continues it on the next line, and the query is matched against a
//! normalised form of that text which remembers the glyph of every character.

use crate::reading_text::{is_cjk, is_rtl_line, visual_to_logical_by};
use crate::{Document, Error, Result, TextChar};
use unicode_normalization::UnicodeNormalization;

/// Gap (in em) above which two glyphs are separate words.
const WORD_GAP_EM: f32 = 0.15;
/// Gap (in em) above which glyphs on one baseline are separate segments
/// (columns, table cells, tab stops).
const SEGMENT_GAP_EM: f32 = 2.0;
/// Glyphs whose baselines are closer than this (in em) share a segment.
const SAME_LINE_EM: f32 = 0.5;
/// The farthest (in em) the next line of a paragraph can be.
const LINE_PITCH_EM: f32 = 2.5;

/// How [`Document::find_text`] matches. The default ignores case and matches
/// inside words.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchOptions {
    /// Distinguish upper and lower case.
    pub case_sensitive: bool,
    /// Only match where no letter or digit touches the match. CJK characters
    /// are words of their own.
    pub whole_word: bool,
}

impl SearchOptions {
    /// Sets [`case_sensitive`](Self::case_sensitive).
    pub fn case_sensitive(mut self, value: bool) -> Self {
        self.case_sensitive = value;
        self
    }

    /// Sets [`whole_word`](Self::whole_word).
    pub fn whole_word(mut self, value: bool) -> Self {
        self.whole_word = value;
        self
    }
}

/// One occurrence of a search query.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct TextMatch {
    /// Page number, starting at 1.
    pub page: u32,
    /// The matched text as the page has it, with a space for a word gap or a
    /// line break (none between CJK characters).
    pub text: String,
    /// One box `[x, y, width, height]` per line the match covers, in the
    /// coordinates of [`TextChar::bbox`].
    pub rects: Vec<[f32; 4]>,
}

impl Document {
    /// Finds `query` on a page (1-based) and returns where each occurrence is,
    /// top to bottom.
    ///
    /// The match is on what the page shows rather than on how it is stored:
    ///
    /// - words split into several text operators, or placed glyph by glyph,
    ///   are found;
    /// - a phrase may continue on the next line, also across a hyphenated
    ///   word; between CJK characters no space is needed;
    /// - ligatures, full-width and half-width forms and Arabic presentation
    ///   forms match their plain letters, and right-to-left text is searched
    ///   in logical order;
    /// - rotated and vertical text, and invisible OCR layers, are searched;
    ///   annotation appearances are not;
    /// - text placed outside the visible page is found too: compare the boxes
    ///   with [`page_size`](Document::page_size) to leave it out.
    ///
    /// Runs of white space in the query match any word gap. An empty query
    /// matches nothing.
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::{Document, SearchOptions};
    /// # fn main() -> harumi::Result<()> {
    /// let doc = Document::from_file("example.pdf")?;
    /// for hit in doc.find_text(1, "annual report", &SearchOptions::default())? {
    ///     println!("{} at {:?}", hit.text, hit.rects);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn find_text(
        &self,
        page: u32,
        query: &str,
        options: &SearchOptions,
    ) -> Result<Vec<TextMatch>> {
        Ok(self.text_page(page)?.find(query, options))
    }

    /// Reads the text of a page (1-based) once, to run several searches on it.
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::{Document, SearchOptions};
    /// # fn main() -> harumi::Result<()> {
    /// let doc = Document::from_file("example.pdf")?;
    /// let text = doc.text_page(1)?;
    /// for word in ["total", "tax"] {
    ///     println!("{word}: {}", text.find(word, &SearchOptions::default()).len());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn text_page(&self, page: u32) -> Result<TextPage> {
        let page_id =
            crate::extract::find_page(&self.inner, page).ok_or(Error::PageNotFound(page))?;
        TextPage::new(&self.inner, page, page_id)
    }

    /// [`find_text`](Document::find_text) on every page, in page order.
    ///
    /// # Errors
    /// Returns an error if a page cannot be read.
    pub fn find_text_all(&self, query: &str, options: &SearchOptions) -> Result<Vec<TextMatch>> {
        use rayon::prelude::*;
        let pages: Vec<_> = self.inner.get_pages().into_iter().collect();
        let found = pages
            .into_par_iter()
            .map(|(page, id)| Ok(TextPage::new(&self.inner, page, id)?.find(query, options)))
            .collect::<Result<Vec<_>>>()?;
        Ok(found.into_iter().flatten().collect())
    }
}

/// The text of one page, ready to be searched any number of times. It is a
/// snapshot: later changes to the [`Document`] do not show in it.
#[derive(Debug)]
pub struct TextPage {
    page: u32,
    chars: Vec<TextChar>,
    segments: Vec<Segment>,
    /// What follows a line: the line below it, or what the content stream
    /// draws next (table cells, captions, centred lines).
    below: Vec<Option<usize>>,
    drawn: Vec<Option<usize>>,
}

impl TextPage {
    fn new(doc: &lopdf::Document, page: u32, page_id: lopdf::ObjectId) -> Result<Self> {
        let chars = crate::extract::extract_text_chars_from_page(doc, page_id)?;
        let segments = segments(&chars);
        let below = successors(&segments);
        let drawn = drawn_next(&segments);
        Ok(Self {
            page,
            chars,
            segments,
            below,
            drawn,
        })
    }

    /// Finds `query` as [`Document::find_text`] does.
    pub fn find(&self, query: &str, options: &SearchOptions) -> Vec<TextMatch> {
        let needle = fold_query(query, options.case_sensitive);
        if needle.is_empty() {
            return Vec::new();
        }
        search(self, &needle, options)
    }
}

/// A glyph in the frame of its writing direction.
#[derive(Debug, Clone, Copy)]
struct Glyph {
    /// Index into the page's [`TextChar`]s.
    index: usize,
    start: f32,
    end: f32,
    across: f32,
    size: f32,
}

#[derive(Debug)]
struct Segment {
    /// Writing direction, rounded to whole degrees.
    angle: i32,
    across: f32,
    size: f32,
    start: f32,
    end: f32,
    glyphs: Vec<Glyph>,
}

/// One character of searchable text and the glyph it came from (none for a
/// word gap).
#[derive(Clone, Copy)]
struct Unit {
    ch: char,
    glyph: Option<usize>,
    segment: usize,
}

/// The glyphs of a page as segments, dropping what is drawn twice in one place
/// (fake bold).
fn segments(chars: &[TextChar]) -> Vec<Segment> {
    let mut seen = std::collections::HashSet::new();
    let mut segments: Vec<Segment> = Vec::new();
    for (index, c) in chars.iter().enumerate() {
        let size = c.font_size.abs().max(0.1);
        let [x, y] = c.origin;
        let step = (size * 0.1).max(0.5);
        let key = (
            c.text.as_str(),
            (x / step).round() as i64,
            (y / step).round() as i64,
        );
        if !seen.insert(key) {
            continue;
        }
        let angle = (c.rotation_degrees.round() as i32).rem_euclid(360);
        let (sin, cos) = (angle as f32).to_radians().sin_cos();
        let start = x * cos + y * sin;
        let glyph = Glyph {
            index,
            start,
            end: start + c.advance,
            across: -x * sin + y * cos,
            size,
        };
        // Text is usually drawn in order, so look at the latest segments only;
        // the rest is joined by `merge`.
        let hit = segments.iter_mut().rev().take(8).find(|s| {
            s.angle == angle
                && (s.across - glyph.across).abs() <= SAME_LINE_EM * s.size.max(size)
                && glyph.start <= s.end + SEGMENT_GAP_EM * size
                && glyph.end >= s.start - SEGMENT_GAP_EM * size
        });
        match hit {
            Some(s) => {
                s.start = s.start.min(glyph.start);
                s.end = s.end.max(glyph.end);
                s.glyphs.push(glyph);
            }
            None => segments.push(Segment {
                angle,
                across: glyph.across,
                size,
                start: glyph.start,
                end: glyph.end,
                glyphs: vec![glyph],
            }),
        }
    }
    merge(segments)
}

/// Joins segments of one baseline that touch, and orders segments top to
/// bottom, then along the writing direction.
fn merge(mut segments: Vec<Segment>) -> Vec<Segment> {
    segments.sort_by(|a, b| {
        a.angle
            .cmp(&b.angle)
            .then(b.across.total_cmp(&a.across))
            .then(a.start.total_cmp(&b.start))
    });
    let mut out: Vec<Segment> = Vec::new();
    for mut s in segments {
        let hit = out.iter_mut().rev().take(16).find(|o| {
            o.angle == s.angle
                && (o.across - s.across).abs() <= SAME_LINE_EM * o.size.max(s.size)
                && s.start <= o.end + SEGMENT_GAP_EM * o.size.max(s.size)
                && s.end >= o.start - SEGMENT_GAP_EM * o.size.max(s.size)
        });
        match hit {
            Some(o) => {
                o.start = o.start.min(s.start);
                o.end = o.end.max(s.end);
                o.glyphs.append(&mut s.glyphs);
            }
            None => out.push(s),
        }
    }
    for s in &mut out {
        s.glyphs.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    out
}

/// For each segment, the segment that continues it on the next line.
fn successors(segments: &[Segment]) -> Vec<Option<usize>> {
    segments
        .iter()
        .enumerate()
        .map(|(i, a)| {
            // `segments` is ordered top to bottom within an angle.
            segments[i + 1..]
                .iter()
                .enumerate()
                .take_while(|(_, b)| {
                    b.angle == a.angle && a.across - b.across <= LINE_PITCH_EM * a.size
                })
                .find(|(_, b)| {
                    a.across - b.across > SAME_LINE_EM * a.size.min(b.size)
                        && b.start < a.end
                        && b.end > a.start
                })
                .map(|(j, _)| i + 1 + j)
        })
        .collect()
}

/// For each segment, the segment whose glyphs the page draws next.
fn drawn_next(segments: &[Segment]) -> Vec<Option<usize>> {
    let range = |s: &Segment| {
        let glyphs = s.glyphs.iter().map(|g| g.index);
        (glyphs.clone().min(), glyphs.max())
    };
    let mut order: Vec<usize> = (0..segments.len()).collect();
    order.sort_by_key(|&i| range(&segments[i]).0);
    let mut next = vec![None; segments.len()];
    for pair in order.windows(2) {
        next[pair[0]] = Some(pair[1]);
    }
    next
}

/// The characters of a segment: normalised, with word gaps, in logical order.
fn units(segment: &Segment, index: usize, chars: &[TextChar], case_sensitive: bool) -> Vec<Unit> {
    let mut visual = Vec::with_capacity(segment.glyphs.len() + 8);
    let mut prev: Option<&Glyph> = None;
    for g in &segment.glyphs {
        if let Some(q) = prev
            && g.start - q.end > WORD_GAP_EM * q.size.max(g.size)
        {
            visual.push((' ', None));
        }
        visual.extend(chars[g.index].text.chars().map(|c| (c, Some(g.index))));
        prev = Some(g);
    }
    let text: String = visual.iter().map(|u| u.0).collect();
    if is_rtl_line(&text) {
        visual = visual_to_logical_by(&visual, |u| u.0);
    }
    let mut out: Vec<Unit> = Vec::with_capacity(visual.len());
    for (c, glyph) in visual {
        for ch in fold(c, case_sensitive) {
            push(
                &mut out,
                Unit {
                    ch,
                    glyph,
                    segment: index,
                },
            );
        }
    }
    out
}

/// Appends a unit, keeping single spaces and none between CJK characters.
fn push(out: &mut Vec<Unit>, unit: Unit) {
    if unit.ch == ' ' {
        if out.last().is_none_or(|u| u.ch == ' ') {
            return;
        }
    } else if let [.., before, space] = out.as_slice()
        && space.ch == ' '
        && is_cjk(before.ch)
        && is_cjk(unit.ch)
    {
        out.pop();
    }
    out.push(unit);
}

/// The searchable form of one character.
fn fold(c: char, case_sensitive: bool) -> impl Iterator<Item = char> {
    std::iter::once(c)
        .nfkc()
        .filter(|&c| !matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'))
        .flat_map(move |c| {
            let c = match c {
                '\u{2018}' | '\u{2019}' => '\'',
                '\u{201c}' | '\u{201d}' => '"',
                '\u{2010}' | '\u{2011}' => '-',
                c if c.is_whitespace() => ' ',
                c => c,
            };
            let lower = (!case_sensitive).then(|| c.to_lowercase());
            let same = case_sensitive.then_some(c);
            lower.into_iter().flatten().chain(same)
        })
}

fn fold_query(query: &str, case_sensitive: bool) -> Vec<char> {
    let mut out = Vec::new();
    for c in query.trim().chars() {
        for ch in fold(c, case_sensitive) {
            push(
                &mut out,
                Unit {
                    ch,
                    glyph: None,
                    segment: 0,
                },
            );
        }
    }
    out.iter().map(|u| u.ch).collect()
}

fn search(source: &TextPage, needle: &[char], options: &SearchOptions) -> Vec<TextMatch> {
    let TextPage {
        page,
        chars,
        segments,
        below,
        drawn,
    } = source;
    let lines: Vec<Vec<Unit>> = segments
        .iter()
        .enumerate()
        .map(|(i, s)| units(s, i, chars, options.case_sensitive))
        .collect();

    let mut used = std::collections::HashSet::new();
    let mut found = Vec::new();
    let mut text = Vec::new();
    for first in 0..lines.len() {
        // A hyphen at a line end either joins the word or belongs to it.
        let mut hyphenated = false;
        let follow = [(below, false), (below, true), (drawn, false)];
        for (k, (next, keep_hyphen)) in follow.into_iter().enumerate() {
            if k == 1 && !hyphenated {
                continue;
            }
            text.clear();
            text.extend_from_slice(&lines[first]);
            let own = text.len();
            let mut at = first;
            while let Some(n) = next[at] {
                if text.len() >= own + needle.len() {
                    break;
                }
                let hyphen = matches!(text.as_slice(), [.., a, b] if b.ch == '-' && a.ch.is_alphabetic())
                    && lines[n].first().is_some_and(|u| u.ch.is_alphabetic());
                if hyphen {
                    hyphenated |= k == 0;
                    if !keep_hyphen {
                        text.pop();
                    }
                } else {
                    push(
                        &mut text,
                        Unit {
                            ch: ' ',
                            glyph: None,
                            segment: n,
                        },
                    );
                }
                for &u in &lines[n] {
                    push(&mut text, u);
                }
                at = n;
            }
            let mut i = 0;
            while i + needle.len() <= text.len() && text[i].segment == first {
                let end = i + needle.len();
                let hit = text[i..end].iter().zip(needle).all(|(u, &c)| u.ch == c)
                    && (!options.whole_word || whole_word(&text, i, end));
                if !hit {
                    i += 1;
                    continue;
                }
                // Each glyph belongs to one match.
                let glyphs: Vec<usize> = text[i..end].iter().filter_map(|u| u.glyph).collect();
                if !glyphs.iter().any(|g| used.contains(g)) {
                    used.extend(glyphs);
                    found.push(to_match(*page, chars, &text[i..end]));
                }
                i = end;
            }
        }
    }
    found
}

fn whole_word(text: &[Unit], start: usize, end: usize) -> bool {
    let word = |c: char| c.is_alphanumeric() && !is_cjk(c);
    let joins = |a: usize, b: usize| word(text[a].ch) && word(text[b].ch);
    (start == 0 || !joins(start - 1, start)) && (end == text.len() || !joins(end - 1, end))
}

fn to_match(page: u32, chars: &[TextChar], units: &[Unit]) -> TextMatch {
    let mut text = String::new();
    // (segment, box as corners)
    let mut boxes: Vec<(usize, [f32; 4])> = Vec::new();
    let mut last = None;
    for u in units {
        let Some(g) = u.glyph else {
            text.push(' ');
            continue;
        };
        // A ligature gives several units for one glyph.
        if last == Some(g) {
            continue;
        }
        last = Some(g);
        text.push_str(&chars[g].text);
        let [x, y, w, h] = chars[g].bbox;
        match boxes.last_mut() {
            Some((segment, b)) if *segment == u.segment => {
                *b = [b[0].min(x), b[1].min(y), b[2].max(x + w), b[3].max(y + h)];
            }
            _ => boxes.push((u.segment, [x, y, x + w, y + h])),
        }
    }
    TextMatch {
        page,
        text,
        rects: boxes
            .into_iter()
            .map(|(_, [x0, y0, x1, y1])| [x0, y0, x1 - x0, y1 - y0])
            .collect(),
    }
}
