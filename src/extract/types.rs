//! Public fragment, character and warning types.

/// A text fragment extracted from a page content stream.
///
/// Returned by [`crate::Document::extract_text_runs`].
///
/// ## Bounding box
///
/// The fields `x`, `y`, `width`, `height` form the text run's bounding box:
///
/// ```text
/// y + height  ┌──────────────────────────────┐
///             │   ascenders (cap/diacritic)  │
/// y (baseline)├──────────────────────────────│ ← text sits on this line
///             │   descenders (g, p, y…)      │
/// y - height×D└──────────────────────────────┘
///             x                    x + width
/// ```
///
/// * `(x, y)` — baseline origin in PDF points (bottom-left page origin).
/// * `width`  — advance-width sum; actual ink may be slightly narrower.
/// * `height` — full em height (`font_size`); actual ascent/descent split
///   depends on the typeface. For a typical Latin font, the cap top is
///   approximately `y + 0.7 * font_size`.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct TextFragment {
    /// Decoded Unicode text.
    pub text: String,
    /// Left edge of the run in PDF points (origin: bottom-left of visible page area).
    /// For ordinary horizontal text this starts at the text baseline's origin.
    pub x: f32,
    /// Bottom edge of the run in PDF points. For ordinary horizontal text,
    /// this is the baseline height.
    pub y: f32,
    /// Estimated text width in PDF points, computed from the font's advance widths.
    pub width: f32,
    /// Approximate text height in PDF points (equals `font_size`, the full em height).
    ///
    /// The baseline is at `y`; the em square extends from approximately
    /// `y - descender_fraction * font_size` to `y + ascender_fraction * font_size`.
    pub height: f32,
    /// Counter-clockwise text-line orientation in degrees after page rotation normalization.
    ///
    /// `0.0` is ordinary horizontal text; `90.0` and `270.0` identify the common
    /// vertical-writing orientations.  This describes the text baseline direction,
    /// not the axis-aligned bounding-box orientation.
    pub rotation_degrees: f32,
    /// Font size in PDF points.
    pub font_size: f32,
    /// PDF resource name of the font at this position (e.g. `"HR0"`, `"F1"`).
    pub font_name: String,
    /// RGB fill color at this position, each component in `0.0..=1.0`.
    /// Defaults to black `[0.0, 0.0, 0.0]` when no color operator precedes the text.
    pub color: [f32; 3],
    /// Effective non-stroking opacity from the active `/ExtGState` (`/ca`).
    /// Defaults to `1.0` when no opacity graphics state is active.
    pub opacity: f32,
    /// `true` if the text render mode is 3 (invisible / OCR search layer).
    pub invisible: bool,
    /// `true` when the font name indicates a bold weight
    /// (keywords: Bold, Heavy, Black, Semibold, Demibold, Extrabold).
    pub is_bold: bool,
    /// `true` when the font name indicates italic or oblique style
    /// (keywords: Italic, Oblique, Slanted).
    pub is_italic: bool,
    /// Font family name derived from the PostScript `/BaseFont` entry,
    /// with subset prefix (e.g. `"ABCDEF+"`) and style suffixes stripped.
    /// Empty string when no `/BaseFont` is present in the font dictionary.
    pub font_family: String,
    /// Full PostScript base font name (subset prefix stripped).
    /// Examples: `"Helvetica-BoldOblique"`, `"NotoSansJP-Regular"`.
    /// Empty string when no `/BaseFont` is present in the font dictionary.
    pub base_font: String,
    /// Advance width of the space glyph (U+0020) in PDF points at this fragment's font size.
    /// Zero when the font has no space glyph mapped in its ToUnicode table.
    ///
    /// Callers can compare `next.x - (prev.x + prev.width)` against `prev.space_advance`
    /// to decide whether the gap between two adjacent fragments represents a word space
    /// (gap ≥ space_advance × threshold) or tight character spacing (no space needed).
    pub space_advance: f32,
    /// Raw font size from the `Tf` operator, before any `Tm` matrix scaling.
    /// Equals `font_size` when the active text matrix is a pure translation (scale = 1).
    pub tf_font_size: f32,
    /// Y-axis scale factor from the most recent `Tm` matrix: `√(c² + d²)`.
    /// `font_size ≈ tf_font_size × tm_y_scale` (CTM scaling is not included here).
    /// Useful when the PDF uses a pattern like `1 Tf  9 0 0 9 x y Tm` where `Tf`
    /// emits size 1 and the actual visual size comes entirely from the Tm matrix.
    pub tm_y_scale: f32,
    /// Zero-based index into the page `/Contents` array identifying which content
    /// stream produced this fragment.  `None` for fragments extracted from Form
    /// XObjects or whenever source tracking is unavailable.
    ///
    /// Use together with [`source_op_start`](Self::source_op_start) and
    /// [`source_op_end`](Self::source_op_end) to locate the originating `Tj`/`TJ`
    /// operator for [`PageHandle::replace_text_fragments`](crate::PageHandle::replace_text_fragments).
    pub source_stream: Option<usize>,
    /// Byte offset of the first byte of the `Tj` or `TJ` keyword in the
    /// decompressed content stream identified by `source_stream`.
    pub source_op_start: Option<usize>,
    /// Byte offset one past the last byte of the `Tj`/`TJ` keyword
    /// (i.e. `source_op_start + 2` for both operators).
    ///
    /// ## When `source_op_end` is `None`
    ///
    /// This field is `None` in two situations:
    ///
    /// 1. **Per-character encoding** — the PDF encodes each character with its own
    ///    `Td`/`Tj` pair (common in some Japanese generators).  Because there is no
    ///    single operator to suppress, batch suppression silently skips these
    ///    fragments (the returned count `n` is not incremented).
    ///
    /// 2. **Unsupported XObject nesting** — the fragment came from a deeply-nested
    ///    Form XObject whose stream could not be located during extraction.
    ///
    /// Use [`PageHandle::can_suppress_fragment`](crate::PageHandle::can_suppress_fragment) to detect unsuppressible fragments
    /// before calling [`PageHandle::replace_text_fragments_batch`](crate::PageHandle::replace_text_fragments_batch) or
    /// [`PageHandle::replace_text_fragments_batch_opts`](crate::PageHandle::replace_text_fragments_batch_opts).
    /// For per-character PDFs, fall back to an **overlay approach**: draw a cover
    /// rectangle with [`PageHandle::add_rect`](crate::PageHandle::add_rect) and place translated text on top
    /// with [`PageHandle::add_text`](crate::PageHandle::add_text).
    pub source_op_end: Option<usize>,
    /// `lopdf` `ObjectId` `(object_number, generation_number)` of the Form XObject
    /// stream that produced this fragment.  `None` for fragments extracted from page
    /// content streams.  When set, `source_stream` is `None`.
    ///
    /// Pass to [`PageHandle::replace_text_fragments`](crate::PageHandle::replace_text_fragments) alongside `source_op_start` /
    /// `source_op_end` to suppress this fragment's originating operator inside the
    /// XObject stream.
    pub source_xobject: Option<(u32, u16)>,
    /// X coordinate of the most recent `Tm` operator in the enclosing BT block,
    /// in PDF points (page space, same coordinate system as [`x`](Self::x)).
    ///
    /// Unlike `x`, this value **does not advance** after `Tj`/`TJ` rendering or
    /// `Td`/`TD` relative moves — it is updated only when a new `Tm` sets an
    /// absolute text position.
    ///
    /// **Use case — column alignment:** PDFs that lay out vertically-aligned labels
    /// using a single BT block with `Td 0 -line_height` between rows accumulate
    /// glyph advances in `x`, causing row-by-row x drift.  All fragments in the
    /// same BT block share the same `tm_origin_x`, which is the intended left-margin
    /// anchor.  Use `tm_origin_x` instead of `x` when placing replacement text for
    /// column-aligned content.
    ///
    /// `None` when no `Tm` operator preceded the first `Tj` in this BT block.
    pub tm_origin_x: Option<f32>,
    /// Y coordinate of the most recent `Tm` operator.
    /// Paired with [`tm_origin_x`](Self::tm_origin_x); see its documentation.
    pub tm_origin_y: Option<f32>,
    /// X-scale from the most recent `Tm` matrix: √(a² + b²), where `a b c d e f Tm`.
    ///
    /// For axis-aligned Tm (no rotation) this equals the horizontal scaling factor applied
    /// to glyph advances and `Td` offsets.  Combined with `tm_origin_x`, it lets callers
    /// recover the logical column position of a fragment even when the PDF uses `font_size=1`
    /// with a large Tm scale (a common pattern in typesetting software).
    ///
    /// `None` when no `Tm` operator preceded the first `Tj` in this BT block (same guard
    /// as `tm_origin_x`).
    pub tm_x_scale: Option<f32>,
    /// X position of the text line matrix (T_lm) at the start of this `Tj`.
    ///
    /// Unlike `tm_origin_x` (set only by `Tm` and never changed by `Td`), this field
    /// reflects the T_lm after every `Td` operator, giving the **row anchor** for each
    /// Td-based line in a BT block.
    ///
    /// **Coordinate layer summary:**
    /// - `tm_origin_x` — BT-block column anchor; set only by `Tm`
    /// - `tm_lm_x` — row anchor; updated by both `Tm` and `Td`; use for in-place translation
    /// - `x` — visual glyph-start position; equals `tm_lm_x` for the first `Tj` after each
    ///   `Td`, then advances as subsequent `Tj` operators accumulate
    ///
    /// `None` when no `Tm` preceded the first `Tj` in this BT block.
    pub tm_lm_x: Option<f32>,
    /// Y position of the text line matrix (T_lm). Paired with [`tm_lm_x`](Self::tm_lm_x).
    pub tm_lm_y: Option<f32>,
}

