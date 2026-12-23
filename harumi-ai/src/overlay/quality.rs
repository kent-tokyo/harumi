//! Quality report, vision repair and debug output.

use std::collections::HashMap;

use harumi::Face;

use crate::{
    OverflowStrategy, Result, TranslateOptions,
    layout_repair::{LayoutRepairMode, VisionRepairRequest, rasterize_page_png},
    output::CorrectionRound,
};

use super::*;

/// Compute per-page quality summaries including per-line issues and border collision checks.
pub(crate) fn compute_page_quality(
    pdf_bytes: &[u8],
    overlay_pages: &[OverlayPage],
    page_translations: &HashMap<u32, Vec<String>>,
    face: &Face<'_>,
    global_body_fs: f32,
    min_fs: f32,
) -> Vec<crate::output::PageQualityReport> {
    use crate::output::LineIssue;
    use harumi::{LayoutIssueKind, LayoutIssueSeverity, SimplePlacement};

    // Load the document once for vector rule extraction.
    let doc = harumi::Document::from_bytes(pdf_bytes).ok();

    let mut reports = Vec::new();
    for overlay_page in overlay_pages {
        let page_num = overlay_page.page_num;
        let Some(translations) = page_translations.get(&page_num) else {
            continue;
        };

        // Extract vector rules for this page (table borders, box borders).
        let rules: Vec<harumi::VectorRule> = doc
            .as_ref()
            .and_then(|d| d.extract_vector_rules(page_num).ok())
            .unwrap_or_default();

        // Build per-line placement data.
        struct LinePlacement {
            source_rect: [f32; 4],
            placed_rect: [f32; 4],
            actual_fs: f32,
            source_fs: f32,
            overflow: bool,
            original_text: String,
            translated_text: String,
        }

        let mut placements: Vec<LinePlacement> = Vec::new();
        let mut overflow_count = 0usize;
        let mut shrunk_count = 0usize;

        for (idx, (line, trans_text)) in overlay_page
            .lines
            .iter()
            .zip(translations.iter())
            .enumerate()
        {
            let text = trans_text.trim();
            if text.is_empty() {
                continue;
            }
            let plan = plan_line(
                line,
                text,
                face,
                global_body_fs,
                min_fs,
                &OverflowStrategy::default(),
            );
            let actual_fs = plan.font_size;
            let overflow = plan.overflow;
            if overflow {
                overflow_count += 1;
            }
            if actual_fs < plan.desired * 0.99 {
                shrunk_count += 1;
            }
            let placed_rect = plan.placed_rect(line);
            let source_rect = source_ink_rect(line);
            let _ = idx; // used implicitly via enumerate position
            placements.push(LinePlacement {
                source_rect,
                placed_rect,
                actual_fs,
                source_fs: line.font_size,
                overflow,
                original_text: line.text.clone(),
                translated_text: trans_text.clone(),
            });
        }

        // Use SimplePlacement + PageLayoutQuality for collision + border detection.
        let simple_placements: Vec<SimplePlacement> = placements
            .iter()
            .enumerate()
            .map(|(i, p)| {
                SimplePlacement::new(i, p.source_rect, p.placed_rect, p.actual_fs, p.overflow)
            })
            .collect();
        let quality = harumi::PageLayoutQuality::from_simple_placements(
            page_num,
            &simple_placements,
            &overlay_page.image_bboxes,
            &rules,
        );

        // Font-size outlier detection: group lines by column (source x within ±20 pt),
        // compute median font size per column, flag >1.5× outliers.
        let font_size_outlier_ids: std::collections::HashSet<usize> = {
            let col_tol = 20.0_f32;
            // col_groups: Vec< Vec<(placement_index, col_x, actual_fs)> >
            // Only sizes this pass *introduced* count: a title that is large in
            // the source stays large and is not an outlier.
            let mut col_groups: Vec<(f32, Vec<(usize, f32)>)> = Vec::new();
            for (i, p) in placements.iter().enumerate() {
                let col_x = p.source_rect[0];
                if let Some((_, grp)) = col_groups
                    .iter_mut()
                    .find(|(cx, _)| (cx - col_x).abs() <= col_tol)
                {
                    grp.push((i, p.actual_fs));
                } else {
                    col_groups.push((col_x, vec![(i, p.actual_fs)]));
                }
            }
            let mut outliers = std::collections::HashSet::new();
            for (_, grp) in &col_groups {
                if grp.len() < 2 {
                    continue;
                }
                let mut sizes: Vec<f32> = grp.iter().map(|(_, fs)| *fs).collect();
                sizes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let median = sizes[sizes.len() / 2];
                for &(i, fs) in grp {
                    let source_fs = placements[i].source_fs;
                    if fs > median * 1.5 && (source_fs <= 0.0 || fs > source_fs * 1.05) {
                        outliers.insert(i);
                    }
                }
            }
            outliers
        };

        // Build LineIssue list from PageLayoutQuality issues + font-size outliers.
        let mut issues: Vec<LineIssue> = quality
            .issues
            .iter()
            .map(|qi| {
                let p = placements.get(qi.id);
                LineIssue {
                    block_id: qi.id,
                    kind: qi.kind.clone(),
                    severity: qi.severity.clone(),
                    source_rect: p.map(|x| x.source_rect).unwrap_or([0.0; 4]),
                    placed_rect: qi.placed_rect,
                    original_text: p.map(|x| x.original_text.clone()).unwrap_or_default(),
                    translated_text: p.map(|x| x.translated_text.clone()).unwrap_or_default(),
                    suggested_correction: None,
                    resolved: false,
                }
            })
            .collect();

        for &i in &font_size_outlier_ids {
            if let Some(p) = placements.get(i) {
                issues.push(LineIssue {
                    block_id: i,
                    kind: LayoutIssueKind::FontSizeOutlier,
                    severity: LayoutIssueSeverity::Moderate,
                    source_rect: p.source_rect,
                    placed_rect: Some(p.placed_rect),
                    original_text: p.original_text.clone(),
                    translated_text: p.translated_text.clone(),
                    suggested_correction: None,
                    resolved: false,
                });
            }
        }

        // Build summary using the quality report aggregate.
        let mut summary = harumi::PageFitSummary::from_plans(&[]);
        summary.overflow_count = overflow_count;
        summary.collision_count = quality.collision_count;
        summary.shrunk_count = shrunk_count;
        summary.worst_overlap_area = quality.summary.worst_overlap_area;
        summary.worst_overlap_rect = quality.summary.worst_overlap_rect;

        reports.push(crate::output::PageQualityReport {
            page_num,
            summary,
            issues,
        });
    }
    reports
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_vision_repair_if_needed(
    source_pdf: &[u8],
    translated_pdf: &mut Vec<u8>,
    overlay_pages: &[OverlayPage],
    page_translations: &mut HashMap<u32, Vec<String>>,
    options: &TranslateOptions,
    face: &Face<'_>,
    all_faces: &[&Face<'_>],
    global_body_fs: f32,
    min_fs: f32,
) -> Result<Option<CorrectionRound>> {
    if matches!(
        options.layout_repair_mode,
        LayoutRepairMode::Off | LayoutRepairMode::GeometryOnly
    ) {
        return Ok(None);
    }
    let Some(provider) = &options.vision_provider else {
        return Ok(None);
    };

    let mut pages_to_check = Vec::new();
    for overlay_page in overlay_pages {
        let Some(translations) = page_translations.get(&overlay_page.page_num) else {
            continue;
        };
        let issues =
            overlay_geometry_issues_json(overlay_page, translations, face, global_body_fs, min_fs);
        if matches!(options.layout_repair_mode, LayoutRepairMode::VisionAllPages)
            || issues
                .iter()
                .any(|v| v.get("severity").and_then(|s| s.as_str()) == Some("Major"))
        {
            pages_to_check.push((overlay_page.page_num, issues));
        }
    }

    if pages_to_check.is_empty() {
        return Ok(None);
    }

    let mut corrections = Vec::new();
    let mut pages_sent = 0usize;
    for (page_num, issues) in pages_to_check {
        let issues_json = serde_json::to_string_pretty(&issues).unwrap_or_else(|_| "[]".to_owned());
        let source_png = match rasterize_page_png(source_pdf, page_num, &options.rasterize).await {
            Ok(bytes) => bytes,
            Err(e) => {
                eprintln!("[harumi-ai] vision repair skipped source page {page_num}: {e}");
                continue;
            }
        };
        let translated_png =
            match rasterize_page_png(translated_pdf, page_num, &options.rasterize).await {
                Ok(bytes) => bytes,
                Err(e) => {
                    eprintln!("[harumi-ai] vision repair skipped translated page {page_num}: {e}");
                    continue;
                }
            };
        pages_sent += 1;
        match provider
            .repair_layout(VisionRepairRequest {
                page: page_num,
                source_png: &source_png,
                translated_png: &translated_png,
                geometry_issues_json: &issues_json,
                target_lang: &options.target_lang,
                source_lang: options.source_lang.as_deref(),
            })
            .await
        {
            Ok(mut page_corrections) => corrections.append(&mut page_corrections),
            Err(e) => eprintln!("[harumi-ai] vision repair failed on page {page_num}: {e}"),
        }
    }

    if corrections.is_empty() {
        return Ok(Some(CorrectionRound {
            round: 3,
            lines_sent_to_ai: 0,
            corrections_applied: 0,
            pages_with_problems: pages_sent,
        }));
    }

    for correction in &corrections {
        if let Some(texts) = page_translations.get_mut(&correction.page)
            && let Some(slot) = texts.get_mut(correction.id)
        {
            *slot = correction.text.clone();
        }
    }

    *translated_pdf = apply_overlay(
        source_pdf,
        overlay_pages,
        page_translations,
        options,
        face,
        all_faces,
        global_body_fs,
        min_fs,
    )?;

    Ok(Some(CorrectionRound {
        round: 3,
        lines_sent_to_ai: corrections.len(),
        corrections_applied: corrections.len(),
        pages_with_problems: pages_sent,
    }))
}

pub(super) fn overlay_geometry_issues_json(
    overlay_page: &OverlayPage,
    translations: &[String],
    face: &Face<'_>,
    global_body_fs: f32,
    min_fs: f32,
) -> Vec<serde_json::Value> {
    let mut reports = Vec::new();
    let mut boxes = Vec::new();
    let mut report_line_ids = Vec::new();

    for (line_idx, (line, trans_text)) in overlay_page
        .lines
        .iter()
        .zip(translations.iter())
        .enumerate()
    {
        let text = trans_text.trim();
        if text.is_empty() {
            continue;
        }
        let plan = plan_line(
            line,
            text,
            face,
            global_body_fs,
            min_fs,
            &OverflowStrategy::default(),
        );
        let avail_w = available_width(line);
        let text_w = measure_text_width(text, face, plan.desired);
        let overflow = plan.overflow;
        let placed_rect = plan.placed_rect(line);
        let image_overlap = overlay_page
            .image_bboxes
            .iter()
            .any(|img| rects_overlap(placed_rect, *img));

        let mut issues = Vec::new();
        if overflow {
            issues.push("text_overflow");
        }
        if image_overlap {
            issues.push("image_overlap");
        }
        if !issues.is_empty() {
            reports.push(serde_json::json!({
                "page": overlay_page.page_num,
                "id": line_idx,
                "role": format!("{:?}", line.region_role),
                "severity": if image_overlap { "Major" } else { "Moderate" },
                "issues": issues,
                "source_text": line.text,
                "translated_text": text,
                "placed_rect": placed_rect,
                "text_width_pt": text_w,
                "avail_width_pt": avail_w,
            }));
        }
        report_line_ids.push(line_idx);
        boxes.push(harumi::PlacedBox::new(placed_rect));
    }

    for collision in harumi::detect_collisions(&boxes) {
        let area_a = boxes
            .get(collision.index_a)
            .map(|b| b.rect[2] * b.rect[3])
            .unwrap_or(0.0);
        let area_b = boxes
            .get(collision.index_b)
            .map(|b| b.rect[2] * b.rect[3])
            .unwrap_or(0.0);
        let severity = harumi::collision_severity(collision.overlap_area, area_a, area_b);
        if matches!(severity, harumi::CollisionSeverity::Major) {
            let id = report_line_ids
                .get(collision.index_a)
                .copied()
                .unwrap_or(collision.index_a);
            reports.push(serde_json::json!({
                "page": overlay_page.page_num,
                "id": id,
                "severity": "Major",
                "issues": ["text_collision"],
                "overlap_rect": collision.overlap_rect,
                "overlap_area": collision.overlap_area,
            }));
        }
    }

    reports
}

/// Generate a debug overlay PDF with colored boxes for source, placed, and collision rects.
pub(super) fn build_debug_overlay_pdf(
    pdf_bytes: &[u8],
    overlay_pages: &[OverlayPage],
    _options: &TranslateOptions,
) -> Result<Vec<u8>> {
    use harumi::{PlacedBox, detect_collisions};

    let mut doc = harumi::Document::from_bytes(pdf_bytes)?;
    let blue: harumi::Color = harumi::Color::Rgb([0.2, 0.6, 1.0]);
    let red: harumi::Color = harumi::Color::Rgb([1.0, 0.1, 0.1]);

    for overlay_page in overlay_pages {
        let page_num = overlay_page.page_num;
        let mut page = doc.page(page_num)?;
        // Draw source bbox (blue outlines).
        for line in &overlay_page.lines {
            let r = [line.x, line.y, line.right - line.x, line.line_height];
            if r[2] > 0.0 && r[3] > 0.0 {
                page.add_rect_stroke(r, blue, 0.5, 1.0)?;
            }
        }
        // Compute placed boxes and draw collision rects.
        let boxes: Vec<PlacedBox> = overlay_page
            .lines
            .iter()
            .map(|line| {
                PlacedBox::new([
                    line.x,
                    line.y,
                    (line.right - line.x).max(1.0),
                    line.line_height,
                ])
            })
            .collect();
        let collisions = detect_collisions(&boxes);
        let mut seen = std::collections::HashSet::new();
        for col in &collisions {
            let key = (col.index_a, col.index_b);
            if seen.insert(key) {
                let r = col.overlap_rect;
                if r[2] > 0.0 && r[3] > 0.0 {
                    page.add_rect_stroke(r, red, 1.0, 1.0)?;
                }
            }
        }
    }
    doc.save_to_bytes().map_err(Into::into)
}
