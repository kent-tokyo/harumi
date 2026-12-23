//! Fitting and drawing one translated line.

use harumi::Face;
use harumi::{Document, FontHandle};

use crate::{OverflowStrategy, Result};

use super::*;

/// How one translated unit is laid out. Shared by rendering and quality checks
/// so the quality report describes exactly what was drawn.
pub(crate) struct LinePlan {
    /// Font size used for every row.
    pub(crate) font_size: f32,
    /// Character spacing (`Tc`, points) used for every row.
    pub(crate) char_spacing: f32,
    /// Text of each row, top to bottom.
    pub(crate) rows: Vec<String>,
    /// Baseline-to-baseline distance between rows.
    pub(crate) pitch: f32,
    /// Widest row width including character spacing.
    pub(crate) width: f32,
    /// Source-derived target size before any shrinking.
    pub(crate) desired: f32,
    /// True when the text still does not fit its block.
    pub(crate) overflow: bool,
}

impl LinePlan {
    /// Ink box `[x, y, w, h]` (bottom-left origin) of the planned text.
    pub(crate) fn placed_rect(&self, line: &OverlayLine) -> [f32; 4] {
        let top = line.y + self.font_size * 0.8;
        let last_baseline = line.y - self.pitch * (self.rows.len().max(1) - 1) as f32;
        let bottom = last_baseline - self.font_size * 0.22;
        [line.x, bottom, self.width, top - bottom]
    }
}

/// Ink box `[x, y, w, h]` of the source unit, comparable to [`LinePlan::placed_rect`].
pub(crate) fn source_ink_rect(line: &OverlayLine) -> [f32; 4] {
    let fs = line.font_size.max(1.0);
    let top = line.y + fs * 0.8;
    let last_baseline = line.y - line.line_pitch * (line.para_lines.max(1) - 1) as f32;
    let bottom = last_baseline - fs * 0.22;
    [line.x, bottom, (line.right - line.x).max(0.0), top - bottom]
}

/// Target font size for a unit: the source size, never enlarged.
pub(crate) fn desired_font_size(line: &OverlayLine, global_body_fs: f32) -> f32 {
    let fs = if line.normalized_font_size > 0.0 {
        line.normalized_font_size
    } else {
        global_body_fs
    };
    let source_fs = if line.font_size > 0.0 {
        line.font_size
    } else {
        fs
    };
    let max_fs = line.line_height * 0.85;
    fs.min(source_fs).min(max_fs.max(source_fs * 0.8))
}

/// Decide font size, spacing, and row breaks for one translated unit.
pub(crate) fn plan_line(
    line: &OverlayLine,
    text: &str,
    face: &Face,
    global_body_fs: f32,
    min_fs: f32,
    overflow: &OverflowStrategy,
) -> LinePlan {
    let desired = desired_font_size(line, global_body_fs);
    let avail_w = if rotation_is_vertical(line.rotation_degrees) {
        line.source_rect[3].max(1.0)
    } else {
        available_width(line)
    };

    if line.para_lines > 1 && !rotation_is_vertical(line.rotation_degrees) {
        let block_h = line.line_pitch * (line.para_lines - 1) as f32;
        let mut fs = desired;
        loop {
            let pitch = line.line_pitch * (fs / desired);
            let allowed = ((block_h + 0.01) / pitch).floor() as usize + 1;
            let rows = harumi::wrap_paragraph(text, face, fs, avail_w);
            let width = rows
                .iter()
                .map(|r| measure_text_width(r, face, fs))
                .fold(0.0_f32, f32::max);
            let fits = rows.len() <= allowed && width <= avail_w * 1.001;
            if fits || fs <= min_fs + 1e-3 {
                return LinePlan {
                    font_size: fs,
                    char_spacing: 0.0,
                    rows,
                    pitch,
                    width,
                    desired,
                    overflow: !fits,
                };
            }
            fs = (fs * 0.96).max(min_fs);
        }
    }

    // Single line: Tc-before-shrink, then optional truncation.
    let base_w = measure_text_width(text, face, desired);
    let (fs, tc) = if base_w > avail_w {
        let char_count = text.chars().count().max(1) as f32;
        let tc = (avail_w - base_w) / char_count;
        if tc >= -1.0 {
            (desired, tc)
        } else {
            (fit_font_size(text, face, desired, avail_w, min_fs), 0.0)
        }
    } else {
        (desired, 0.0)
    };
    let mut row = text.to_owned();
    let mut width = measure_text_width(&row, face, fs) + tc * row.chars().count() as f32;
    if matches!(overflow, OverflowStrategy::Truncate { .. }) && width > avail_w * 1.05 {
        row = truncate_to_fit(text, face, fs, avail_w);
        width = measure_text_width(&row, face, fs);
    }
    LinePlan {
        font_size: fs,
        char_spacing: tc,
        rows: vec![row],
        pitch: line.line_height,
        width,
        desired,
        overflow: width > avail_w * 1.05,
    }
}

