//! Reading the lines to translate from each page.

use harumi::{
    Document, LayoutRegionKind, LayoutRegionOptions, LayoutRegionRole, TextFragment,
    detect_text_columns, extract_layout_regions, sort_by_reading_order,
};

use crate::Result;

use super::*;

pub(crate) fn extract_overlay_pages(
    doc: &mut Document,
    font_size_policy: &crate::font_sizing::FontSizePolicy,
) -> Result<Vec<OverlayPage>> {
    let page_count = doc.page_count();
    let mut pages = Vec::new();

    for page_num in 1..=page_count {
        let size = {
            let ph = doc.page(page_num)?;
            let mb = ph.media_box()?;
            (mb[2], mb[3])
        };
        let page_width = size.0;

        let runs = doc.extract_text_runs(page_num)?;

        // Collect invisible (OCR/render-mode-3) fragment bboxes for white-rect coverage.
        let invisible_rects: Vec<[f32; 4]> = runs
            .iter()
            .filter(|r| r.invisible && !r.text.trim().is_empty())
            .map(|r| {
                [
                    r.x - 1.0,
                    r.y - 1.0,
                    r.width.max(2.0) + 2.0,
                    r.height.max(2.0) + 2.0,
                ]
            })
            .collect();

        // Collect image XObject bboxes so white cover rects can skip them.
        let image_bboxes: Vec<[f32; 4]> = doc.page_image_bboxes(page_num).unwrap_or_default();

        let mut visible: Vec<TextFragment> = runs
            .into_iter()
            .filter(|r| !r.invisible && !r.text.trim().is_empty())
            .collect();

        if visible.is_empty() {
            pages.push(OverlayPage {
                page_num,
                lines: vec![],
                body_font_size: 12.0,
                invisible_rects,
                image_bboxes,
            });
            continue;
        }

        // Use harumi's NaN-safe reading-order sort.
        sort_by_reading_order(&mut visible);

        // Detect column layout; fall back to full-page single column.
        let cols = detect_text_columns(&visible, page_width);
        let col_zones: Vec<(f32, f32)> = if cols.is_empty() {
            vec![(0.0, page_width)]
        } else {
            cols.iter().map(|c| (c.x_start, c.x_end)).collect()
        };

        // Group fragments into lines per column, then concatenate columns left→right.
        let mut all_raw_lines: Vec<RawLine> = Vec::new();
        for (col_x_start, col_x_end) in &col_zones {
            let col_frags: Vec<&TextFragment> = visible
                .iter()
                .filter(|f| f.x >= *col_x_start && f.x < *col_x_end)
                .collect();
            let mut col_lines = group_into_raw_lines(&col_frags, *col_x_end);
            all_raw_lines.append(&mut col_lines);
        }

        // Estimate body font size from inter-line gaps (bottom quintile = tight spacing).
        let mut gaps: Vec<f32> = all_raw_lines
            .windows(2)
            .map(|w| (w[0].y - w[1].y).abs())
            .filter(|&g| g > 1.0 && g < 60.0)
            .collect();
        gaps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let body_line_h = if gaps.is_empty() {
            14.0_f32
        } else {
            gaps[gaps.len() / 5]
        };
        // CJK glyphs fill the full em-square; use a larger leading ratio (1.6).
        let body_font_size = (body_line_h / 1.6).max(6.0);

        // Extract semantic layout regions to get precise usable_rect per line.
        let page_height = size.1;
        let regions = extract_layout_regions(
            &visible,
            page_width,
            page_height,
            LayoutRegionOptions::default(),
        );

        let raw_lines = &all_raw_lines;
        let lines: Vec<OverlayLine> = raw_lines
            .iter()
            .enumerate()
            .map(|(i, rl)| {
                let gap_above = if i > 0 {
                    (raw_lines[i - 1].y - rl.y).abs()
                } else {
                    body_line_h
                };
                let gap_below = if i + 1 < raw_lines.len() {
                    (rl.y - raw_lines[i + 1].y).abs()
                } else {
                    body_line_h
                };

                // Find the layout region that contains this line.
                // Require both y-overlap and x-containment to avoid cross-column matches.
                let matched = regions
                    .iter()
                    .filter(|r| {
                        let b = r.source_bbox;
                        let y_ok = rl.y >= b[1] - 2.0 && rl.y <= b[1] + b[3] + 2.0;
                        let x_ok = rl.x >= b[0] - 5.0 && rl.x <= b[0] + b[2] + 5.0;
                        y_ok && x_ok
                    })
                    .min_by(|a, b_| {
                        let ca = a.source_bbox[0] + a.source_bbox[2] / 2.0;
                        let cb = b_.source_bbox[0] + b_.source_bbox[2] / 2.0;
                        (ca - rl.x)
                            .abs()
                            .partial_cmp(&(cb - rl.x).abs())
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });

                let region_usable_right = matched
                    .map(|r| r.usable_rect[0] + r.usable_rect[2])
                    .unwrap_or(rl.col_right)
                    .max(rl.x + 50.0);

                let region_role = matched
                    .map(|r| r.role.clone())
                    .unwrap_or(LayoutRegionRole::Unknown);

                // Region-aware heading detection supplements the heuristic.
                let region_is_heading =
                    matched.is_some_and(|r| matches!(r.kind, LayoutRegionKind::Heading(_)));

                let is_heading = region_is_heading
                    || (gap_above > body_line_h * 2.2 && rl.x < page_width * 0.2)
                    || rl.is_bold;
                let lh = gap_below.min(body_line_h * 1.5).max(body_line_h);
                OverlayLine {
                    x: rl.x,
                    y: rl.y,
                    right: rl.right,
                    col_right: rl.col_right,
                    line_height: lh,
                    is_heading,
                    is_bold: rl.is_bold,
                    color: rl.color,
                    opacity: rl.opacity,
                    is_italic: rl.is_italic,
                    page_width,
                    text: rl.text.clone(),
                    fragment_texts: rl.fragments.clone(),
                    style_spans: rl.style_spans.clone(),
                    font_size: rl.font_size,
                    normalized_font_size: 0.0,
                    region_usable_right,
                    region_role,
                    rotation_degrees: rl.rotation_degrees,
                    source_rect: rl.source_rect,
                    is_skip: false,
                    para_lines: 1,
                    line_pitch: 0.0,
                }
            })
            .collect();

        // Cells sharing a baseline must not run into each other: cap each
        // cell's usable right edge at the next cell's left edge.
        let mut lines = lines;
        let caps: Vec<Option<f32>> = lines
            .iter()
            .map(|l| {
                if rotation_is_vertical(l.rotation_degrees) {
                    return None;
                }
                lines
                    .iter()
                    .filter(|o| {
                        !rotation_is_vertical(o.rotation_degrees)
                            && (o.y - l.y).abs() <= 2.0
                            && o.x >= l.right - 0.5
                    })
                    .map(|o| o.x - (l.font_size * 0.5).max(2.0))
                    .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            })
            .collect();
        // Right edge of the page's text area (ignoring rotated text). The last
        // cell on a baseline may use the free space up to that edge instead of
        // the narrow inferred region, which only hugs the source glyphs.
        let text_right = lines
            .iter()
            .filter(|l| !rotation_is_vertical(l.rotation_degrees))
            .map(|l| l.right)
            .fold(0.0_f32, f32::max);
        for (line, cap) in lines.iter_mut().zip(caps) {
            match cap {
                Some(cap) => line.region_usable_right = cap.max(line.right),
                None if !rotation_is_vertical(line.rotation_degrees) => {
                    let limit = text_right.min(line.col_right).max(line.right);
                    line.region_usable_right = line.region_usable_right.max(limit);
                }
                None => {}
            }
        }

        // Merge wrapped source paragraphs into one translation unit each.
        let mut lines = merge_paragraph_lines(lines, text_right);

        // Second pass: compute per-role medians and populate normalized_font_size.
        let role_medians = crate::font_sizing::compute_role_medians(&lines);
        for line in &mut lines {
            line.normalized_font_size = crate::font_sizing::resolve_font_size(
                line,
                font_size_policy,
                &role_medians,
                body_font_size,
            );
        }

        pages.push(OverlayPage {
            page_num,
            lines,
            body_font_size,
            invisible_rects,
            image_bboxes,
        });
    }
    Ok(pages)
}
