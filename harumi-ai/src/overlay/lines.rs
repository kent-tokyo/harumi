//! Grouping source text fragments into translatable lines.

use harumi::{LayoutRegionRole, TextFragment};

pub(crate) struct OverlayLine {
    pub(crate) x: f32,
    pub(crate) y: f32,
    /// Actual right edge of the text run (x + width of rightmost fragment).
    pub(crate) right: f32,
    /// Right boundary of the column (from detect_text_columns). Superseded by
    /// `region_usable_right` for avail_w calculations; retained for debugging.
    #[allow(dead_code)]
    pub(crate) col_right: f32,
    pub(crate) line_height: f32,
    /// Heuristic heading flag. Kept for diagnostics; translated text is no
    /// longer enlarged or emboldened from it (source size and style win).
    #[allow(dead_code)]
    pub(crate) is_heading: bool,
    #[allow(dead_code)]
    pub(crate) is_bold: bool,
    /// Source RGB fill color used for the translated run.
    pub(crate) color: [f32; 3],
    /// Source non-stroking opacity from the active PDF ExtGState.
    pub(crate) opacity: f32,
    /// Source italic/oblique style propagated to the translated run.
    pub(crate) is_italic: bool,
    #[allow(dead_code)]
    pub(crate) page_width: f32,
    pub(crate) text: String,
    /// Original fragment texts (individual Tj runs) for text-layer blanking.
    #[allow(dead_code)]
    pub(crate) fragment_texts: Vec<String>,
    /// Source style spans, retained so mixed-style source lines can be rendered
    /// as proportionally corresponding translated runs.
    pub(crate) style_spans: Vec<StyleSpan>,
    /// Font size of the original text (PDF points), derived from TextFragment.font_size.
    pub(crate) font_size: f32,
    /// Normalized font size after applying [`FontSizePolicy`]. Populated in
    /// `extract_overlay_pages` after per-role medians are computed.
    pub(crate) normalized_font_size: f32,
    /// Right edge of the containing layout region's usable_rect.
    /// Falls back to col_right when no region is matched.
    pub(crate) region_usable_right: f32,
    /// Semantic role of the containing layout region (HeaderFooter, ParagraphBody, …).
    pub(crate) region_role: LayoutRegionRole,
    /// Counter-clockwise direction of the source text baseline.
    pub(crate) rotation_degrees: f32,
    /// Axis-aligned source bbox, retained separately from the baseline anchor.
    pub(crate) source_rect: [f32; 4],
    /// True when this line must not be covered or translated.
    /// Set in `extract_and_translate` based on `skip_header_footer` / `auto_skip_math`.
    pub(crate) is_skip: bool,
    /// Number of source lines merged into this unit (1 = a single line).
    ///
    /// Wrapped source paragraphs are translated as one unit and re-wrapped into
    /// the same block, instead of translating each visual line separately.
    pub(crate) para_lines: usize,
    /// Baseline-to-baseline distance between the merged source lines (PDF points).
    /// Only meaningful when `para_lines > 1`.
    pub(crate) line_pitch: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextStyle {
    pub(crate) color: [f32; 3],
    pub(crate) opacity: f32,
    pub(crate) is_bold: bool,
    pub(crate) is_italic: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StyleSpan {
    pub(crate) source_len: usize,
    pub(crate) style: TextStyle,
}

pub(crate) struct OverlayPage {
    pub(crate) page_num: u32,
    pub(crate) lines: Vec<OverlayLine>,
    pub(crate) body_font_size: f32,
    /// Bboxes of invisible (render-mode-3) text fragments to also white-out.
    pub(crate) invisible_rects: Vec<[f32; 4]>,
    /// Bboxes `[x, y, w, h]` of Image XObjects on this page (PDF coords, bottom-left origin).
    /// Lines that overlap these rects are not covered by white rectangles so that
    /// images and logos remain visible through the overlay.
    pub(crate) image_bboxes: Vec<[f32; 4]>,
}

pub(super) struct RawLine {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) right: f32,
    pub(super) col_right: f32,
    pub(super) text: String,
    pub(super) fragments: Vec<String>,
    pub(super) style_spans: Vec<StyleSpan>,
    /// True if any fragment on this line is bold.
    pub(super) is_bold: bool,
    pub(super) color: [f32; 3],
    pub(super) opacity: f32,
    pub(super) is_italic: bool,
    /// Max font_size across fragments on this line (PDF points).
    pub(super) font_size: f32,
    pub(super) rotation_degrees: f32,
    pub(super) source_rect: [f32; 4],
}

pub(super) fn rotation_is_vertical(rotation: f32) -> bool {
    (rotation - 90.0).abs() < 1.0 || (rotation - 270.0).abs() < 1.0
}

pub(super) fn fragment_anchor(fragment: &TextFragment) -> (f32, f32) {
    match fragment.rotation_degrees.round() as i32 {
        90 => (fragment.x + fragment.width, fragment.y),
        270 => (fragment.x, fragment.y + fragment.height),
        _ => (fragment.x, fragment.y),
    }
}

pub(super) fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2CEAF
    )
}

