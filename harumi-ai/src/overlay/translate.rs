//! Extracting a document and translating its lines.

use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use futures::stream::{self, StreamExt};
use harumi::{Document, LayoutRegionRole};

use crate::{Error, Result, TranslateOptions, extractor};

use super::*;

/// Phases 1 and 2 shared between Overlay and InPlace modes.
/// Returns (overlay_pages, page_translations, global_body_fs).
///
/// When `options.skip_patterns` is non-empty, matching lines are kept
/// verbatim and excluded from the AI batch.  When `options.cache` is set,
/// cached translations are also resolved before the AI call; results from
/// the AI are stored back into the cache afterwards.
///
/// The returned `page_translations` Vec is positionally aligned with
/// `overlay_pages[i].lines` — i.e. `page_translations[page_num][j]` is
/// the translation of `overlay_pages[i].lines[j]`.
pub(crate) async fn extract_and_translate(
    pdf_bytes: &[u8],
    options: &TranslateOptions,
) -> Result<(Vec<OverlayPage>, HashMap<u32, Vec<String>>, f32)> {
    // ── Phase 1: Extract positioned lines ────────────────────────────────────
    let mut doc = Document::from_bytes(pdf_bytes)?;
    let mut overlay_pages = extract_overlay_pages(&mut doc, &options.font_size_policy)?;
    drop(doc);

    let global_body_fs = {
        let mut sizes: Vec<f32> = overlay_pages
            .iter()
            .filter(|p| !p.lines.is_empty())
            .map(|p| p.body_font_size)
            .collect();
        if sizes.is_empty() {
            12.0_f32
        } else {
            sizes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            sizes[sizes.len() / 2]
        }
    };

    // ── Pre-resolution: skip patterns + cache ────────────────────────────────
    // resolved: (page_num, line_idx) → pre-resolved translation text ("" for skip lines).
    // These entries are excluded from the AI batch.
    let mut resolved: HashMap<(u32, usize), String> = HashMap::new();
    // Track lines that must be completely untouched (no white rect, no text placement).
    let mut skip_line_set: std::collections::HashSet<(u32, usize)> =
        std::collections::HashSet::new();

    // 1. Skip patterns (compiled once; invalid regexes are silently ignored).
    //    Matched lines are fully skipped (is_skip=true, empty translation).
    let skip_regexes: Vec<regex::Regex> = options
        .skip_patterns
        .iter()
        .filter_map(|p| regex::Regex::new(p).ok())
        .collect();
    if !skip_regexes.is_empty() {
        for op in &overlay_pages {
            for (idx, line) in op.lines.iter().enumerate() {
                let text = line.text.trim();
                if !text.is_empty() && skip_regexes.iter().any(|re| re.is_match(text)) {
                    // Store "" so apply_overlay skips text placement.
                    resolved.insert((op.page_num, idx), String::new());
                    skip_line_set.insert((op.page_num, idx));
                }
            }
        }
    }

    // 2. Translation cache (lock briefly, not across .await).
    //    Cache keys are namespaced by target_lang to prevent cross-language hits
    //    when the same Arc<Mutex<TranslationCache>> is reused across translation calls.
    let mut cache_hits = 0usize;
    let mut cache_misses = 0usize;
    if let Some(cache_arc) = &options.cache {
        let mut cache = cache_arc.lock().await;
        for op in &overlay_pages {
            for (idx, line) in op.lines.iter().enumerate() {
                if resolved.contains_key(&(op.page_num, idx)) {
                    continue;
                }
                let raw_key = line.text.trim();
                if raw_key.is_empty() {
                    continue;
                }
                // Namespace by target_lang (NUL separator avoids collisions).
                let ns_key = format!("{}\x00{raw_key}", options.target_lang);
                if let Some(t) = cache.get(&ns_key) {
                    resolved.insert((op.page_num, idx), t.to_owned());
                    cache_hits += 1;
                } else {
                    cache_misses += 1;
                }
            }
        }
        // mutex released here — not held across the AI call below
    }
    if cache_hits + cache_misses > 0 {
        eprintln!(
            "[harumi-ai] Cache: {} hits, {} misses ({:.0}% saved)",
            cache_hits,
            cache_misses,
            cache_hits as f64 / (cache_hits + cache_misses) as f64 * 100.0
        );
    }

    // 3. is_skip: skip-pattern lines, HeaderFooter, and math lines.
    //    All marked lines get is_skip=true so apply_overlay omits white rects AND
    //    text placement, leaving the original PDF content completely untouched.
    for op in &mut overlay_pages {
        for (idx, line) in op.lines.iter_mut().enumerate() {
            // Skip-pattern lines (step 1) are already in skip_line_set.
            if skip_line_set.contains(&(op.page_num, idx)) {
                line.is_skip = true;
                continue;
            }
            // Cache-hit lines (step 2): not is_skip — they need white rect + translated text.
            if resolved.contains_key(&(op.page_num, idx)) {
                continue;
            }

            let is_header_footer_skip =
                options.skip_header_footer && line.region_role == LayoutRegionRole::HeaderFooter;
            let is_math_skip = options.auto_skip_math && text_is_primarily_math(line.text.trim());

            if is_math_skip {
                // Sanitize before logging: replace control chars to prevent terminal injection.
                let safe_text: String = line
                    .text
                    .chars()
                    .take(40)
                    .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
                    .collect();
                eprintln!(
                    "[harumi-ai] auto_skip_math: p{} {:?}",
                    op.page_num, safe_text
                );
            }

            if is_header_footer_skip || is_math_skip {
                line.is_skip = true;
                resolved.insert((op.page_num, idx), String::new());
            }
        }
    }

    // ── Phase 2: Translate (only non-resolved blocks) ────────────────────────
    // Build filtered page_contents; pages where every block is resolved are
    // omitted entirely so we don't send empty batches to the AI.
    let page_contents: Vec<extractor::PageContent> = overlay_pages
        .iter()
        .filter_map(|op| {
            let blocks: Vec<extractor::Block> = op
                .lines
                .iter()
                .enumerate()
                .filter(|(idx, _)| !resolved.contains_key(&(op.page_num, *idx)))
                .map(|(id, line)| extractor::Block {
                    id,
                    block_type: "paragraph".to_owned(),
                    text: line.text.clone(),
                })
                .collect();
            if blocks.is_empty() {
                None
            } else {
                Some(extractor::PageContent {
                    page_num: op.page_num,
                    size: (0.0, 0.0),
                    blocks,
                })
            }
        })
        .collect();

    // ai_results: page_num → { line_idx → translated_text }
    let mut ai_results: HashMap<u32, HashMap<usize, String>> = HashMap::new();

    if !page_contents.is_empty() {
        let translator = Arc::clone(&options.translator);
        let target_lang = options.target_lang.clone();
        let source_lang = options.source_lang.clone();
        let batch_size = options.pages_per_batch;
        let batches: Vec<Vec<extractor::PageContent>> = page_contents
            .chunks(batch_size)
            .map(<[_]>::to_vec)
            .collect();
        let total_pages = overlay_pages.len() as u32;
        let done_pages = Arc::new(AtomicU32::new(0));

        let results: Vec<(u32, Vec<(usize, String)>)> = stream::iter(batches)
            .map(|batch| {
                let translator = Arc::clone(&translator);
                let target = target_lang.clone();
                let src = source_lang.clone();
                let batch_len = batch.len() as u32;
                let done_pages = Arc::clone(&done_pages);
                let progress = options.progress_fn.clone();
                async move {
                    let batch_json = extractor::pages_to_json(&batch)?;
                    let results = translator
                        .translate(&[batch_json], &target, src.as_deref())
                        .await?;
                    let json = results.into_iter().next().ok_or_else(|| {
                        Error::Translator("translator returned empty result".into())
                    })?;
                    let page_block_lists = extractor::json_to_translated_pages(&json)?;

                    let completed = done_pages.fetch_add(batch_len, Ordering::Relaxed) + batch_len;
                    if let Some(f) = &progress {
                        f(completed.min(total_pages), total_pages);
                    }

                    // Return (id, text) pairs to preserve line-index information.
                    let out: Vec<(u32, Vec<(usize, String)>)> = batch
                        .iter()
                        .zip(page_block_lists.iter().chain(std::iter::repeat(&vec![])))
                        .map(|(orig, t_blocks)| {
                            let pairs: Vec<(usize, String)> = t_blocks
                                .iter()
                                .filter_map(|tb| {
                                    orig.blocks
                                        .iter()
                                        .find(|b| b.id == tb.id)
                                        .map(|b| (b.id, tb.text.clone()))
                                })
                                .collect();
                            (orig.page_num, pairs)
                        })
                        .collect();

                    Ok::<Vec<(u32, Vec<(usize, String)>)>, Error>(out)
                }
            })
            .buffered(options.concurrency)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect();

        for (page_num, pairs) in results {
            ai_results.insert(page_num, pairs.into_iter().collect());
        }
    }

    // Store AI translations back into the cache (brief lock, not across .await).
    // Keys are namespaced by target_lang (same scheme as the lookup above).
    if let Some(cache_arc) = &options.cache {
        let mut cache = cache_arc.lock().await;
        for op in &overlay_pages {
            if let Some(id_map) = ai_results.get(&op.page_num) {
                for (id, translated) in id_map {
                    if let Some(line) = op.lines.get(*id) {
                        let raw_key = line.text.trim();
                        let ns_key = format!("{}\x00{raw_key}", options.target_lang);
                        cache.insert(ns_key, translated.clone());
                    }
                }
            }
        }
    }

    // ── Merge: build positional Vec<String> per page ─────────────────────────
    // Priority: resolved (skip/cache) → AI result → empty string (with warning).
    // Empty string means: no white rect, no text placement (original preserved).
    // Previously this fell back to original source text, which silently embedded
    // untranslated content in the output PDF when the AI dropped a block.
    let mut page_translations: HashMap<u32, Vec<String>> = HashMap::new();
    for op in &overlay_pages {
        let ai_map = ai_results.get(&op.page_num);
        let texts: Vec<String> = (0..op.lines.len())
            .map(|idx| {
                if let Some(t) = resolved.get(&(op.page_num, idx)) {
                    t.clone()
                } else if let Some(t) = ai_map.and_then(|m| m.get(&idx)) {
                    t.clone()
                } else {
                    // AI dropped this block. Use empty string so the original is
                    // left uncovered rather than silently embedding source text.
                    eprintln!(
                        "[harumi-ai] AI dropped block p{}:{idx} — original left in place",
                        op.page_num
                    );
                    String::new()
                }
            })
            .collect();
        page_translations.insert(op.page_num, texts);
    }

    // ── Mojibake rejection pass ───────────────────────────────────────────────
    // Scan merged translations for garbled output. Detected entries are cleared
    // (empty string = leave original in place) and logged.
    for op in &overlay_pages {
        if let Some(texts) = page_translations.get_mut(&op.page_num) {
            for (idx, text) in texts.iter_mut().enumerate() {
                if !text.is_empty() && crate::repair::is_likely_mojibake(text) {
                    let safe: String = op
                        .lines
                        .get(idx)
                        .map(|l| {
                            l.text
                                .chars()
                                .take(40)
                                .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
                                .collect()
                        })
                        .unwrap_or_default();
                    eprintln!(
                        "[harumi-ai] Mojibake detected p{}:{idx} ({safe:?}) — original preserved",
                        op.page_num
                    );
                    *text = String::new();
                }
            }
        }
    }

    Ok((overlay_pages, page_translations, global_body_fs))
}
