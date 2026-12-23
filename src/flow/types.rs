//! Options and content types of the flow builder.

/// Page margin settings in PDF points.
#[derive(Clone, Copy, Debug)]
pub struct Margins {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

/// Optional background and border drawn behind/around each Flow page.
#[derive(Clone, Copy, Debug, Default)]
pub struct PageDecoration {
    /// Full-page background color. `None` leaves the page transparent.
    pub background: Option<crate::Color>,
    /// Optional border drawn around the page inside its edges.
    pub border: Option<PageBorder>,
}

/// A page border used by [`PageDecoration`].
#[derive(Clone, Copy, Debug)]
pub struct PageBorder {
    /// Border color.
    pub color: crate::Color,
    /// Border width in PDF points.
    pub width: f32,
}

/// A complete header/footer template for one page class.
#[derive(Clone, Debug)]
pub struct PageTemplate {
    /// Header rendered on pages using this template.
    pub header: Option<HeaderFooter>,
    /// Footer rendered on pages using this template.
    pub footer: Option<HeaderFooter>,
    /// Body margins for pages using this template.
    pub margins: Margins,
    /// Optional page background and border.
    pub decoration: PageDecoration,
}

impl PageTemplate {
    /// Creates a template with the supplied header, footer, and margins.
    pub fn new(
        header: Option<HeaderFooter>,
        footer: Option<HeaderFooter>,
        margins: Margins,
    ) -> Self {
        Self {
            header,
            footer,
            margins,
            decoration: PageDecoration::default(),
        }
    }

    /// Adds a page background or border to this template.
    pub fn with_decoration(mut self, decoration: PageDecoration) -> Self {
        self.decoration = decoration;
        self
    }
}

/// First/odd/even page templates for a Flow document.
#[derive(Clone, Debug, Default)]
pub struct PageTemplateVariants {
    /// Template for page 1, if configured.
    pub first: Option<PageTemplate>,
    /// Template for subsequent odd-numbered pages, if configured.
    pub odd: Option<PageTemplate>,
    /// Template for even-numbered pages, if configured.
    pub even: Option<PageTemplate>,
}

impl Margins {
    /// All four margins set to the same value.
    pub fn uniform(pt: f32) -> Self {
        Margins {
            top: pt,
            right: pt,
            bottom: pt,
            left: pt,
        }
    }

    /// Standard 20 mm (≈ 56.7 pt) margins suitable for A4 documents.
    pub fn a4_standard() -> Self {
        Margins::uniform(56.7)
    }
}

/// Header or footer text rendered on every page of a [`FlowDocument`](crate::FlowDocument).
///
/// Set via [`FlowOptions::header`] and [`FlowOptions::footer`]. The placeholder
/// strings `{{page}}` and `{{total}}` are substituted with the current page number
/// and total page count at render time.
///
/// # Example
/// ```no_run
/// # #[cfg(feature = "flow")]
/// # fn main() -> harumi::Result<()> {
/// use harumi::{FlowDocument, FlowOptions, HeaderFooter};
///
/// let font = include_bytes!("../../tests/fixtures/NotoSansJP-Regular.ttf");
/// let mut doc = FlowDocument::new(font.as_ref(), FlowOptions {
///     footer: Some(HeaderFooter {
///         center: Some("{{page}} / {{total}}".into()),
///         ..Default::default()
///     }),
///     ..Default::default()
/// })?;
/// doc.push_paragraph("Hello!")?;
/// let pdf = doc.render()?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct HeaderFooter {
    /// Text aligned to the left of the area. `None` = no left text.
    pub left: Option<String>,
    /// Text centered horizontally. `None` = no center text.
    pub center: Option<String>,
    /// Text aligned to the right. `None` = no right text.
    pub right: Option<String>,
    /// Font size in PDF points. Default: `9.0`.
    pub font_size: f32,
    /// Color (RGB or CMYK) in `0.0..=1.0`. Default: dark gray.
    pub color: crate::Color,
}

impl Default for HeaderFooter {
    fn default() -> Self {
        HeaderFooter {
            left: None,
            center: None,
            right: None,
            font_size: 9.0,
            color: crate::Color::Rgb([0.3, 0.3, 0.3]),
        }
    }
}

impl HeaderFooter {
    /// A centered footer showing `"page / total"` in dark gray at 9 pt.
    pub fn page_number() -> Self {
        HeaderFooter {
            center: Some("{{page}} / {{total}}".into()),
            ..Default::default()
        }
    }
}

