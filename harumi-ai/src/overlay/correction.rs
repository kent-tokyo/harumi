//! AI correction rounds for the placed layout.

use std::collections::HashMap;
use std::sync::Arc;

use harumi::Face;
use harumi::LayoutRegionRole;

use crate::{
    Error, OverflowStrategy, Result, output::CorrectionRound, prompts::layout_correction_prompt,
};

use super::*;

/// Describes a single placed line for AI evaluation.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct PlacedLineReport {
    pub(super) id: usize,
    pub(super) page: u32,
    pub(super) original_text: String,
    pub(super) translated_text: String,
    pub(super) font_size: f32,
    pub(super) text_width_pt: f32,
    pub(super) avail_width_pt: f32,
    pub(super) overflow: bool,
    pub(super) role: String,
    pub(super) issues: Vec<String>,
    pub(super) severity: String,
}

#[derive(serde::Deserialize)]
pub(super) struct CorrectionResponse {
    pub(super) corrections: Vec<Correction>,
}

#[derive(serde::Deserialize)]
pub(super) struct Correction {
    pub(super) id: usize,
    pub(super) page: u32,
    pub(super) text: String,
}

/// Parse an AI correction response and return a `(page, id) → corrected_text` map.
pub(super) fn parse_correction_response(raw: &str) -> Result<HashMap<(u32, usize), String>> {
    let json_str = {
        let s = raw.trim();
        let s = s.strip_prefix("```json").unwrap_or(s);
        let s = s.strip_prefix("```").unwrap_or(s);
        let s = s.strip_suffix("```").unwrap_or(s);
        s.trim()
    };
    let resp: CorrectionResponse = serde_json::from_str(json_str).map_err(|e| {
        Error::Translator(format!("AI correction JSON invalid: {e}. Raw: {json_str}"))
    })?;
    Ok(resp
        .corrections
        .into_iter()
        .map(|c| ((c.page, c.id), c.text))
        .collect())
}