/// White cover rectangle `[x, y, w, h]` over the source unit (all merged lines).
pub(crate) fn cover_rect(
    line: &OverlayLine,
    global_body_fs: f32,
    descender_ratio: f32,
) -> [f32; 4] {
    let x = line.x - 1.0;
    let below = line.font_size.max(global_body_fs) * descender_ratio;
    let span = line.line_pitch * (line.para_lines.max(1) - 1) as f32;
    let y = line.y - span - below;
    let w = (line.right - x + 2.0).max(10.0);
    let h = line.line_height + below + span;
    [x, y, w, h]
}

/// Draw a planned unit. Single-row units keep the source style boundaries;
/// re-wrapped paragraphs use the unit's leading style for every row.
pub(crate) fn draw_plan(
    doc: &mut Document,
    page_num: u32,
    line: &OverlayLine,
    plan: &LinePlan,
    all_faces: &[&Face<'_>],
    font_handles: &mut [Option<FontHandle>],
    font_fallbacks: &[Vec<u8>],
) -> Result<()> {
    let fallback_style = TextStyle {
        color: line.color,
        opacity: line.opacity,
        is_bold: line.is_bold,
        is_italic: line.is_italic,
    };
    for (row_idx, row) in plan.rows.iter().enumerate() {
        let style_runs = if plan.rows.len() == 1 {
            translation_style_runs(row, &line.style_spans, fallback_style)
        } else {
            let style = line
                .style_spans
                .first()
                .map(|s| s.style)
                .unwrap_or(fallback_style);
            vec![(row.clone(), style)]
        };
        let row_y = line.y - plan.pitch * row_idx as f32;
        let mut run_x = line.x;
        let mut run_y = row_y;
        for (style_text, style) in style_runs {
            for (run_text, fidx) in split_by_font(&style_text, all_faces) {
                if font_handles[fidx].is_none() {
                    font_handles[fidx] = Some(doc.embed_font(&font_fallbacks[fidx - 1])?);
                }
                let fh = font_handles[fidx].expect("font handle embedded above");
                let run_face = all_faces[fidx];
                if rotation_is_vertical(line.rotation_degrees) {
                    doc.page(page_num)?.add_text_with_rotation(
                        &run_text,
                        fh,
                        [run_x, run_y],
                        plan.font_size,
                        style.color,
                        style.opacity,
                        line.rotation_degrees,
                    )?;
                } else if (style.opacity - 1.0).abs() < f32::EPSILON {
                    doc.page(page_num)?.add_text_styled_with_char_spacing(
                        &run_text,
                        fh,
                        [run_x, row_y],
                        plan.font_size,
                        style.color,
                        style.is_bold,
                        style.is_italic,
                        plan.char_spacing,
                    )?;
                } else {
                    doc.page(page_num)?
                        .add_text_styled_with_char_spacing_and_opacity(
                            &run_text,
                            fh,
                            [run_x, row_y],
                            plan.font_size,
                            style.color,
                            style.is_bold,
                            style.is_italic,
                            plan.char_spacing,
                            style.opacity,
                        )?;
                }
                let advance = measure_text_width(&run_text, run_face, plan.font_size)
                    + plan.char_spacing * run_text.chars().count() as f32;
                if rotation_is_vertical(line.rotation_degrees) && line.rotation_degrees < 180.0 {
                    run_y += advance;
                } else {
                    run_x += advance;
                }
            }
        }
    }
    Ok(())
}

/// Measure total advance width of `text` at `font_size` using the given face.
pub(crate) fn measure_text_width(text: &str, face: &Face, font_size: f32) -> f32 {
    text.chars()
        .filter_map(|ch| harumi::glyph_advance_pt(face, ch, font_size))
        .sum()
}

/// Scale down font_size so text fits within max_width, floored at `min_fs`.
pub(crate) fn fit_font_size(
    text: &str,
    face: &Face,
    desired_size: f32,
    max_width: f32,
    min_fs: f32,
) -> f32 {
    if max_width <= 0.0 {
        return desired_size;
    }
    let total_w = measure_text_width(text, face, desired_size);
    if total_w <= max_width || total_w == 0.0 {
        return desired_size;
    }
    (desired_size * max_width / total_w).max(min_fs)
}

/// Truncate `text` at `font_size` so it fits within `max_width`, appending `"…"`.
pub(crate) fn truncate_to_fit(text: &str, face: &Face, font_size: f32, max_width: f32) -> String {
    let ellipsis = "…";
    let ellipsis_w = measure_text_width(ellipsis, face, font_size);
    if ellipsis_w >= max_width {
        return ellipsis.to_owned();
    }
    let budget = max_width - ellipsis_w;
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let s: String = chars[..mid].iter().collect();
        if measure_text_width(&s, face, font_size) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        ellipsis.to_owned()
    } else {
        format!("{}{}", chars[..lo].iter().collect::<String>(), ellipsis)
    }
}