/// Layout options for [`FlowDocument`](crate::FlowDocument).
pub struct FlowOptions {
    /// Page width and height in PDF points. Default: A4 (595 × 842).
    pub page_size: (f32, f32),
    /// Page margins in PDF points.
    pub margins: Margins,
    /// Body text font size in PDF points. Default: 11.0.
    pub body_font_size: f32,
    /// Scale factors for headings h1–h6 relative to body font size.
    /// Default: `[2.0, 1.6, 1.3, 1.1, 1.0, 0.9]`.
    pub heading_size_scale: [f32; 6],
    /// Multiplier for line height relative to font size. Default: 1.4.
    pub line_height_factor: f32,
    /// Baseline offset in PDF points applied consistently to flow text.
    /// Positive values move the baseline upward. Default: `0.0`.
    pub baseline_offset: f32,
    /// Extra vertical space added after each block element in PDF points. Default: 6.0.
    pub paragraph_spacing: f32,
    /// Horizontal alignment for body and styled paragraphs. Default: left.
    pub body_alignment: FlowTextAlignment,
    /// Minimum number of lines kept at the top or bottom of a page for a
    /// multi-line paragraph. `1` disables extra widow/orphan protection.
    /// Default: `2`.
    pub paragraph_min_lines: usize,
    /// Fraction of content width used for the key column in tables. Default: 0.3.
    pub table_key_ratio: f32,
    /// Maximum number of pages the document may contain.
    ///
    /// `ensure_space` returns [`crate::Error::InvalidInput`] if this limit would be exceeded.
    /// Prevents unbounded page creation when rendering untrusted HTML.
    /// Default: 2000. Set to `u32::MAX` to disable.
    pub max_pages: u32,
    /// Optional header rendered at the top margin of every page. Default: `None`.
    pub header: Option<HeaderFooter>,
    /// Optional footer rendered at the bottom margin of every page. Default: `None`.
    pub footer: Option<HeaderFooter>,
    /// Auto-generate PDF bookmarks from headings pushed via [`FlowDocument::push_heading`](crate::FlowDocument::push_heading).
    /// Default: `true`.
    pub auto_bookmarks: bool,
    /// Keep a heading with at least the first body line that follows it when
    /// the combined block fits on one page. Default: `false` for compatibility.
    pub keep_headings_with_next: bool,
    /// Keep a figure with the first following body line when the combined block
    /// fits on one page. Default: `false` for compatibility.
    pub keep_figures_with_next: bool,
    /// Optional font bytes for headings (h1–h6). If `None`, body font is used.
    /// Enables visual distinction of headings via a different typeface.
    /// Default: `None`.
    pub heading_font_bytes: Option<Vec<u8>>,
    /// Optional font bytes for code blocks. If `None`, body font is used.
    /// Enables monospace or special rendering for code via [`push_code_block`](crate::FlowDocument::push_code_block).
    /// Default: `None`.
    pub code_font_bytes: Option<Vec<u8>>,
    /// Optional font bytes used for body characters missing from the primary font.
    ///
    /// The fallback is selected per Unicode scalar value and is intended for
    /// mixed Latin/CJK or symbol-heavy paragraphs. It is only used when the
    /// primary body font has no glyph for a character. Default: `None`.
    pub fallback_font_bytes: Option<Vec<u8>>,
    /// Optional background color for code blocks as RGB `[r, g, b]` in `0.0..=1.0`.
    /// When set, code blocks are drawn with a background rectangle of this color.
    /// Requires the **`draw`** feature (implied by **`flow`**). Default: `None`.
    pub code_background: Option<[f32; 3]>,
}

impl Default for FlowOptions {
    fn default() -> Self {
        FlowOptions {
            page_size: (595.0, 842.0),
            margins: Margins::a4_standard(),
            body_font_size: 11.0,
            heading_size_scale: [2.0, 1.6, 1.3, 1.1, 1.0, 0.9],
            line_height_factor: 1.4,
            baseline_offset: 0.0,
            paragraph_spacing: 6.0,
            body_alignment: FlowTextAlignment::Left,
            paragraph_min_lines: 2,
            table_key_ratio: 0.3,
            max_pages: 2000,
            header: None,
            footer: None,
            auto_bookmarks: true,
            keep_headings_with_next: false,
            keep_figures_with_next: false,
            heading_font_bytes: None,
            code_font_bytes: None,
            fallback_font_bytes: None,
            code_background: None,
        }
    }
}

