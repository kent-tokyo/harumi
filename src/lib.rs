//! # harumi
//!
//! Pure-Rust PDF library: text extraction and PDF-to-Markdown for LLM / RAG,
//! CJK (Japanese, Chinese, Korean) font embedding, OCR search layers,
//! layout-preserving text replacement, redaction, form filling, HTML→PDF,
//! page merge/split and optional page rendering. No C/C++ dependencies;
//! works on WASM.
//!
//! Task-by-task guides: <https://kent-tokyo.github.io/harumi/>
//!
//! ## Use cases
//!
//! | Scenario | Key API |
//! |---|---|
//! | OCR invisible text layer | `add_invisible_text` · `add_invisible_text_runs` |
//! | AI / RAG text extraction | `extract_text_runs` · `extract_text_chunks` · `extract_as_markdown` · `extract_all_text_chunks` · `extract_all_as_markdown` · `extract_all_text_runs_verbose` · `extract_all_text_runs_json` (`json`) |
//! | Redaction / remove hidden data | `redact_content` · `sanitize` |
//! | Find text and its position | `find_text` · `find_text_all` |
//! | Fill forms (including Japanese) | `fill_form` · `fill_form_with_font` |
//! | PDF watermark / stamp | `add_text` · `add_text_with_rotation` |
//! | Scanned PDF → searchable | `add_invisible_text` + hOCR helpers (`ocr` feature) |
//! | HTML → PDF | `render_html_to_pdf` (`html` feature) |
//! | Reading order / columns | `extract_text_ordered` · `extract_text_chars` · [`detect_text_columns`] · [`extract_table_cells`] |
//! | PDF text replacement | `replace_text` · `replace_text_preserve_font` · `replace_text_resubset` |
//! | Layout-preserving replacement | `replace_text_preserve_font_opts` with [`ReplaceOptions::fit_to_original_width`] |
//! | Page previews / thumbnails | `render_page` (`render` feature) |
//! | Large or remote files | [`LazyDocument`] reads only the objects a page needs |
//! | Page merge / split | `merge_from` · `extract_pages` |
//! | Digital signature creation | `sign_document` · `add_signature_field` (`digital-signature` feature) |
//! | WASM / Edge / Lambda | All APIs — zero C/C++ dependencies |
//!
//! ## Motivation
//!
//! Rust lacks a high-level, zero-C-dependency library for injecting text into
//! existing PDFs. Low-level crates like `lopdf` expose the raw PDF object graph
//! and require manual CID font assembly. `harumi` wraps that complexity behind
//! a simple, ergonomic API.
//!
//! ## Quick start
//!
//! ```no_run
//! use harumi::{Document, TextRun};
//!
//! # fn main() -> harumi::Result<()> {
//! let mut doc = Document::from_file("scanned.pdf")?;
//! let font = doc.embed_font(include_bytes!("../tests/fixtures/NotoSansJP-Regular.ttf"))?;
//!
//! // Invisible OCR text layer
//! doc.page(1)?.add_invisible_text("日本語テキスト", font, [72.0, 700.0], 12.0)?;
//!
//! // Visible red label
//! doc.page(1)?.add_text("CONFIDENTIAL", font, [72.0, 750.0], 18.0, [0.8, 0.0, 0.0])?;
//!
//! doc.save("output.pdf")?;
//! # Ok(())
//! # }
//! ```
//!
//! ## Coordinate system
//!
//! All coordinates are in **PDF points** (1 pt = 1/72 inch). The origin is at
//! the **bottom-left** of the page. Use [`page.size()`](PageHandle::size) to
//! query the page dimensions and position text relative to them.
//!
//! ## Font subsetting
//!
//! [`embed_font`](Document::embed_font) stores the raw TTF bytes without
//! processing. At [`save`](Document::save) time, harumi collects every
//! character used across all pages, runs a single subset per font, and embeds
//! the result. This means subsetting overhead is paid once regardless of how
//! many pages or text runs reference the same font.
//!
//! ## Feature flags
//!
//! | Flag                | Enables | Extra deps |
//! |---------------------|---------|------------|
//! | `ocr`               | hOCR pixel→PDF coordinate helpers | none |
//! | `draw`              | Shapes: rect, line, ellipse, polygon, path | none |
//! | `image`             | JPEG/PNG embed + extraction; enables `draw` | `png` crate |
//! | `flow`              | `FlowDocument` auto-pagination builder + headers/footers | none |
//! | `html`              | HTML→PDF renderer; enables `flow` | none (internal tokenizer) |
//! | `digital-signature` | Create and verify PKCS#7/CMS signatures | RustCrypto crates |
//! | `json`              | Versioned bulk-extraction JSON | `serde`, `serde_json` |
//! | `svg`               | Supported SVG subset → one vector PDF page; enables `draw` | `roxmltree` |
//! | `render`            | Page rasterisation to RGBA8 (`render_page`) | `tiny-skia` and Pure Rust decoders |
//! | `jpx`               | JPEG 2000 decoding for `render` (Rust 1.92) | `hayro-jpeg2000` |
//! | `jbig2`             | JBIG2 decoding for `render` (Rust 1.92) | `hayro-jbig2` |
//! | `standard-fonts`    | Built-in standard 14 font substitutes for `render` (~290 KB) | none |
//! | `cjk-gb1` / `cjk-cns1` / `cjk-korea1` | Adobe-GB1 / CNS1 / Korea1 CID → Unicode tables for non-embedded CID fonts without `/ToUnicode` (~38 / 28 / 23 KB) | none |
//! | `cjk-tables`        | `cjk-gb1` + `cjk-cns1` + `cjk-korea1` | none |
//! | `render-full`       | `render` + `jpx` + `jbig2` + `standard-fonts` + `cjk-tables` | as above |

