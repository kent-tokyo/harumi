//! Text extraction and layout analysis of page content.

mod cmap;
mod collision;
mod content;
mod encoding;
mod fonts;
mod glyphs;
mod grouping;
mod images;
mod matrix;
mod page;
mod regions;
mod rules_page;
mod streams;
mod table;
mod tokenizer;
mod types;
mod vector_rules;
mod xobject;

pub use collision::{
    ClassifiedCollision, Collision, CollisionKind, CollisionSeverity, PlacedBox, SimplePlacement,
    VectorRule, classify_collisions, collision_severity, detect_collisions,
    detect_text_vs_rule_collisions, text_fragment_bounds,
};
pub use grouping::{
    ColumnZone, GroupingStrategy, TextGroup, detect_text_columns, group_text_fragments,
    sort_by_reading_order,
};
pub use regions::{
    BaselinePolicy, LabelValuePair, LayoutIssue, LayoutIssueKind, LayoutIssueSeverity,
    LayoutRegion, LayoutRegionKind, LayoutRegionOptions, LayoutRegionRole, PageFitSummary,
    PageLayoutQuality, RegionFitPlan, RegionTextFitOptions, WidthPolicy, extract_label_value_pairs,
    extract_layout_regions,
};
pub use table::{TableCell, extract_table_cells, merge_short_cjk_tails};
pub use types::{ExtractionWarning, TextChar, TextFragment, WarningKind};
pub use vector_rules::extract_vector_rules;

pub(crate) use encoding::WIN_ANSI_ENCODING;
pub(crate) use encoding::glyph_name_to_char;
#[cfg(feature = "render")]
pub(crate) use encoding::{MAC_ROMAN_ENCODING, STANDARD_ENCODING};
#[cfg(test)]
pub(crate) use fonts::{DEFAULT_ASCENT, DEFAULT_DESCENT};
pub(crate) use fonts::{
    FontCache, FontInfo, FontMap, collect_fonts, collect_fonts_cached,
    collect_fonts_from_resources, collect_fonts_from_resources_cached,
    collect_inherited_xobject_ids, resolve_dict,
};
pub(crate) use glyphs::{push_expanding_ligatures, shown_glyphs};
pub(crate) use images::extract_image_bboxes_from_page;
pub(crate) use page::{
    PageGeometry, extract_text_chars_from_page, extract_text_runs_from_page,
    extract_text_runs_from_page_verbose, extract_visible_text_from_page, page_geometry,
    transform_page_point,
};
pub(crate) use rules_page::page_rules;
pub(crate) use streams::{page_content_stream_ids, page_content_streams};
pub(crate) use tokenizer::{
    decode_hex_bytes, is_pdf_delimiter, is_pdf_whitespace, parse_literal_string,
};

#[cfg(test)]
mod tests;

/// Runs `page` once for each of `items`, on rayon's threads when there is more
/// than one, and returns the results in the order of `items`.
pub(crate) fn per_page<T: Sync, R: Send>(
    items: &[T],
    page: impl Fn(&T) -> R + Sync + Send,
) -> Vec<R> {
    use rayon::prelude::*;
    if items.len() < 2 {
        items.iter().map(page).collect()
    } else {
        items.par_iter().map(page).collect()
    }
}

/// The page object of 1-based page `number`, without building the map of
/// every page as `get_pages` does.
pub(crate) fn find_page(doc: &lopdf::Document, number: u32) -> Option<lopdf::ObjectId> {
    let index = usize::try_from(number.checked_sub(1)?).ok()?;
    doc.page_iter().nth(index)
}
