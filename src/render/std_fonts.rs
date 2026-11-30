//! Built-in substitutes for the standard 14 fonts (`standard-fonts`
//! feature).
//!
//! These are the Foxit fonts (bare CFF) that Pdfium itself draws
//! non-embedded standard fonts with (BSD-3-Clause, see
//! `fonts/standard/LICENSE`). They
//! carry the standard 14 metrics, so text set in Helvetica, Times or
//! Courier without an embedded program lands where the PDF expects it.

use std::sync::{Arc, OnceLock};

use super::font::Program;

macro_rules! font {
    ($file:literal) => {
        include_bytes!(concat!("../../fonts/standard/", $file))
    };
}

/// `[regular, bold, italic, bold italic]` per family.
static SANS: [&[u8]; 4] = [
    font!("FoxitSans.cff"),
    font!("FoxitSansBold.cff"),
    font!("FoxitSansItalic.cff"),
    font!("FoxitSansBoldItalic.cff"),
];
static SERIF: [&[u8]; 4] = [
    font!("FoxitSerif.cff"),
    font!("FoxitSerifBold.cff"),
    font!("FoxitSerifItalic.cff"),
    font!("FoxitSerifBoldItalic.cff"),
];
static FIXED: [&[u8]; 4] = [
    font!("FoxitFixed.cff"),
    font!("FoxitFixedBold.cff"),
    font!("FoxitFixedItalic.cff"),
    font!("FoxitFixedBoldItalic.cff"),
];
static SYMBOL: &[u8] = font!("FoxitSymbol.cff");
static DINGBATS: &[u8] = font!("FoxitDingbats.cff");

/// Which built-in face stands in for a non-embedded Latin font.
pub(crate) fn program(base_font: &str, flags: i64, bold: bool, italic: bool) -> Option<Program> {
    let lower = base_font.to_ascii_lowercase();
    let data: &[u8] = if lower.contains("dingbat") {
        DINGBATS
    } else if lower == "symbol" || lower.starts_with("symbol,") || lower.starts_with("symbolmt") {
        SYMBOL
    } else {
        let mono = flags & 1 != 0
            || lower.contains("courier")
            || lower.contains("mono")
            || lower.contains("consola");
        let serif = !mono
            && (flags & 2 != 0
                || lower.contains("times")
                || lower.contains("serif") && !lower.contains("sans")
                || lower.contains("roman")
                || lower.contains("georgia")
                || lower.contains("garamond")
                || lower.contains("cambria")
                || lower.contains("book")
                || lower.contains("palatino")
                || lower.contains("century"));
        let family = if mono {
            &FIXED
        } else if serif {
            &SERIF
        } else {
            &SANS
        };
        family[usize::from(bold) + 2 * usize::from(italic)]
    };
    Some(Program::Cff { data: shared(data) })
}

/// One shared copy of each built-in font.
fn shared(data: &'static [u8]) -> Arc<[u8]> {
    type Shared = std::sync::Mutex<Vec<(usize, Arc<[u8]>)>>;
    static CACHE: OnceLock<Shared> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = data.as_ptr() as usize;
    let Ok(mut list) = cache.lock() else {
        return Arc::from(data);
    };
    if let Some((_, arc)) = list.iter().find(|(k, _)| *k == key) {
        return arc.clone();
    }
    let arc: Arc<[u8]> = Arc::from(data);
    list.push((key, arc.clone()));
    arc
}
