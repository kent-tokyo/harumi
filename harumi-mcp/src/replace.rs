//! The `replace_text` tool.

use super::*;
use serde_json::json;
use std::collections::HashMap;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReplaceMode {
    Resubset,
    Preserve,
    NewFont,
    Wrap,
}

impl ReplaceMode {
    pub(super) fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "resubset" => Ok(ReplaceMode::Resubset),
            "preserve" => Ok(ReplaceMode::Preserve),
            "new_font" => Ok(ReplaceMode::NewFont),
            "wrap" => Ok(ReplaceMode::Wrap),
            invalid => Err(format!(
                "Invalid mode '{}': must be 'resubset', 'preserve', 'new_font', or 'wrap'",
                invalid
            )),
        }
    }

    pub(super) fn requires_font(&self) -> bool {
        matches!(
            self,
            ReplaceMode::Resubset | ReplaceMode::NewFont | ReplaceMode::Wrap
        )
    }

    pub(super) fn requires_font_embedding(&self) -> bool {
        matches!(self, ReplaceMode::NewFont)
    }

    pub(super) fn requires_font_validation(&self) -> bool {
        matches!(
            self,
            ReplaceMode::Resubset | ReplaceMode::Wrap | ReplaceMode::NewFont
        )
    }
}

pub(super) fn replace_mode_name(mode: ReplaceMode) -> &'static str {
    match mode {
        ReplaceMode::Resubset => "resubset",
        ReplaceMode::Preserve => "preserve",
        ReplaceMode::NewFont => "new_font",
        ReplaceMode::Wrap => "wrap",
    }
}

pub(super) fn replace_save_error(
    output_path: &str,
    mode: ReplaceMode,
    detail: &str,
) -> serde_json::Value {
    if matches!(mode, ReplaceMode::Resubset | ReplaceMode::Wrap)
        && detail.contains("CIDToGIDMap=Identity")
    {
        return error_response(
            "UNSUPPORTED_FONT_MAP",
            &format!(
                "Cannot replace text with mode '{}' for this PDF: {}. \
                 The PDF uses a non-Identity CIDToGIDMap, which harumi cannot resubset yet; \
                 retry with mode 'new_font' and a Unicode TTF font.",
                replace_mode_name(mode),
                detail
            ),
        );
    }

    error_response(
        "FILE_WRITE_ERROR",
        &format!("Cannot write PDF to '{}': {}", output_path, detail),
    )
}

