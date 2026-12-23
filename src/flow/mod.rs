//! High-level flow-based document builder for generating structured PDFs.
//!
//! Enabled by the `flow` feature flag (implies `draw`).
//!
//! # Example
//! ```no_run
//! # #[cfg(feature = "flow")]
//! # fn main() -> harumi::Result<()> {
//! use harumi::{FlowDocument, FlowOptions};
//!
//! let font = include_bytes!("../../tests/fixtures/NotoSansJP-Regular.ttf");
//! let mut doc = FlowDocument::new(font.as_ref(), FlowOptions::default())?;
//!
//! doc.push_heading("Annual Report", 1)?;
//! doc.push_paragraph("This document summarizes the year.")?;
//! doc.push_key_value_table(&[("Revenue", "$1M"), ("Profit", "$200K")])?;
//!
//! let pdf_bytes = doc.render()?;
//! # Ok(())
//! # }
//! ```

#[cfg(feature = "html")]
mod html_tokenizer;

#[cfg(feature = "html")]
pub mod html;

mod blocks;
mod geometry;
mod header_footer;
mod layout;
mod render;
mod table;
mod types;

pub use types::{
    FlowOptions, FlowTableBlockCell, FlowTableCell, FlowTableCellBlock, FlowTextAlignment,
    HeaderFooter, InlineSpan, Margins, PageBorder, PageDecoration, PageTemplate,
    PageTemplateVariants, TableCellAlignment, TableColumnWidths, TableOptions,
    TableWidthAllocation,
};

use crate::{
    Document, FontHandle, Result,
    document::{glyph_advance_pt, helpers::wrap_paragraph_with_fallback},
    font::face::Face,
};
use geometry::GeometryPlanner;
use header_footer::{FootnoteEntry, render_footnotes_on_page, render_hf_on_page};
use layout::split_missing_glyph_runs;

/// A push-style document builder that generates a PDF with automatic pagination.
///
/// Push block elements (headings, paragraphs, tables, lists) in order;
/// page breaks are inserted automatically when content overflows a page.
///
/// Call [`render`](FlowDocument::render) to finalize and obtain the PDF bytes.
pub struct FlowDocument {
    inner: Document,
    body_font: FontHandle,
    // Shared so per-block clones (headings, paragraphs) do not copy the font.
    body_font_bytes: std::sync::Arc<[u8]>,
    heading_font: Option<FontHandle>,
    heading_font_bytes: Option<std::sync::Arc<[u8]>>,
    code_font: Option<FontHandle>,
    code_font_bytes: Option<std::sync::Arc<[u8]>>,
    fallback_font: Option<FontHandle>,
    fallback_font_bytes: Option<Vec<u8>>,
    options: FlowOptions,
    current_page: u32,
    /// Distance from the top of the content area (positive = downward).
    content_y: f32,
    /// Pending bookmark entries collected from push_heading calls.
    /// Each entry is (title, page, pdf_y, level) where pdf_y is at the top of the heading.
    outline_entries: Vec<(String, u32, f32, u8)>,
    active_header: Option<HeaderFooter>,
    active_footer: Option<HeaderFooter>,
    page_templates: Vec<(Option<HeaderFooter>, Option<HeaderFooter>, Margins)>,
    active_decoration: PageDecoration,
    active_margins: Margins,
    page_variants: Option<PageTemplateVariants>,
    /// Absolute page number of the first page in the active variant section.
    variant_section_start_page: u32,
    footnotes: Vec<Vec<FootnoteEntry>>,
    footnote_reserves: Vec<f32>,
}