/// A styled text run for use with [`FlowDocument::push_paragraph_styled`](crate::FlowDocument::push_paragraph_styled).
///
/// Bold and italic are *synthetic* effects: bold uses PDF fill+stroke mode; italic
/// applies a 12° shear matrix.  Both work with any single-font TTF/OTF including
/// CJK fonts — no separate bold/italic font file is required.
#[derive(Clone, Debug)]
pub struct InlineSpan {
    /// The text for this run.
    pub text: String,
    /// Synthetic bold (fill+stroke render mode with proportional stroke width).
    pub bold: bool,
    /// Synthetic italic (12° horizontal shear via text matrix).
    pub italic: bool,
    /// Fill color (RGB or CMYK) in `0.0..=1.0`. Default: black.
    pub color: crate::Color,
}

/// Horizontal alignment for Flow body paragraphs.
#[derive(Clone, Copy, Debug, Default)]
pub enum FlowTextAlignment {
    /// Align text to the left content edge.
    #[default]
    Left,
    /// Center each measured line within the content width.
    Center,
    /// Align each measured line to the right content edge.
    Right,
}

/// Strategy used to determine the widths of columns in [`TableOptions`].
#[derive(Clone, Debug)]
pub enum TableColumnWidths {
    /// Measure the widest unwrapped value in each column, then scale down if needed.
    Intrinsic,
    /// Explicit widths in PDF points, one value per column.
    Fixed(Vec<f32>),
    /// Relative weights, one value per column. Values are normalized to content width.
    Fractions(Vec<f32>),
}

/// Layout options for [`FlowDocument::push_table`](crate::FlowDocument::push_table).
#[derive(Clone, Debug)]
pub struct TableOptions {
    /// Column-width strategy. Defaults to [`TableColumnWidths::Intrinsic`].
    pub column_widths: TableColumnWidths,
    /// Padding on each side of every cell, in PDF points. Default: `4.0`.
    pub cell_padding: f32,
    /// Number of leading rows to repeat after a page break. Default: `0`.
    pub header_rows: usize,
    /// Keep the complete table with the first following body line when the
    /// table fits on one page. Default: `false`.
    pub keep_with_next: bool,
    /// Optional minimum width in points for each column. Default: `None`.
    pub min_column_widths: Option<Vec<f32>>,
    /// Optional maximum width in points for each column. Default: `None`.
    pub max_column_widths: Option<Vec<f32>>,
    /// RGB border color. Default: light gray `[0.7, 0.7, 0.7]`.
    pub border_color: [f32; 3],
    /// Border line width in PDF points. Set to `0.0` to omit borders. Default: `0.5`.
    pub border_width: f32,
}

/// Resolved column widths used by a table layout.
#[derive(Clone, Debug)]
pub struct TableWidthAllocation {
    /// Width of each column in PDF points.
    pub widths: Vec<f32>,
    /// Available width between the document's left and right margins.
    pub content_width: f32,
}

/// A flow-layout table cell with an optional horizontal span.
#[derive(Clone, Debug)]
pub struct FlowTableCell {
    /// Cell text. Newlines are treated as explicit line breaks.
    pub text: String,
    /// Number of adjacent columns occupied by this cell. Default: `1`.
    pub colspan: usize,
    /// Number of adjacent rows occupied by this cell. Default: `1`.
    pub rowspan: usize,
    /// Optional per-cell padding. When `None`, [`TableOptions::cell_padding`] is used.
    pub padding: Option<f32>,
    /// Horizontal alignment within the cell.
    pub alignment: TableCellAlignment,
}

/// A block that can be placed inside a [`FlowTableBlockCell`].
#[derive(Clone, Debug)]
pub enum FlowTableCellBlock {
    /// A paragraph-like text block. Newlines are treated as explicit breaks.
    Text(String),
    /// A one-level nested table rendered inside the parent cell.
    NestedTable {
        rows: Vec<Vec<FlowTableCell>>,
        options: TableOptions,
    },
}

/// A table cell whose content is a sequence of text and nested-table blocks.
///
/// This is an additive API beside [`FlowTableCell`], so existing struct
/// literals remain source-compatible. The first implementation supports
/// single-page outer tables, one nesting level, and no outer row spans.
#[derive(Clone, Debug)]
pub struct FlowTableBlockCell {
    /// Blocks rendered from top to bottom inside the cell.
    pub blocks: Vec<FlowTableCellBlock>,
    /// Number of adjacent columns occupied by this cell. Default: `1`.
    pub colspan: usize,
    /// Optional per-cell padding. When `None`, [`TableOptions::cell_padding`]
    /// is used.
    pub padding: Option<f32>,
    /// Horizontal alignment for text blocks in this cell.
    pub alignment: TableCellAlignment,
}