/// Why a content stream or Form XObject was not fully decoded during text extraction.
#[non_exhaustive]
#[derive(Debug, Clone)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub enum WarningKind {
    /// `decompress()` failed; raw stream content was used as a best-effort fallback.
    /// This can occur with AES-256 encrypted PDFs where lopdf has already decoded the
    /// stream during password loading, leaving decoded bytes with the Filter entry intact.
    StreamDecompressFailed,
    /// A Form XObject could not be decoded (decompression failed and content was empty).
    XObjectSkipped,
    /// A Type0/CIDFont had no usable `/ToUnicode` CMap. Text may have been
    /// decoded with the Identity-H/V best-effort fallback instead.
    MissingToUnicodeCMap,
    /// A font resource used a missing or unsupported `/Subtype` and was skipped.
    /// Text that references the font is therefore not represented in the result.
    UnsupportedFontSubtype,
    /// A Type0 font uses `/Identity-V`; extraction may recover text, but vertical
    /// writing metrics and full vertical reflow are not supported by this API.
    UnsupportedVerticalWriting,
}

/// One glyph of extracted text with its own box, for text-selection layers
/// and precise search highlights.
///
/// Returned by [`crate::Document::extract_text_chars`]. Coordinates use the
/// same page-local space as [`TextFragment`]: PDF points, origin at the
/// bottom-left of the visible page, after CropBox, `/UserUnit` and `/Rotate`.
/// For a top-left origin (as image rasters use), see
/// [`TextChar::bbox_top_left`].
///
/// Positions follow the PDF text model exactly for each glyph: advance
/// widths from the font, `Tc` character spacing, `Tw` word spacing (on
/// single-byte code 32), `Tz` horizontal scaling, `TJ` adjustments and
/// `Ts` rise. Vertical fonts (`Identity-V` and other `-V` CMaps) advance
/// down the page by `/W2` / `/DW2` and place each glyph's box around the
/// vertical origin as the renderer does.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct TextChar {
    /// Unicode text of the glyph. Usually one character; a ligature glyph
    /// gives its letters (`"fi"`), and a ToUnicode entry may map one glyph
    /// to several characters.
    pub text: String,
    /// Glyph origin: the baseline start for horizontal text, the vertical
    /// origin (top centre) for vertical text.
    pub origin: [f32; 2],
    /// Distance to the next glyph's origin along the writing direction, in
    /// points, including `Tc` / `Tw` (not `TJ` adjustments).
    pub advance: f32,
    /// Axis-aligned box `[x, y, width, height]` enclosing [`quad`](Self::quad).
    pub bbox: [f32; 4],
    /// The glyph's em box (font ascent to descent, by the advance width) as
    /// four corners `[x1, y1, x2, y2, x3, y3, x4, y4]`: start-bottom,
    /// end-bottom, end-top, start-top in the glyph's own orientation. Use it
    /// instead of `bbox` for rotated or skewed text.
    pub quad: [f32; 8],
    /// Counter-clockwise writing direction in degrees, measured in the
    /// page-local space above: `0` for left-to-right text on an upright
    /// page, `270` for top-to-bottom vertical text.
    pub rotation_degrees: f32,
    /// `true` for glyphs of a vertical-writing font.
    pub vertical: bool,
    /// Effective font size in points.
    pub font_size: f32,
    /// `true` if the text render mode is 3 (invisible, e.g. an OCR layer).
    pub invisible: bool,
    /// Index of the [`TextFragment`] this glyph belongs to, in the order
    /// [`crate::Document::extract_text_runs`] returns them for the same
    /// page. Use it to group glyphs into runs and lines.
    pub fragment: usize,
}

impl TextChar {
    /// [`bbox`](Self::bbox) with a top-left origin: `[x, top, width, height]`
    /// where `top = page_height - (y + height)`. `page_height` is the height
    /// of the displayed page in points, as returned by
    /// [`crate::Document::page_size`].
    pub fn bbox_top_left(&self, page_height: f32) -> [f32; 4] {
        let [x, y, w, h] = self.bbox;
        [x, page_height - (y + h), w, h]
    }
}

/// A non-fatal issue encountered while extracting text from a page.
#[non_exhaustive]
#[derive(Debug, Clone)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct ExtractionWarning {
    /// Category of the warning.
    pub kind: WarningKind,
    /// PDF object ID of the problematic stream (`(object_number, generation_number)`).
    pub stream_id: Option<(u32, u16)>,
    /// Human-readable description.
    pub message: String,
}