pub(super) fn needs_space_between(left: char, right: char, gap: f32, space_width: f32) -> bool {
    let threshold = if is_cjk(left) && is_cjk(right) {
        space_width * 0.8
    } else {
        space_width * 0.35
    };
    gap > threshold.max(0.5)
}

/// Decide whether two adjacent PDF text fragments need a semantic word space.
///
/// PDF generators frequently emit CJK one glyph per `Tj`; inserting a space at every
/// fragment boundary corrupts both translation input and InPlace matching.  Preserve an
/// explicit source-space, otherwise infer a space only from a visible geometric gap.
pub(super) fn needs_fragment_space(last: &RawLine, frag: &TextFragment) -> bool {
    if last.text.ends_with(char::is_whitespace) || frag.text.starts_with(char::is_whitespace) {
        return false;
    }
    let Some(left) = last.text.chars().next_back() else {
        return false;
    };
    let Some(right) = frag.text.chars().next() else {
        return false;
    };
    let gap = frag.x - last.right;
    let space_width = if frag.space_advance > 0.0 {
        frag.space_advance
    } else {
        frag.font_size * 0.5
    };
    needs_space_between(left, right, gap, space_width)
}

pub(crate) fn available_width(line: &OverlayLine) -> f32 {
    let inferred = line.region_usable_right - line.x;
    let source_width = line.right - line.x;
    if inferred.is_finite() && inferred > 0.0 {
        inferred.max(1.0)
    } else {
        source_width.max(1.0)
    }
}

pub(super) fn has_translation(translations: Option<&Vec<String>>, line_index: usize) -> bool {
    translations
        .and_then(|items| items.get(line_index))
        .is_some_and(|text| !text.trim().is_empty())
}

/// Map translated characters onto source style spans by cumulative character
/// proportion. Translation cannot provide a character-for-character mapping,
/// so this deterministic fallback preserves mixed styles approximately while
/// keeping the existing line-based translation contract.
pub(super) fn translation_style_runs(
    text: &str,
    spans: &[StyleSpan],
    fallback: TextStyle,
) -> Vec<(String, TextStyle)> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let total_source: usize = spans.iter().map(|span| span.source_len).sum();
    if total_source == 0 || spans.is_empty() {
        return vec![(text.to_owned(), fallback)];
    }

    let mut runs = Vec::new();
    let mut source_start = 0usize;
    let mut translated_start = 0usize;
    for (index, span) in spans.iter().enumerate() {
        let source_end = source_start + span.source_len;
        let translated_end = if index + 1 == spans.len() {
            chars.len()
        } else {
            ((source_end as f32 / total_source as f32) * chars.len() as f32).round() as usize
        }
        .clamp(translated_start, chars.len());
        if translated_end > translated_start {
            runs.push((
                chars[translated_start..translated_end].iter().collect(),
                span.style,
            ));
        }
        source_start = source_end;
        translated_start = translated_end;
    }
    if translated_start < chars.len() {
        runs.push((
            chars[translated_start..].iter().collect(),
            spans.last().map(|span| span.style).unwrap_or(fallback),
        ));
    }
    runs
}