mod agl;
mod chunk;
mod cjk_cid;
mod content;
mod document;
mod error;
mod extract;
mod font;
mod lazy;
mod limits;
mod markdown;
mod reading_text;
mod replace;
mod resubset;
mod search;
mod std_metrics;

#[cfg(feature = "svg")]
mod svg;

mod codec;
#[cfg(feature = "render")]
mod render;
#[cfg(feature = "render")]
pub use render::{
    AnnotationMode, DecodedImage, FallbackFamily, FontFallbacks, ImageDecoder, ImageFilter,
    ImageRequest, MAX_RENDER_PIXELS, MAX_RENDER_SIDE, RenderCache, RenderOptions, RenderRegion,
    RenderWarning, RenderedPage,
};

#[cfg(feature = "image")]
mod extract_image;

#[cfg(feature = "draw")]
pub(crate) mod draw;

#[cfg(feature = "ocr")]
pub mod ocr;

#[cfg(feature = "flow")]
pub mod flow;

pub mod signature;

#[cfg(feature = "digital-signature")]
pub mod signature_create;

pub use chunk::{ChunkType, TextChunk};
pub use document::{
    Annotation, AttachmentInfo, BatchEntry, BoxFitOptions, Color, Document, FieldType, FitOptions,
    FitResult, FlattenReport, FormField, FragmentReplaceFailureReason, FragmentReplaceOpts,
    GlyphFallbackDiagnostic, GlyphResolution, Link, LinkTarget, MutationReport, OutlineItem,
    OverflowPolicy, PageHandle, PageTextExtraction, PdfMetadata, PlacementStatus, RepairReport,
    RepairWarning, RepairWarningKind, ReplaceOptions, SaveOptions, StructureAudit, StructureReport,
    TextFieldOptions, TextRun, VerticalAlign, calculate_text_width, diagnose_font_fallback,
    font_covers_char, glyph_advance_pt, wrap_paragraph,
};
pub use document::{PageLabel, PageLabelStyle, RedactionReport, SanitizeReport};
pub use error::{Error, Result};
pub use extract::{
    BaselinePolicy, ClassifiedCollision, Collision, CollisionKind, CollisionSeverity, ColumnZone,
    ExtractionWarning, GroupingStrategy, LabelValuePair, LayoutIssue, LayoutIssueKind,
    LayoutIssueSeverity, LayoutRegion, LayoutRegionKind, LayoutRegionOptions, LayoutRegionRole,
    PageFitSummary, PageLayoutQuality, PlacedBox, RegionFitPlan, RegionTextFitOptions,
    SimplePlacement, TableCell, TextChar, TextFragment, TextGroup, VectorRule, WarningKind,
    WidthPolicy, classify_collisions, collision_severity, detect_collisions, detect_text_columns,
    detect_text_vs_rule_collisions, extract_label_value_pairs, extract_layout_regions,
    extract_table_cells, extract_vector_rules, group_text_fragments, merge_short_cjk_tails,
    sort_by_reading_order, text_fragment_bounds,
};
pub use font::{
    FontHandle,
    face::{Face, GlyphId, ParseError},
};
#[cfg(not(target_arch = "wasm32"))]
pub use lazy::FileSource;
pub use lazy::{ChunkedSource, LazyDocument, RangeSource};
pub use search::{SearchOptions, TextMatch, TextPage};

