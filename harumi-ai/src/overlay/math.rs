//! Recognising formulas, which are not translated.

pub(super) fn is_math_char(c: char) -> bool {
    let cp = c as u32;
    matches!(cp,
        0x0370..=0x03FF   |  // Greek and Coptic
        0x2200..=0x22FF   |  // Mathematical Operators
        0x1D400..=0x1D7FF |  // Mathematical Alphanumeric Symbols
        0x2070..=0x2079   |  // Superscript digits
        0x2080..=0x2089   |  // Subscript digits
        0x00B2 | 0x00B3 | 0x00B9  // ², ³, ¹
    )
}

/// Returns true when a line's text is primarily math/formula content.
///
/// Short text (≤ 20 chars): requires at least 2 math chars OR > 25 % math-char
/// fraction.  This prevents "β-carotene content" (1 Greek char in 17) from being
/// flagged while still catching "H₂SO₄" (2 subscripts in 6) and "α" (1 in 1).
/// Longer text: math chars must dominate AND ordinary alphabetic prose must be
/// sparse — "The coefficient α represents…" is not flagged.
pub(super) fn text_is_primarily_math(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let total = text.chars().count();
    let math_count = text.chars().filter(|&c| is_math_char(c)).count();
    if math_count == 0 {
        return false;
    }
    let alpha_prose = text
        .chars()
        .filter(|c| c.is_alphabetic() && !is_math_char(*c))
        .count();
    // Short token: require ≥2 math chars OR >25% math fraction.
    // Prevents "β-carotene content" (1/17 ≈ 6%) from being dropped.
    if total <= 20 {
        return math_count >= 2 || math_count * 4 >= total;
    }
    // Long text: require math to be the majority AND prose to be sparse.
    math_count * 2 > total && alpha_prose * 4 < total
}
