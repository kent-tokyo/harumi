//! Path, size, page and font checks on tool arguments.

use super::*;
use std::path::{Component, Path, PathBuf};

pub(super) const MAX_PDF_SIZE: u64 = 100_000_000; // 100 MB

pub(super) const MAX_FONT_SIZE: u64 = 25_000_000; // 25 MB

pub(super) const MAX_COORDINATE: f32 = 100_000.0;

pub(super) const MAX_FONT_SIZE_PTS: f32 = 10_000.0;

pub(super) const CJK_FONT_RECOMMENDATION: &str = "for CJK translation use: Simplified Chinese=NotoSansCJKsc-Regular.ttf, \
     Traditional Chinese=NotoSansCJKtc-Regular.ttf, Japanese/Chinese mixed=NotoSansCJKjp-Regular.ttf";

pub(super) fn validate_path(path: &str) -> Result<PathBuf, serde_json::Value> {
    if path.is_empty() {
        return Err(error_response("INVALID_PARAMS", "Path cannot be empty"));
    }

    let p = Path::new(path);

    if p.is_absolute() {
        return Err(error_response(
            "INVALID_PARAMS",
            "Absolute paths are not allowed; provide a relative path",
        ));
    }

    if p.components().any(|c| c == Component::ParentDir) {
        return Err(error_response(
            "INVALID_PARAMS",
            "Path traversal (..) is not allowed",
        ));
    }

    // Check for suspicious patterns
    if path.contains("~") || path.contains("$") {
        return Err(error_response(
            "INVALID_PARAMS",
            "Path contains suspicious characters",
        ));
    }

    ensure_within(Path::new("."), p)?;
    Ok(p.to_path_buf())
}

/// Rejects a relative path that a symlink takes outside `root`.
pub(super) fn ensure_within(root: &Path, path: &Path) -> Result<(), serde_json::Value> {
    let outside = || {
        error_response(
            "INVALID_PARAMS",
            "Path resolves outside the working directory",
        )
    };
    let root = root.canonicalize().map_err(|_| outside())?;
    // Check the deepest part that exists; the rest cannot contain links.
    let mut existing = root.join(path);
    while existing.symlink_metadata().is_err() {
        if !existing.pop() {
            return Err(outside());
        }
    }
    // A dangling link fails here and is refused too.
    let resolved = existing.canonicalize().map_err(|_| outside())?;
    if resolved.starts_with(&root) {
        Ok(())
    } else {
        Err(outside())
    }
}

pub(super) fn read_file_with_limit(
    path: &str,
    max_size: u64,
) -> Result<Vec<u8>, serde_json::Value> {
    validate_path(path)?;

    let metadata = std::fs::metadata(path).map_err(|e| {
        error_response(
            "FILE_READ_ERROR",
            &format!("Cannot access file '{}': {}", path, e),
        )
    })?;

    if metadata.len() > max_size {
        return Err(error_response(
            "FILE_READ_ERROR",
            &format!("File exceeds maximum size ({} bytes)", max_size),
        ));
    }

    std::fs::read(path).map_err(|e| {
        error_response(
            "FILE_READ_ERROR",
            &format!("Cannot read file '{}': {}", path, e),
        )
    })
}

pub(super) fn validate_output_path(path: &str) -> Result<PathBuf, serde_json::Value> {
    if path.is_empty() {
        return Err(error_response(
            "INVALID_PARAMS",
            "output_path cannot be empty",
        ));
    }

    let p = Path::new(path);

    if p.is_absolute() {
        return Err(error_response(
            "INVALID_PARAMS",
            "Absolute output paths are not allowed",
        ));
    }

    if p.components().any(|c| c == Component::ParentDir) {
        return Err(error_response(
            "INVALID_PARAMS",
            "Path traversal in output_path is not allowed",
        ));
    }

    // Writing through a symlink would modify whatever it points at.
    if p.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(error_response(
            "INVALID_PARAMS",
            "output_path must not be a symbolic link",
        ));
    }
    ensure_within(Path::new("."), p)?;

    Ok(p.to_path_buf())
}

pub(super) fn validate_page_in_bounds(
    page: u32,
    page_count: u32,
    _page_name: &str,
) -> Result<(), serde_json::Value> {
    if page > page_count {
        return Err(error_response(
            "PAGE_OUT_OF_BOUNDS",
            &format!(
                "Page {} exceeds document length ({} pages)",
                page, page_count
            ),
        ));
    }
    Ok(())
}

/// Check for text overflow when replacing old_text with new_text.
/// Returns a warning message if overflow ratio > 1.2 (>20% growth), or None if no overflow detected.
pub(super) fn check_overflow(
    old_w: f32,
    new_w: f32,
    old_text: &str,
    new_text: &str,
    page_num: u32,
) -> Option<String> {
    if old_w <= 0.001 {
        return None; // Cannot calculate ratio if old width is too small
    }
    let overflow_ratio = new_w / old_w;
    if overflow_ratio > 1.2 {
        let overflow_pt = new_w - old_w;
        Some(format!(
            "Page {}: '{}' → '{}' may overflow (+{:.1}pt, {:.0}% of original)",
            page_num,
            old_text,
            new_text,
            overflow_pt,
            overflow_ratio * 100.0
        ))
    } else {
        None
    }
}

/// Check if all characters in new_text have glyphs in the font.
/// Returns Ok(()) if all glyphs present, Err(missing_chars) if any are missing.
pub(super) fn check_font_glyphs(
    new_text: &str,
    font_bytes: &[u8],
    font_size: f32,
) -> Result<(), Vec<char>> {
    if harumi::calculate_text_width(new_text, font_bytes, font_size).is_some() {
        Ok(())
    } else {
        let missing: Vec<char> = new_text
            .chars()
            .filter(|&ch| {
                harumi::calculate_text_width(&ch.to_string(), font_bytes, font_size).is_none()
            })
            .collect();
        Err(missing)
    }
}

/// Format a font support error message for user feedback.
pub(super) fn format_font_error(
    missing_chars: Vec<char>,
    new_text: &str,
    page_num: u32,
    idx: usize,
) -> String {
    let preview: String = missing_chars.iter().take(5).collect();
    let detail = match missing_chars.len() {
        count if count > 1 => format!("font missing {} character(s) (e.g. '{}')", count, preview),
        1 => format!("font missing character '{}'", preview),
        _ => format!("font may not support all characters in '{}'", new_text),
    };
    format!(
        "Page {}, replacement {}: {} — {}",
        page_num, idx, detail, CJK_FONT_RECOMMENDATION
    )
}

/// Validate that new_text has glyphs in the font (for resubset/wrap modes).
/// Returns an error message if glyphs are missing, or None if all glyphs present.
pub(super) fn validate_font_support(
    new_text: &str,
    font_bytes: &[u8],
    font_size: f32,
    page_num: u32,
    idx: usize,
) -> Option<String> {
    match check_font_glyphs(new_text, font_bytes, font_size) {
        Ok(()) => None,
        Err(missing) => Some(format_font_error(missing, new_text, page_num, idx)),
    }
}