/// Multi-pass AI correction loop.
///
/// Each round identifies overflow lines AND lines involved in Moderate/Major
/// collisions, sends them to the AI for shortening, and records the changes.
/// Returns the correction rounds log and a per-page collision summary.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_correction_loop(
    overlay_pages: &[OverlayPage],
    page_translations: &mut HashMap<u32, Vec<String>>,
    face: &Face<'_>,
    min_fs: f32,
    global_body_fs: f32,
    translator: &Arc<dyn crate::Translator>,
    target_lang: &str,
    source_lang: Option<&str>,
    max_rounds: usize,
) -> Result<Vec<CorrectionRound>> {
    let mut rounds = Vec::new();

    for round in 1..=max_rounds {
        // Build placed boxes and reports for this iteration.
        let mut all_reports: Vec<PlacedLineReport> = Vec::new();

        // Compute placed boxes per page for collision detection.
        let mut page_boxes: HashMap<u32, Vec<harumi::PlacedBox>> = HashMap::new();
        let mut page_line_map: HashMap<u32, Vec<usize>> = HashMap::new(); // page → report indices

        for overlay_page in overlay_pages {
            let page_num = overlay_page.page_num;
            let Some(translations) = page_translations.get(&page_num) else {
                continue;
            };
            let mut boxes: Vec<harumi::PlacedBox> = Vec::new();
            let mut line_indices: Vec<usize> = Vec::new();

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
                let actual_fs = plan.font_size;
                let overflow = plan.overflow;
                let placed_rect = plan.placed_rect(line);
                let image_overlap = overlay_page
                    .image_bboxes
                    .iter()
                    .any(|img| rects_overlap(placed_rect, *img));
                let mut issues = Vec::new();
                if image_overlap {
                    issues.push("image_overlap:Major".to_owned());
                }
                let severity = if image_overlap
                    || line.region_role == LayoutRegionRole::RightValue && overflow
                {
                    "Major"
                } else if overflow {
                    "Moderate"
                } else {
                    "Minor"
                };
                let start_report_idx = all_reports.len();
                line_indices.push(start_report_idx);
                boxes.push(harumi::PlacedBox::new(placed_rect));

                all_reports.push(PlacedLineReport {
                    id: line_idx,
                    page: page_num,
                    original_text: line.text.clone(),
                    translated_text: text.to_owned(),
                    font_size: actual_fs,
                    text_width_pt: text_w,
                    avail_width_pt: avail_w,
                    overflow,
                    role: format!("{:?}", line.region_role),
                    issues,
                    severity: severity.to_owned(),
                });
            }
            page_boxes.insert(page_num, boxes);
            page_line_map.insert(page_num, line_indices);
        }

        // Detect and classify collisions; mark involved lines as problems.
        let mut problem_report_ids: std::collections::HashMap<(u32, usize), Vec<String>> =
            std::collections::HashMap::new();
        for (page_num, boxes) in &page_boxes {
            let collisions = harumi::detect_collisions(boxes);
            for col in &collisions {
                let area_a = boxes
                    .get(col.index_a)
                    .map(|b| b.rect[2] * b.rect[3])
                    .unwrap_or(0.0);
                let area_b = boxes
                    .get(col.index_b)
                    .map(|b| b.rect[2] * b.rect[3])
                    .unwrap_or(0.0);
                let sev = harumi::collision_severity(col.overlap_area, area_a, area_b);
                if matches!(
                    sev,
                    harumi::CollisionSeverity::Moderate | harumi::CollisionSeverity::Major
                ) {
                    // Map box indices back to report indices.
                    if let Some(line_indices) = page_line_map.get(page_num) {
                        if let Some(&report_idx_a) = line_indices.get(col.index_a)
                            && report_idx_a < all_reports.len()
                        {
                            problem_report_ids
                                .entry((*page_num, all_reports[report_idx_a].id))
                                .or_default()
                                .push(format!("text_collision:{sev:?}"));
                        }
                        if let Some(&report_idx_b) = line_indices.get(col.index_b)
                            && report_idx_b < all_reports.len()
                        {
                            problem_report_ids
                                .entry((*page_num, all_reports[report_idx_b].id))
                                .or_default()
                                .push(format!("text_collision:{sev:?}"));
                        }
                    }
                }
            }
        }

        // Collect all problem lines (overflow OR collision-involved).
        let problems: Vec<serde_json::Value> = all_reports
            .iter()
            .filter(|r| {
                r.overflow
                    || problem_report_ids.contains_key(&(r.page, r.id))
                    || r.issues.iter().any(|i| i.starts_with("image_overlap"))
            })
            .filter(|r| {
                round == 1
                    || r.severity == "Major"
                    || problem_report_ids
                        .get(&(r.page, r.id))
                        .is_some_and(|issues| issues.iter().any(|i| i.contains("Major")))
            })
            .map(|r| {
                let mut issues = r.issues.clone();
                if r.overflow {
                    issues.push("text_overflow".to_owned());
                }
                if let Some(extra) = problem_report_ids.get(&(r.page, r.id)) {
                    issues.extend(extra.clone());
                }
                serde_json::json!({
                    "id": r.id,
                    "page": r.page,
                    "role": r.role,
                    "severity": r.severity,
                    "issues": issues,
                    "original_text": r.original_text,
                    "translated_text": r.translated_text,
                    "font_size": r.font_size,
                    "text_width_pt": r.text_width_pt,
                    "avail_width_pt": r.avail_width_pt,
                })
            })
            .collect();

        if problems.is_empty() {
            eprintln!("[harumi-ai] Round {round}: no problems found — stopping early");
            break;
        }

        let pages_with_problems = {
            let mut pages: std::collections::HashSet<u32> = std::collections::HashSet::new();
            for r in &problems {
                if let Some(page) = r.get("page").and_then(|v| v.as_u64()) {
                    pages.insert(page as u32);
                }
            }
            pages.len()
        };

        eprintln!(
            "[harumi-ai] Round {round}: {} problems ({} overflow, {} collision) on {} pages",
            problems.len(),
            problems
                .iter()
                .filter(|r| r
                    .get("issues")
                    .and_then(|v| v.as_array())
                    .is_some_and(|a| { a.iter().any(|v| v.as_str() == Some("text_overflow")) }))
                .count(),
            problem_report_ids.len(),
            pages_with_problems,
        );

        // Ask AI to shorten problem lines.
        let prompt = layout_correction_prompt(
            target_lang,
            source_lang,
            &serde_json::to_string_pretty(&problems)
                .map_err(|e| Error::Translator(e.to_string()))?,
        );
        let raw_results = translator
            .translate(&[prompt], target_lang, source_lang)
            .await?;
        let raw = raw_results
            .into_iter()
            .next()
            .ok_or_else(|| Error::Translator("AI returned empty correction response".into()))?;

        let corrections = match parse_correction_response(&raw) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[harumi-ai] Round {round}: correction parse failed: {e}");
                rounds.push(CorrectionRound {
                    round,
                    lines_sent_to_ai: problems.len(),
                    corrections_applied: 0,
                    pages_with_problems,
                });
                break;
            }
        };
        let corrections_applied = corrections.len();

        // Apply corrections.
        for ((page_num, line_id), corrected_text) in &corrections {
            if let Some(texts) = page_translations.get_mut(page_num)
                && let Some(slot) = texts.get_mut(*line_id)
            {
                *slot = corrected_text.clone();
            }
        }

        rounds.push(CorrectionRound {
            round,
            lines_sent_to_ai: problems.len(),
            corrections_applied,
            pages_with_problems,
        });

        if corrections_applied == 0 {
            eprintln!("[harumi-ai] Round {round}: AI returned no corrections — stopping");
            break;
        }
    }

    Ok(rounds)
}

/// True when two axis-aligned bounding boxes overlap (non-zero intersection area).
/// Each rect is `[x, y, width, height]` in PDF points (bottom-left origin).
pub(super) fn rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    let a_right = a[0] + a[2];
    let a_top = a[1] + a[3];
    let b_right = b[0] + b[2];
    let b_top = b[1] + b[3];
    a[0] < b_right && a_right > b[0] && a[1] < b_top && a_top > b[1]
}