/// True when `frag` starts a new table/form cell on the same baseline as `last`.
///
/// Form-style PDFs (SDS, invoices, specification sheets) place a label, a
/// separator such as `：`, and a value on one baseline with wide gaps between
/// them.  Merging them into one translation unit destroys the column
/// alignment: the whole string is squeezed into the label's narrow region and
/// shrunk to an unreadable size.  A horizontal gap wider than ~1.5 em, or a
/// standalone separator glyph, splits the line into independent cells.
pub(super) fn is_cell_break(last: &RawLine, frag: &TextFragment) -> bool {
    cell_break_between(
        last.right,
        last.font_size,
        &last.text,
        frag.x,
        frag.font_size,
        &frag.text,
    )
}

pub(super) fn cell_break_between(
    left_right: f32,
    left_fs: f32,
    left_text: &str,
    right_x: f32,
    right_fs: f32,
    right_text: &str,
) -> bool {
    let gap = right_x - left_right;
    let em = right_fs.max(left_fs).max(1.0);
    if gap > em * 1.5 || gap < -em * 0.5 {
        return true;
    }
    is_separator_text(right_text) || is_separator_text(left_text)
}

/// A fragment consisting only of a label/value separator (`：`, `:`, `|`).
pub(crate) fn is_separator_text(text: &str) -> bool {
    let t = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{3000}');
    !t.is_empty()
        && t.chars().all(|c| matches!(c, '：' | ':' | '|' | '｜'))
        && t.chars().count() <= 2
}

/// Group a slice of fragments (already sorted top-to-bottom within a column)
/// into text lines using a Y-tolerance merge, then return `RawLine`s.
pub(super) fn group_into_raw_lines(frags: &[&TextFragment], col_right: f32) -> Vec<RawLine> {
    const Y_TOL: f32 = 2.0;
    let mut raw_lines: Vec<RawLine> = Vec::new();
    for frag in frags {
        let frag_right = frag.x + frag.width.max(0.0);
        if let Some(last) = raw_lines.last_mut()
            && ((rotation_is_vertical(frag.rotation_degrees) && (frag.x - last.x).abs() <= Y_TOL)
                || (!rotation_is_vertical(frag.rotation_degrees)
                    && (frag.y - last.y).abs() <= Y_TOL
                    && !is_cell_break(last, frag)))
            && (frag.rotation_degrees - last.rotation_degrees).abs() < 1.0
        {
            if !last.text.is_empty() && needs_fragment_space(last, frag) {
                last.text.push(' ');
            }
            last.text.push_str(&frag.text);
            last.x = last.x.min(frag.x);
            last.right = last.right.max(frag_right);
            last.fragments.push(frag.text.clone());
            last.style_spans.push(StyleSpan {
                source_len: frag.text.chars().count(),
                style: TextStyle {
                    color: frag.color,
                    opacity: frag.opacity,
                    is_bold: frag.is_bold,
                    is_italic: frag.is_italic,
                },
            });
            last.is_bold = last.is_bold || frag.is_bold;
            last.is_italic = last.is_italic || frag.is_italic;
            // Keep the legacy line-level values as a fallback; mixed source
            // styles are rendered from style_spans below.
            last.font_size = last.font_size.max(frag.font_size);
            let x0 = last.source_rect[0].min(frag.x);
            let y0 = last.source_rect[1].min(frag.y);
            let x1 = (last.source_rect[0] + last.source_rect[2]).max(frag.x + frag.width);
            let y1 = (last.source_rect[1] + last.source_rect[3]).max(frag.y + frag.height);
            last.source_rect = [x0, y0, x1 - x0, y1 - y0];
            continue;
        }
        let (anchor_x, anchor_y) = fragment_anchor(frag);
        raw_lines.push(RawLine {
            x: anchor_x,
            y: anchor_y,
            right: frag_right,
            col_right,
            text: frag.text.clone(),
            fragments: vec![frag.text.clone()],
            style_spans: vec![StyleSpan {
                source_len: frag.text.chars().count(),
                style: TextStyle {
                    color: frag.color,
                    opacity: frag.opacity,
                    is_bold: frag.is_bold,
                    is_italic: frag.is_italic,
                },
            }],
            is_bold: frag.is_bold,
            color: frag.color,
            opacity: frag.opacity,
            is_italic: frag.is_italic,
            font_size: frag.font_size,
            rotation_degrees: frag.rotation_degrees,
            source_rect: [frag.x, frag.y, frag.width, frag.height],
        });
    }
    raw_lines
}