pub(super) fn replace_text(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let pdf_path = get_required_string!(&params, "pdf_path");
    let output_path_str = get_required_string!(&params, "output_path");

    if let Err(e) = validate_output_path(output_path_str) {
        return e;
    }

    let replacements = match params.get("replacements").and_then(|p| p.as_array()) {
        Some(r) => r.clone(),
        None => {
            return error_response("INVALID_PARAMS", "Missing required parameter: replacements");
        }
    };

    if replacements.is_empty() {
        return error_response("INVALID_PARAMS", "replacements array cannot be empty");
    }

    let mode_str = params
        .get("mode")
        .and_then(|p| p.as_str())
        .unwrap_or("resubset");
    let mode = match ReplaceMode::from_str(mode_str) {
        Ok(m) => m,
        Err(e) => return error_response("INVALID_PARAMS", &e),
    };

    let line_height = params
        .get("line_height")
        .and_then(|p| p.as_f64())
        .unwrap_or(0.0) as f32;
    if !line_height.is_finite() || line_height < 0.0 {
        return error_response(
            "INVALID_PARAMS",
            "line_height must be a non-negative finite number",
        );
    }

    let strict = params
        .get("strict")
        .and_then(|p| p.as_bool())
        .unwrap_or(false);

    let pdf_bytes = match read_file_with_limit(pdf_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    // font_path is required for all modes except 'preserve'
    let font_bytes: Vec<u8> = if mode.requires_font() {
        let font_path = get_required_string!(&params, "font_path");
        match read_file_with_limit(font_path, MAX_FONT_SIZE) {
            Ok(b) => b,
            Err(e) => return e,
        }
    } else {
        Vec::new()
    };

    let mut doc = match harumi::Document::from_bytes(&pdf_bytes) {
        Ok(d) => d,
        Err(e) => return error_response("INVALID_PDF", &format!("Invalid PDF: {}", e)),
    };

    let doc_page_count = doc.page_count();
    if doc_page_count == 0 {
        return error_response("NO_PAGES", "PDF contains no pages");
    }

    let pages: Vec<u32> = match params.get("pages").and_then(|p| p.as_array()) {
        Some(pages_arr) => {
            let mut pages_list = Vec::new();
            for (idx, p) in pages_arr.iter().enumerate() {
                match p.as_u64() {
                    Some(page_num) => {
                        if page_num == 0 {
                            return error_response(
                                "INVALID_PARAMS",
                                &format!(
                                    "Invalid page number at index {}: must be >= 1 (1-indexed)",
                                    idx
                                ),
                            );
                        }
                        if let Err(e) = validate_page_in_bounds(
                            u32::try_from(page_num).unwrap_or(u32::MAX),
                            doc_page_count,
                            "pages",
                        ) {
                            return e;
                        }
                        pages_list.push(u32::try_from(page_num).unwrap_or(u32::MAX));
                    }
                    None => {
                        return error_response(
                            "INVALID_PARAMS",
                            &format!("pages[{}] is not a valid integer", idx),
                        );
                    }
                }
            }
            if pages_list.is_empty() {
                (1..=doc_page_count).collect()
            } else {
                pages_list
            }
        }
        None => (1..=doc_page_count).collect(),
    };

    let pages_count = pages.len();
    let mut total_replacements = 0;
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    let font = if mode.requires_font_embedding() {
        match doc.embed_font(&font_bytes) {
            Ok(f) => Some(f),
            Err(e) => {
                return error_response("FONT_ERROR", &format!("Cannot embed font: {}", e));
            }
        }
    } else {
        None
    };

    for page_num in &pages {
        // Extract fragments to determine actual font sizes for overflow calculation
        let page_fragments = doc.extract_text_runs(*page_num).unwrap_or_default();
        let fragment_map: HashMap<&str, &harumi::TextFragment> = page_fragments
            .iter()
            .map(|f| (f.text.as_str(), f))
            .collect();

        match doc.page(*page_num) {
            Ok(mut page) => {
                // Cache text width calculations to avoid redundant TTF parsing when same new_text
                // with same font_size appears multiple times in replacements on the same page.
                let mut width_cache: HashMap<(String, u32), Option<f32>> = HashMap::new();

                for (idx, replacement) in replacements.iter().enumerate() {
                    let old_text = match replacement.get("old_text").and_then(|p| p.as_str()) {
                        Some(t) => {
                            if t.is_empty() {
                                errors
                                    .push(format!("Replacement {}: old_text cannot be empty", idx));
                                continue;
                            }
                            // Normalize to NFC to ensure consistent matching
                            t.nfc().collect::<String>()
                        }
                        None => {
                            errors.push(format!("Replacement {}: missing old_text field", idx));
                            continue;
                        }
                    };

                    let new_text = match replacement.get("new_text").and_then(|p| p.as_str()) {
                        Some(t) => {
                            if t.is_empty() {
                                errors
                                    .push(format!("Replacement {}: new_text cannot be empty", idx));
                                continue;
                            }
                            // Normalize to NFC to support accented characters (é, è, ê, etc.)
                            t.nfc().collect::<String>()
                        }
                        None => {
                            errors.push(format!("Replacement {}: missing new_text field", idx));
                            continue;
                        }
                    };

                    let fragment = fragment_map.get(old_text.as_str());
                    let actual_font_size = fragment.map(|f| f.font_size).unwrap_or(12.0_f32);

                    if let Some(fragment) = fragment {
                        // Calculate new text width once per replacement (reuse for both overflow check and validation).
                        // Cache by (text, font_size) to avoid redundant TTF parsing when same text appears multiple times.
                        let font_size_bits = actual_font_size.to_bits();
                        let cache_key = (new_text.clone(), font_size_bits);
                        let new_text_width = if !font_bytes.is_empty() {
                            *width_cache.entry(cache_key).or_insert_with(|| {
                                harumi::calculate_text_width(
                                    &new_text,
                                    &font_bytes,
                                    actual_font_size,
                                )
                            })
                        } else {
                            None
                        };

                        if let Some(new_w) = new_text_width
                            && let Some(warning) = check_overflow(
                                fragment.width,
                                new_w,
                                &old_text,
                                &new_text,
                                *page_num,
                            )
                        {
                            warnings.push(warning);
                        }

                        // Pre-check only when the text was extracted on this page. Without this guard,
                        // multi-page translations validate every replacement on every page and produce
                        // noisy missing-glyph warnings for text that is not present on that page.
                        if mode.requires_font_validation()
                            && !font_bytes.is_empty()
                            && let Some(error) = validate_font_support(
                                &new_text,
                                &font_bytes,
                                actual_font_size,
                                *page_num,
                                idx,
                            )
                        {
                            errors.push(error);
                            continue;
                        }
                    }

                    let result = match mode {
                        ReplaceMode::Resubset => {
                            page.replace_text_resubset(&old_text, &new_text, &font_bytes)
                        }
                        ReplaceMode::Preserve => {
                            page.replace_text_preserve_font(&old_text, &new_text)
                        }
                        ReplaceMode::NewFont => match font {
                            Some(f) => page.replace_text(&old_text, &new_text, f),
                            None => {
                                errors.push("Font not embedded".to_string());
                                continue;
                            }
                        },
                        ReplaceMode::Wrap => {
                            // Wrap mode: use line_height, default to 1.2x font_size if not provided
                            let effective_line_height = if line_height > 0.0 {
                                line_height
                            } else {
                                actual_font_size * 1.2
                            };
                            page.replace_text_resubset_with_wrap(
                                &old_text,
                                &new_text,
                                &font_bytes,
                                effective_line_height,
                            )
                        }
                    };

                    match result {
                        Ok(count) => total_replacements += count,
                        Err(e) => {
                            errors.push(format!("Page {}, replacement {}: {}", page_num, idx, e))
                        }
                    }
                }
            }
            Err(e) => {
                errors.push(format!("Cannot access page {}: {}", page_num, e));
            }
        }
    }

    if strict && !errors.is_empty() {
        return error_response(
            "REPLACEMENT_ERROR",
            &format!(
                "Replacement failed with {} error(s); output was not written. First error: {}",
                errors.len(),
                errors[0]
            ),
        );
    }

    if let Err(e) = doc.save(output_path_str) {
        return replace_save_error(output_path_str, mode, &e.to_string());
    }

    let mut result = json!({
        "total_replacements": total_replacements,
        "pages_processed": pages_count,
        "output_path": output_path_str
    });

    // Combine errors and overflow warnings into a single warnings array
    let mut all_warnings = warnings;
    all_warnings.extend(errors);
    if !all_warnings.is_empty() {
        result["warnings"] = json!(all_warnings);
    }

    success_response(result)
}
