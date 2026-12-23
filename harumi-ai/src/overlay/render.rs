//! Writing the translated PDF.

use std::collections::HashMap;
use std::sync::Arc;

use harumi::Face;
use harumi::{Document, FontHandle};

use crate::{
    Error, Result, TranslateOptions,
    layout_repair::LayoutRepairMode,
    output::{TranslateOutput, TranslateQuality},
};

use super::*;

/// Full overlay translation returning structured [`TranslateOutput`] (v0.2.0+).
pub async fn translate_pdf_overlay_full(
    pdf_bytes: &[u8],
    options: TranslateOptions,
) -> Result<TranslateOutput> {
    let (overlay_pages, mut page_translations, global_body_fs) =
        extract_and_translate(pdf_bytes, &options).await?;

    let face = Face::parse(&options.font, 0).map_err(|e| Error::FontParse(e.to_string()))?;

    let fallback_faces: Vec<Face<'_>> = options
        .font_fallbacks
        .iter()
        .filter_map(|b| Face::parse(b, 0).ok())
        .collect();
    let all_faces: Vec<&Face<'_>> = std::iter::once(&face)
        .chain(fallback_faces.iter())
        .collect();

    let min_fs = options.overflow.min_font_size();
    let translator = Arc::clone(&options.translator);
    let target_lang = options.target_lang.clone();
    let source_lang = options.source_lang.clone();

    // ── Phase 3: Multi-pass AI correction loop ────────────────────────────────
    let correction_rounds = if options.max_correction_rounds > 0
        && !matches!(options.layout_repair_mode, LayoutRepairMode::Off)
    {
        run_correction_loop(
            &overlay_pages,
            &mut page_translations,
            &face,
            min_fs,
            global_body_fs,
            &translator,
            &target_lang,
            source_lang.as_deref(),
            options.max_correction_rounds.min(2),
        )
        .await?
    } else {
        vec![]
    };

    // ── Phase 4: Apply overlay to original PDF ────────────────────────────────
    let mut pdf_bytes_out = apply_overlay(
        pdf_bytes,
        &overlay_pages,
        &page_translations,
        &options,
        &face,
        &all_faces,
        global_body_fs,
        min_fs,
    )?;

    let vision_round = run_vision_repair_if_needed(
        pdf_bytes,
        &mut pdf_bytes_out,
        &overlay_pages,
        &mut page_translations,
        &options,
        &face,
        &all_faces,
        global_body_fs,
        min_fs,
    )
    .await?;
    let mut correction_rounds = correction_rounds;
    if let Some(round) = vision_round {
        correction_rounds.push(round);
    }

    // ── Phase 5: Compute per-page quality summaries ───────────────────────────
    let page_reports = compute_page_quality(
        pdf_bytes,
        &overlay_pages,
        &page_translations,
        &face,
        global_body_fs,
        min_fs,
    );

    let debug_out = if options.debug.overlay_pdf || options.debug.correction_history {
        let debug_overlay = if options.debug.overlay_pdf {
            match build_debug_overlay_pdf(pdf_bytes, &overlay_pages, &options) {
                Ok(b) => Some(b),
                Err(e) => {
                    eprintln!("[harumi-ai] debug overlay PDF failed: {e}");
                    None
                }
            }
        } else {
            None
        };
        let history = if options.debug.correction_history {
            correction_rounds.clone()
        } else {
            vec![]
        };
        Some(crate::output::DebugArtifacts {
            layout_report_json: None,
            collision_report_json: None,
            debug_overlay_pdf: debug_overlay,
            correction_history: history,
        })
    } else {
        None
    };

    Ok(TranslateOutput {
        pdf_bytes: pdf_bytes_out,
        quality: TranslateQuality {
            pages: page_reports,
            overall: crate::quality::QualityResult::Pass, // re-evaluated in translate_pdf
            correction_rounds: correction_rounds.len(),
            mode_used: crate::TranslationMode::Overlay,
            fallback_reason: None,
        },
        debug: debug_out,
    })
}