impl FlowTableBlockCell {
    /// Creates a cell containing one text block.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            blocks: vec![FlowTableCellBlock::Text(text.into())],
            colspan: 1,
            padding: None,
            alignment: TableCellAlignment::Left,
        }
    }

    /// Creates a cell containing one nested table block.
    pub fn nested_table(rows: Vec<Vec<FlowTableCell>>, options: TableOptions) -> Self {
        Self {
            blocks: vec![FlowTableCellBlock::NestedTable { rows, options }],
            colspan: 1,
            padding: None,
            alignment: TableCellAlignment::Left,
        }
    }

    /// Appends a block after the cell's existing blocks.
    pub fn with_block(mut self, block: FlowTableCellBlock) -> Self {
        self.blocks.push(block);
        self
    }

    /// Sets the number of adjacent columns occupied by this cell.
    pub fn with_colspan(mut self, colspan: usize) -> Self {
        self.colspan = colspan;
        self
    }

    /// Sets per-cell padding in PDF points.
    pub fn with_padding(mut self, padding: f32) -> Self {
        self.padding = Some(padding);
        self
    }

    /// Sets horizontal alignment for text blocks.
    pub fn with_alignment(mut self, alignment: TableCellAlignment) -> Self {
        self.alignment = alignment;
        self
    }
}

/// Horizontal alignment for a flow-layout table cell.
#[derive(Clone, Copy, Debug, Default)]
pub enum TableCellAlignment {
    /// Align text to the left padding edge.
    #[default]
    Left,
    /// Center text within the cell.
    Center,
    /// Align text to the right padding edge.
    Right,
}

impl FlowTableCell {
    /// Creates a single-column cell.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            colspan: 1,
            rowspan: 1,
            padding: None,
            alignment: TableCellAlignment::Left,
        }
    }

    /// Creates a cell spanning `colspan` adjacent columns.
    pub fn spanning(text: impl Into<String>, colspan: usize) -> Self {
        Self {
            text: text.into(),
            colspan,
            rowspan: 1,
            padding: None,
            alignment: TableCellAlignment::Left,
        }
    }

    /// Sets the horizontal alignment for this cell.
    pub fn with_alignment(mut self, alignment: TableCellAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// Sets per-cell padding in PDF points.
    pub fn with_padding(mut self, padding: f32) -> Self {
        self.padding = Some(padding);
        self
    }

    /// Sets the number of adjacent rows occupied by this cell.
    pub fn with_rowspan(mut self, rowspan: usize) -> Self {
        self.rowspan = rowspan;
        self
    }

    /// Sets the number of adjacent columns occupied by this cell.
    pub fn with_colspan(mut self, colspan: usize) -> Self {
        self.colspan = colspan;
        self
    }
}

impl Default for TableOptions {
    fn default() -> Self {
        Self {
            column_widths: TableColumnWidths::Intrinsic,
            cell_padding: 4.0,
            header_rows: 0,
            keep_with_next: false,
            min_column_widths: None,
            max_column_widths: None,
            border_color: [0.7, 0.7, 0.7],
            border_width: 0.5,
        }
    }
}

impl InlineSpan {
    /// Plain black text.
    pub fn plain(text: impl Into<String>) -> Self {
        InlineSpan {
            text: text.into(),
            bold: false,
            italic: false,
            color: crate::Color::Rgb([0.0; 3]),
        }
    }
    /// Bold text.
    pub fn bold(text: impl Into<String>) -> Self {
        InlineSpan {
            text: text.into(),
            bold: true,
            italic: false,
            color: crate::Color::Rgb([0.0; 3]),
        }
    }
    /// Italic text.
    pub fn italic(text: impl Into<String>) -> Self {
        InlineSpan {
            text: text.into(),
            bold: false,
            italic: true,
            color: crate::Color::Rgb([0.0; 3]),
        }
    }
    /// Colored text (bold and italic both false).
    pub fn colored(text: impl Into<String>, color: impl Into<crate::Color>) -> Self {
        InlineSpan {
            text: text.into(),
            bold: false,
            italic: false,
            color: color.into(),
        }
    }
}
