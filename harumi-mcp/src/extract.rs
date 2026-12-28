//! Tools that read a PDF.

use super::*;
use serde_json::json;

pub(super) fn map_runs_to_fragments(runs: Vec<harumi::TextFragment>) -> Vec<serde_json::Value> {
    runs.into_iter()
        .map(|r| {
            // Validate width/height are within reasonable bounds
            let width = r.width.abs().min(MAX_COORDINATE);
            let height = r.height.abs().min(MAX_COORDINATE);
            json!({
                "text": r.text,
                "x": r.x,
                "y": r.y,
                "width": width,
                "height": height,
                "font_size": r.font_size,
                "font_name": r.font_name
            })
        })
        .collect()
}

pub(super) fn extract_text(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let pdf_path = get_required_string!(&params, "pdf_path");

    let page = match params.get("page").and_then(|p| p.as_u64()) {
        Some(p) => {
            if p == 0 {
                return error_response("INVALID_PARAMS", "Page number must be >= 1 (1-indexed)");
            }
            u32::try_from(p).unwrap_or(u32::MAX)
        }
        None => return error_response("INVALID_PARAMS", "Missing required parameter: page"),
    };

    let pdf_bytes = match read_file_with_limit(pdf_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let doc = match harumi::Document::from_bytes(&pdf_bytes) {
        Ok(d) => d,
        Err(e) => return error_response("INVALID_PDF", &format!("Invalid PDF: {}", e)),
    };

    if doc.page_count() == 0 {
        return error_response("NO_PAGES", "PDF contains no pages");
    }

    if let Err(e) = validate_page_in_bounds(page, doc.page_count(), "page") {
        return e;
    }

    let runs = match doc.extract_text_runs(page) {
        Ok(r) => r,
        Err(e) => {
            return error_response(
                "EXTRACTION_ERROR",
                &format!("Cannot extract text from page {}: {}", page, e),
            );
        }
    };

    let fragments = map_runs_to_fragments(runs);

    success_response(json!({"fragments": fragments}))
}

pub(super) fn extract_all_pages(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let pdf_path = get_required_string!(&params, "pdf_path");

    let pdf_bytes = match read_file_with_limit(pdf_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let doc = match harumi::Document::from_bytes(&pdf_bytes) {
        Ok(d) => d,
        Err(e) => return error_response("INVALID_PDF", &format!("Invalid PDF: {}", e)),
    };

    let page_count = doc.page_count();
    if page_count == 0 {
        return error_response("NO_PAGES", "PDF contains no pages");
    }

    let mut all_pages = Vec::new();
    let mut page_errors = Vec::new();

    for page_num in 1..=page_count {
        match doc.extract_text_runs(page_num) {
            Ok(runs) => {
                let fragments = map_runs_to_fragments(runs);
                all_pages.push(json!({
                    "page": page_num,
                    "fragments": fragments
                }));
            }
            Err(e) => {
                page_errors.push(format!("Page {}: {}", page_num, e));
            }
        }
    }

    let mut result = json!({
        "pages": all_pages,
        "page_count": page_count,
        "extracted_pages": all_pages.len()
    });

    if !page_errors.is_empty() {
        result["warnings"] = json!(page_errors);
    }

    success_response(result)
}

pub(super) fn extract_text_structured(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let pdf_path = get_required_string!(&params, "pdf_path");

    let page = match params.get("page").and_then(|p| p.as_u64()) {
        Some(p) => {
            if p == 0 {
                return error_response("INVALID_PARAMS", "Page number must be >= 1 (1-indexed)");
            }
            u32::try_from(p).unwrap_or(u32::MAX)
        }
        None => return error_response("INVALID_PARAMS", "Missing required parameter: page"),
    };

    let as_markdown = params
        .get("markdown")
        .and_then(|p| p.as_bool())
        .unwrap_or(false);

    let pdf_bytes = match read_file_with_limit(pdf_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let doc = match harumi::Document::from_bytes(&pdf_bytes) {
        Ok(d) => d,
        Err(e) => return error_response("INVALID_PDF", &format!("Invalid PDF: {}", e)),
    };

    if doc.page_count() == 0 {
        return error_response("NO_PAGES", "PDF contains no pages");
    }

    if let Err(e) = validate_page_in_bounds(page, doc.page_count(), "page") {
        return e;
    }

    if as_markdown {
        match doc.extract_as_markdown(page) {
            Ok(markdown) => success_response(json!({"markdown": markdown})),
            Err(e) => error_response(
                "EXTRACTION_ERROR",
                &format!("Cannot extract markdown from page {}: {}", page, e),
            ),
        }
    } else {
        match doc.extract_text_chunks(page) {
            Ok(chunks) => {
                let chunk_data: Vec<_> = chunks
                    .into_iter()
                    .map(|chunk| {
                        let chunk_type_str = match &chunk.chunk_type {
                            harumi::ChunkType::Heading(level) => format!("h{}", level),
                            harumi::ChunkType::Paragraph => "paragraph".to_string(),
                            _ => "unknown".to_string(),
                        };
                        json!({
                            "text": chunk.text,
                            "type": chunk_type_str,
                            "bbox": chunk.bbox,
                            "avg_font_size": chunk.avg_font_size
                        })
                    })
                    .collect();
                success_response(json!({"chunks": chunk_data}))
            }
            Err(e) => error_response(
                "EXTRACTION_ERROR",
                &format!("Cannot extract chunks from page {}: {}", page, e),
            ),
        }
    }
}

pub(super) fn to_markdown(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let pdf_path = get_required_string!(&params, "pdf_path");

    let pdf_bytes = match read_file_with_limit(pdf_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let doc = match harumi::Document::from_bytes(&pdf_bytes) {
        Ok(d) => d,
        Err(e) => return error_response("INVALID_PDF", &format!("Invalid PDF: {}", e)),
    };

    if doc.page_count() == 0 {
        return error_response("NO_PAGES", "PDF contains no pages");
    }

    match doc.extract_all_as_markdown() {
        Ok(markdown) => success_response(json!({
            "markdown": markdown,
            "page_count": doc.page_count()
        })),
        Err(e) => error_response(
            "EXTRACTION_ERROR",
            &format!("Cannot extract markdown: {}", e),
        ),
    }
}

pub(super) fn page_info(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let pdf_path = get_required_string!(&params, "pdf_path");

    let pdf_bytes = match read_file_with_limit(pdf_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let mut doc = match harumi::Document::from_bytes(&pdf_bytes) {
        Ok(d) => d,
        Err(e) => return error_response("INVALID_PDF", &format!("Invalid PDF: {}", e)),
    };

    let page_count = doc.page_count();

    if page_count == 0 {
        return success_response(json!({
            "page_count": 0,
            "pages": []
        }));
    }

    let mut pages = Vec::new();
    for page_num in 1..=page_count {
        match doc.page(page_num) {
            Ok(p) => match p.size() {
                Ok((width, height)) => {
                    pages.push(json!({
                        "page": page_num,
                        "width": width,
                        "height": height
                    }));
                }
                Err(e) => {
                    pages.push(json!({
                        "page": page_num,
                        "error": format!("Cannot get page size: {}", e)
                    }));
                }
            },
            Err(e) => {
                pages.push(json!({
                    "page": page_num,
                    "error": format!("Cannot access page: {}", e)
                }));
            }
        }
    }

    success_response(json!({
        "page_count": page_count,
        "pages": pages
    }))
}
