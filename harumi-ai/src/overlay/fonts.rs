//! Splitting text between the primary and fallback fonts.

use harumi::Face;

/// Split `text` into runs of (substring, font_index).
///
/// Font index 0 = primary font; 1+ = fallbacks in order.
/// Characters not covered by any font are assigned to the primary font (index 0).
pub(crate) fn split_by_font(text: &str, faces: &[&Face]) -> Vec<(String, usize)> {
    if faces.len() <= 1 {
        return vec![(text.to_owned(), 0)];
    }
    let mut runs: Vec<(String, usize)> = Vec::new();
    for ch in text.chars() {
        let idx = faces
            .iter()
            .position(|f| f.glyph_index(ch).is_some())
            .unwrap_or(0);
        if let Some(last) = runs.last_mut()
            && last.1 == idx
        {
            last.0.push(ch);
        } else {
            runs.push((ch.to_string(), idx));
        }
    }
    runs
}

/// Return the distinct characters that no configured font can render.
///
/// `split_by_font` keeps its historical primary-font fallback for callers that
/// only need run partitioning. Translation paths must call this check first so
/// an unavailable glyph cannot silently become a zero-width measurement or a
/// `.notdef` glyph in the output PDF.
pub(crate) fn uncovered_chars(text: &str, faces: &[&Face]) -> Vec<char> {
    let mut missing = Vec::new();
    for ch in text.chars() {
        if !faces.iter().any(|face| face.glyph_index(ch).is_some()) && !missing.contains(&ch) {
            missing.push(ch);
        }
    }
    missing
}