#[cfg(feature = "svg")]
pub use svg::{SvgOptions, svg_to_pdf, svg_to_pdf_with_options};

#[cfg(feature = "draw")]
pub use document::DebugOverlayOptions;

#[cfg(feature = "image")]
pub use extract_image::{PageImage, PageImageFormat};

#[cfg(feature = "flow")]
pub use flow::{
    FlowDocument, FlowOptions, FlowTableBlockCell, FlowTableCell, FlowTableCellBlock,
    FlowTextAlignment, HeaderFooter, InlineSpan, Margins, PageBorder, PageDecoration, PageTemplate,
    PageTemplateVariants, TableCellAlignment, TableColumnWidths, TableOptions,
    TableWidthAllocation,
};

#[cfg(feature = "html")]
pub use flow::html::{HtmlRenderOptions, render_html_to_pdf};

pub use signature::{SignatureInfo, SignatureRevision};

#[cfg(feature = "digital-signature")]
pub use signature_create::{
    CertificateInput, PrivateKeyInput, SignatureFieldOptions, SigningContext,
};

/// The [`lopdf`](https://docs.rs/lopdf) version harumi is built on, for
/// object-level access through [`Document::as_lopdf`] and
/// [`Document::as_lopdf_mut`]. Use this path rather than a separate `lopdf`
/// dependency so the types match.
pub use lopdf;

/// A PDF real number from an `f32`, written with the shortest decimal that
/// reads back as the same `f32` (`0.1`, not `0.10000000149011612`).
pub(crate) fn pdf_real(value: f32) -> lopdf::Object {
    let shortest = short_decimal(value)
        .unwrap_or_else(|| value.to_string().parse().unwrap_or(f64::from(value)));
    lopdf::Object::Real(shortest)
}

/// The same result without formatting text, for a value of at most six
/// significant digits: only one such decimal can read back as a given `f32`.
fn short_decimal(value: f32) -> Option<f64> {
    let mut scale = 1.0f64;
    for _ in 0..=9 {
        let digits = (f64::from(value) * scale).round();
        if digits.abs() >= 1e6 {
            break;
        }
        let decimal = digits / scale;
        if decimal as f32 == value {
            return Some(decimal);
        }
        scale *= 10.0;
    }
    None
}

#[cfg(test)]
mod pdf_real_tests {
    #[test]
    fn short_decimal_matches_formatting() {
        // Every 4096th bit pattern, and decimals as content streams write them.
        let patterns = (0..=u32::MAX).step_by(4096).map(f32::from_bits);
        let decimals = (-200_000..200_000).flat_map(|n| {
            let n = n as f32;
            [n / 10.0, n / 100.0, n / 1000.0, n * 7.0 / 10_000.0]
        });
        for value in patterns.chain(decimals).filter(|v| v.is_finite()) {
            if let Some(short) = super::short_decimal(value) {
                let formatted: f64 = value.to_string().parse().unwrap();
                assert_eq!(short.to_bits(), formatted.to_bits(), "{value:e}");
            }
        }
    }
}

/// Cases emitted by the Lean models in `formal/lean`, one list of integers per
/// line. `formal/` is not part of the published crate, so a missing file means
/// no cases.
#[cfg(test)]
fn formal_cases(name: &str) -> Vec<Vec<i64>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("formal");
    if !dir.exists() {
        return Vec::new();
    }
    let path = dir.join("lean/vectors").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let cases: Vec<Vec<i64>> = text
        .lines()
        .map(|l| l.split_whitespace().map(|n| n.parse().unwrap()).collect())
        .collect();
    assert!(!cases.is_empty(), "{path:?} has no cases");
    cases
}