/// Phase 4 helper: apply the overlay to the original PDF and return PDF bytes.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_overlay(
    pdf_bytes: &[u8],
    overlay_pages: &[OverlayPage],
    page_translations: &HashMap<u32, Vec<String>>,
    options: &TranslateOptions,
    face: &Face<'_>,
    all_faces: &[&Face<'_>],
    global_body_fs: f32,
    min_fs: f32,
) -> Result<Vec<u8>> {
    // ── Phase 4: Apply overlay to original PDF ────────────────────────────────
    let mut doc = Document::from_bytes(pdf_bytes)?;
    // Embed primary font; fallback fonts are embedded lazily on first use.
    let primary_font = doc.embed_font(&options.font)?;
    let mut font_handles: Vec<Option<FontHandle>> = std::iter::once(Some(primary_font))
        .chain(std::iter::repeat_n(None, options.font_fallbacks.len()))
        .collect();

    let cover_color = options.cover_color.unwrap_or([1.0, 1.0, 1.0]);

    // Compute descender depth from the actual font (once, reused per line).
    let descender_ratio = (-face.descender() as f32 / face.units_per_em() as f32).clamp(0.05, 0.35);

    for overlay_page in overlay_pages {
        let page_num = overlay_page.page_num;
        let translated_texts = page_translations.get(&page_num);

        // First pass: cover rectangles over original text.
        // Lines with is_skip = true are left untouched (no coverage, no translation).
        // Lines that overlap an Image XObject are also left uncovered so the image
        // (logo, watermark, etc.) remains visible beneath the translated text.
        for &rect in &overlay_page.invisible_rects {
            doc.page(page_num)?.add_rect(rect, cover_color, 1.0)?;
        }
        for (line_index, line) in overlay_page.lines.iter().enumerate() {
            if line.is_skip || !has_translation(translated_texts, line_index) {
                continue;
            }
            let rect = cover_rect(line, global_body_fs, descender_ratio);
            // Skip white rect if the line overlaps an image region.
            let line_rect = if rotation_is_vertical(line.rotation_degrees) {
                line.source_rect
            } else {
                rect
            };
            if overlay_page
                .image_bboxes
                .iter()
                .any(|img| rects_overlap(line_rect, *img))
            {
                continue;
            }
            doc.page(page_num)?.add_rect(rect, cover_color, 1.0)?;
        }

        // Second pass: translated (and corrected) text.
        if let Some(translations) = translated_texts {
            for (line, trans_text) in overlay_page.lines.iter().zip(translations.iter()) {
                let text = trans_text.trim();
                if text.is_empty() {
                    continue;
                }
                let missing = uncovered_chars(text, all_faces);
                if !missing.is_empty() {
                    let codepoints = missing
                        .iter()
                        .map(|ch| format!("U+{:04X}", *ch as u32))
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(harumi::Error::InvalidInput(format!(
                        "translated text contains characters unavailable in the configured fonts: {codepoints}; add a font fallback"
                    ))
                    .into());
                }
                let plan = plan_line(line, text, face, global_body_fs, min_fs, &options.overflow);
                draw_plan(
                    &mut doc,
                    page_num,
                    line,
                    &plan,
                    all_faces,
                    &mut font_handles,
                    &options.font_fallbacks,
                )?;
            }
        }
    }

    doc.save_to_bytes().map_err(Into::into)
}

/// Produce a bilingual PDF where each original page is followed by its
/// translated version.
///
/// Output page order: `[orig_1, trans_1, orig_2, trans_2, …, orig_n, trans_n]`.
pub async fn translate_pdf_bilingual_full(
    pdf_bytes: &[u8],
    options: TranslateOptions,
) -> Result<crate::output::TranslateOutput> {
    use crate::output::{TranslateOutput, TranslateQuality};
    use crate::pdf_translator::TranslationMode;

    // Step 1: Translate with Overlay to get translated bytes + quality data.
    let mut overlay_opts = options;
    overlay_opts.mode = TranslationMode::Overlay;
    let translated = translate_pdf_overlay_full(pdf_bytes, overlay_opts).await?;

    // Step 2: Load original and translated documents, then interleave pages.
    // After merge_from: pages 1..=n are original, pages n+1..=2n are translated.
    let mut combined = Document::from_bytes(pdf_bytes)?;
    let trans_doc = Document::from_bytes(&translated.pdf_bytes)?;
    let n = combined.page_count();

    combined.merge_from(trans_doc)?;

    // Reorder to [orig_1, trans_1, orig_2, trans_2, ..., orig_n, trans_n].
    let order: Vec<u32> = (1..=n).flat_map(|i| [i, i + n]).collect();
    combined.reorder_pages(&order)?;

    Ok(TranslateOutput {
        pdf_bytes: combined.save_to_bytes()?,
        quality: TranslateQuality {
            pages: translated.quality.pages,
            overall: translated.quality.overall,
            correction_rounds: translated.quality.correction_rounds,
            mode_used: TranslationMode::Bilingual,
            fallback_reason: None,
        },
        debug: None,
    })
}
