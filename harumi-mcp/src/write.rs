//! Tools that write a PDF.

use super::*;
use serde_json::json;

pub(super) fn rotate_page(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let pdf_path = get_required_string!(&params, "pdf_path");
    let output_path_str = get_required_string!(&params, "output_path");

    if let Err(e) = validate_output_path(output_path_str) {
        return e;
    }

    let page = match params.get("page").and_then(|p| p.as_u64()) {
        Some(p) => {
            if p == 0 {
                return error_response("INVALID_PARAMS", "Page number must be >= 1 (1-indexed)");
            }
            u32::try_from(p).unwrap_or(u32::MAX)
        }
        None => return error_response("INVALID_PARAMS", "Missing required parameter: page"),
    };

    let degrees = match params.get("degrees").and_then(|p| p.as_i64()) {
        Some(d) => i32::try_from(d).unwrap_or(0),
        None => return error_response("INVALID_PARAMS", "Missing required parameter: degrees"),
    };

    if ![90, 180, 270, -90, -180, -270].contains(&degrees) {
        return error_response(
            "INVALID_PARAMS",
            &format!(
                "Invalid rotation angle: {}. Must be 90, 180, 270, -90, -180, or -270",
                degrees
            ),
        );
    }

    let pdf_bytes = match read_file_with_limit(pdf_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let mut doc = match harumi::Document::from_bytes(&pdf_bytes) {
        Ok(d) => d,
        Err(e) => return error_response("INVALID_PDF", &format!("Invalid PDF: {}", e)),
    };

    if doc.page_count() == 0 {
        return error_response("NO_PAGES", "PDF contains no pages");
    }

    if let Err(e) = validate_page_in_bounds(page, doc.page_count(), "page") {
        return e;
    }

    if let Err(e) = doc.rotate_page(page, degrees) {
        return error_response(
            "ROTATION_ERROR",
            &format!("Cannot rotate page {}: {}", page, e),
        );
    }

    if let Err(e) = doc.save(output_path_str) {
        return error_response(
            "FILE_WRITE_ERROR",
            &format!("Cannot write PDF to '{}': {}", output_path_str, e),
        );
    }

    success_response(json!({
        "output_path": output_path_str,
        "page": page,
        "degrees": degrees
    }))
}

pub(super) fn add_invisible_text(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let pdf_path = get_required_string!(&params, "pdf_path");
    let output_path_str = get_required_string!(&params, "output_path");
    let font_path = get_required_string!(&params, "font_path");

    if let Err(e) = validate_output_path(output_path_str) {
        return e;
    }

    let page = match params.get("page").and_then(|p| p.as_u64()) {
        Some(p) => {
            if p == 0 {
                return error_response("INVALID_PARAMS", "Page number must be >= 1 (1-indexed)");
            }
            u32::try_from(p).unwrap_or(u32::MAX)
        }
        None => return error_response("INVALID_PARAMS", "Missing required parameter: page"),
    };

    let text = match params.get("text").and_then(|p| p.as_str()) {
        Some(p) => {
            if p.is_empty() {
                return error_response("INVALID_PARAMS", "text cannot be empty");
            }
            p
        }
        None => return error_response("INVALID_PARAMS", "Missing required parameter: text"),
    };

    let x = match params.get("x").and_then(|p| p.as_f64()) {
        Some(p) => {
            if p < 0.0 {
                return error_response("INVALID_PARAMS", "x coordinate must be >= 0");
            }
            p as f32
        }
        None => return error_response("INVALID_PARAMS", "Missing required parameter: x"),
    };

    let y = match params.get("y").and_then(|p| p.as_f64()) {
        Some(p) => {
            if p < 0.0 {
                return error_response("INVALID_PARAMS", "y coordinate must be >= 0");
            }
            p as f32
        }
        None => return error_response("INVALID_PARAMS", "Missing required parameter: y"),
    };

    let size = match params.get("size").and_then(|p| p.as_f64()) {
        Some(p) => {
            if p <= 0.0 || p > 1000.0 {
                return error_response(
                    "INVALID_PARAMS",
                    "font size must be > 0 and <= 1000 points",
                );
            }
            p as f32
        }
        None => return error_response("INVALID_PARAMS", "Missing required parameter: size"),
    };

    if x > MAX_COORDINATE || y > MAX_COORDINATE || size > MAX_FONT_SIZE_PTS {
        return error_response(
            "INVALID_PARAMS",
            &format!(
                "Coordinates/size exceed maximum bounds (x: {}, y: {}, MAX_COORD: {}, size: {}, MAX_SIZE: {})",
                x, y, MAX_COORDINATE, size, MAX_FONT_SIZE_PTS
            ),
        );
    }

    let pdf_bytes = match read_file_with_limit(pdf_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let font_bytes = match read_file_with_limit(font_path, MAX_FONT_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let mut doc = match harumi::Document::from_bytes(&pdf_bytes) {
        Ok(d) => d,
        Err(e) => return error_response("INVALID_PDF", &format!("Invalid PDF: {}", e)),
    };

    if doc.page_count() == 0 {
        return error_response("NO_PAGES", "PDF contains no pages");
    }

    if let Err(e) = validate_page_in_bounds(page, doc.page_count(), "page") {
        return e;
    }

    let font = match doc.embed_font(&font_bytes) {
        Ok(f) => f,
        Err(e) => return error_response("FONT_ERROR", &format!("Cannot embed font: {}", e)),
    };

    match doc.page(page) {
        Ok(mut p) => {
            if let Err(e) = p.add_invisible_text(text, font, [x, y], size) {
                return error_response(
                    "TEXT_ERROR",
                    &format!("Cannot add invisible text to page {}: {}", page, e),
                );
            }
        }
        Err(e) => {
            return error_response("PAGE_ERROR", &format!("Cannot access page {}: {}", page, e));
        }
    }

    if let Err(e) = doc.save(output_path_str) {
        return error_response(
            "FILE_WRITE_ERROR",
            &format!("Cannot write PDF to '{}': {}", output_path_str, e),
        );
    }

    success_response(json!({
        "output_path": output_path_str,
        "page": page,
        "text_length": text.len()
    }))
}

pub(super) fn html_to_pdf(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let html = match params.get("html").and_then(|p| p.as_str()) {
        Some(p) => {
            if p.is_empty() {
                return error_response("INVALID_PARAMS", "html cannot be empty");
            }
            p
        }
        None => return error_response("INVALID_PARAMS", "Missing required parameter: html"),
    };

    if html.len() > 50_000_000 {
        return error_response(
            "INVALID_PARAMS",
            "HTML content exceeds maximum size (50 MB)",
        );
    }

    let output_path_str = get_required_string!(&params, "output_path");

    let output_path_buf = match validate_output_path(output_path_str) {
        Ok(p) => p,
        Err(e) => return e,
    };

    let options = harumi::flow::html::HtmlRenderOptions::default();

    let pdf_bytes = match harumi::flow::html::render_html_to_pdf(html, options) {
        Ok(b) => b,
        Err(e) => return error_response("RENDER_ERROR", &format!("HTML rendering failed: {}", e)),
    };

    if let Err(e) = std::fs::write(&output_path_buf, pdf_bytes) {
        return error_response("FILE_WRITE_ERROR", &format!("Cannot write PDF: {}", e));
    }

    success_response(json!({
        "output_path": output_path_str,
        "html_length": html.len()
    }))
}

pub(super) fn merge_pdfs(params: Option<serde_json::Value>) -> serde_json::Value {
    let params = match params {
        Some(p) => p,
        None => return error_response("INVALID_REQUEST", "Missing parameters"),
    };

    let pdf1_path = get_required_string!(&params, "pdf1_path");
    let pdf2_path = get_required_string!(&params, "pdf2_path");
    let output_path_str = get_required_string!(&params, "output_path");

    if let Err(e) = validate_output_path(output_path_str) {
        return e;
    }

    let pdf1_bytes = match read_file_with_limit(pdf1_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let pdf2_bytes = match read_file_with_limit(pdf2_path, MAX_PDF_SIZE) {
        Ok(b) => b,
        Err(e) => return e,
    };

    let mut doc1 = match harumi::Document::from_bytes(&pdf1_bytes) {
        Ok(d) => d,
        Err(e) => {
            return error_response(
                "INVALID_PDF",
                &format!("Invalid PDF ({}): {}", pdf1_path, e),
            );
        }
    };

    let doc2 = match harumi::Document::from_bytes(&pdf2_bytes) {
        Ok(d) => d,
        Err(e) => {
            return error_response(
                "INVALID_PDF",
                &format!("Invalid PDF ({}): {}", pdf2_path, e),
            );
        }
    };

    let doc1_page_count = doc1.page_count();
    let doc2_page_count = doc2.page_count();

    if doc1_page_count == 0 {
        return error_response("NO_PAGES", "First PDF contains no pages");
    }

    if doc2_page_count == 0 {
        return error_response("NO_PAGES", "Second PDF contains no pages");
    }

    if let Err(e) = doc1.merge_from(doc2) {
        return error_response("MERGE_ERROR", &format!("Cannot merge PDFs: {}", e));
    }

    if let Err(e) = doc1.save(output_path_str) {
        return error_response(
            "FILE_WRITE_ERROR",
            &format!("Cannot write PDF to '{}': {}", output_path_str, e),
        );
    }

    success_response(json!({
        "output_path": output_path_str,
        "first_pdf_pages": doc1_page_count,
        "second_pdf_pages": doc2_page_count,
        "merged_page_count": doc1_page_count + doc2_page_count
    }))
}
