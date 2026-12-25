# harumi — API Overview

## Choosing the layer

Use this API when you are starting from an existing PDF and need position-aware
text extraction or CJK-safe write-back. `pdfium-render` remains the optional
choice for viewer rendering, `genpdf`/`printpdf` for independent new-document
generation, `lopdf` for direct object surgery, `unpdf`/`pdf_oxide` for bulk
reading, and `pdf-writer` for minimal low-level writing. harumi can be combined
with those tools; it is not a claim to replace every PDF workload.

## Core API

```rust
// Load
let mut doc = Document::from_file("path/to/file.pdf")?;
let mut doc = Document::from_bytes(&bytes)?;

// Font embedding (one per font file; reuse the handle across pages)
let font: FontHandle = doc.embed_font(ttf_bytes)?;

// Page size (PDF points, width × height)
let (width, height) = doc.page(1)?.size()?;

// Invisible text — for OCR text layers
doc.page(1)?.add_invisible_text(text, font, [x, y], size)?;

// Visible text — for watermarks, stamps, annotations
doc.page(1)?.add_text(text, font, [x, y], size, [r, g, b])?;

// Batch placement (one subsetting pass — efficient for OCR output)
doc.page(1)?.add_invisible_text_runs(&[
    TextRun { text: "line one".into(), font, x: 72.0, y: 700.0, font_size: 11.0, render_mode: 3, color: [0.0; 3] },
    TextRun { text: "line two".into(), font, x: 72.0, y: 685.0, font_size: 11.0, render_mode: 3, color: [0.0; 3] },
])?;

// Search: one match per occurrence, one box per line it covers
let options = SearchOptions::default();   // or .case_sensitive(true).whole_word(true)
let hits: Vec<TextMatch> = doc.find_text(n, "annual report", &options)?;
let hits = doc.find_text_all("annual report", &options)?;
let page: TextPage = doc.text_page(n)?;   // read once, then page.find(query, &options)

// Page structure (no feature gate)
doc.page_count()                          // u32
doc.rotate_page(n, degrees)?;             // multiple of 90; accumulates
doc.remove_page(n)?;                      // cannot remove the last page
doc.insert_blank_page(after, (w, h))?;    // after=0 prepends
doc.reorder_pages(&[new_order...])?;      // 1-indexed old page numbers
doc.extract_pages(&[n1, n2, ...])?;       // new Document with selected pages

// Create from scratch
Document::new((w, h))?;                   // blank 1-page PDF

// Merge documents (inherited resources and form fields come along)
doc.merge_from(other)?;             // append other's pages to end
doc.insert_pages_from(after, other)?; // insert at any position (0 prepends)

// Annotations
let annots: Vec<Annotation> = doc.annotations(n)?;     // subtype, rect, contents, field name…
doc.remove_annotations(n, |a| a.subtype == "Text")?;   // also popups and form field entries
doc.flatten_annotations(None)?;   // draw appearances into page content (None = all pages)
doc.flatten_form()?;              // widgets only; `render` builds missing appearances

// Save
doc.save("output.pdf")?;
doc.save_to_bytes()?;   // in-memory variant
doc.save_to_bytes_with_options(SaveOptions::compact())?; // prune + compress + object streams
doc.save_incremental(&original_bytes)?; // append changes only; signatures stay valid

// Object-level access (any object, trailer, catalog) via the re-exported lopdf
let raw: &harumi::lopdf::Document = doc.as_lopdf();
doc.as_lopdf_mut().catalog_mut()?.set("PageLayout", harumi::lopdf::Object::Name(b"TwoColumnLeft".to_vec()));

// Extract text from existing PDFs (CID + standard simple fonts)
let runs: Vec<TextFragment> = doc.extract_text_runs(page_number)?;
// `run.rotation_degrees` preserves common 90°/270° text direction.
// `run.color` and `run.opacity` expose the active fill style when present.

// Bulk semantic extraction — page numbers and empty pages are preserved
let pages: Vec<(u32, Vec<TextChunk>)> = doc.extract_all_text_chunks()?;
let markdown: String = doc.extract_all_as_markdown()?;
// Markdown contains `<!-- page: N -->` markers for every page.

// Bulk extraction with page-local diagnostics
let pages: Vec<PageTextExtraction> = doc.extract_all_text_runs_verbose()?;
// `pages[i].warnings` keeps missing ToUnicode/decompression issues attached
// to the source page instead of silently discarding them.

// Bounded/resumable page batches
doc.for_each_text_runs_verbose_batch(50, |batch| {
    persist_page_batch(batch)?;
    Ok(())
})?;
let retry = doc.extract_text_runs_verbose_page_range(101, 150)?;

// Auditable high-level structure changes
let before: StructureAudit = doc.audit_structure()?;
doc.set_metadata(&PdfMetadata { title: Some("Updated".into()), ..Default::default() })?;
let report: MutationReport = doc.mutation_report(&before)?;
assert!(report.changed_fields.iter().any(|field| field == "has_metadata"));

// Bounded repair: valid direct/indirect contents are preserved; malformed
// top-level values are replaced with an empty stream and reported.
let repair: RepairReport = doc.repair_page_contents(1)?;
for warning in repair.warnings {
    eprintln!("repair warning: {}", warning.message);
}
// A missing page /Resources entry is materialized from the page-tree
// inheritance chain when available; invalid explicit values are reported.
let resources_repair: RepairReport = doc.repair_page_resources(1)?;

// Optional JSON envelope for ETL/RAG handoff
let json: String = doc.extract_all_text_runs_json()?; // requires `json`
// Top-level schema: `harumi-extraction-v1`; pages retain empty-page entries.

// Include non-fatal diagnostics such as missing ToUnicode CMaps or skipped streams.
let (runs, warnings) = doc.extract_text_runs_verbose(page_number)?;

// PDF metadata (/Info dictionary)
let meta: PdfMetadata = doc.metadata()?;
doc.set_metadata(&PdfMetadata { title: Some("...".into()), ..Default::default() })?;

// Replace text in existing content stream; returns match count
let n: usize = doc.page(1)?.replace_text(old_text, new_text, font)?;
let n: usize = doc.page(1)?.replace_text_preserve_font(old_text, new_text)?;
let n: usize = doc.page(1)?.can_replace_text(old_text, new_text)?;
let n: usize = doc.page(1)?.replace_text_resubset(old, new, font_bytes)?;

// Link annotations (no feature gate)
doc.page(1)?.add_link_url([x, y, w, h], "https://example.com")?;
doc.page(1)?.add_link_internal([x, y, w, h], target_page)?;

// Document outline / bookmarks
doc.add_bookmark("Section Title", page, y)?;

// Markup annotations
doc.page(1)?.add_highlight([x, y, w, h], [r, g, b])?;
doc.page(1)?.add_underline([x, y, w, h], [r, g, b])?;
doc.page(1)?.add_strikeout([x, y, w, h], [r, g, b])?;
doc.page(1)?.add_squiggly([x, y, w, h], [r, g, b])?;
doc.page(1)?.add_sticky_note([x, y], "comment text")?;

// AcroForm
let fields: Vec<FormField> = doc.form_fields()?;
let n: usize = doc.fill_form(&[("field_name", "value")])?;
let n: usize = doc.fill_form_with_font(&[("name", "山田 太郎")], font)?; // non-Latin text

// Images a page draws, as PNG / JPEG bytes (`image` feature)
let images: Vec<PageImage> = doc.extract_page_images(n)?;

// Markdown (reading order, headings, tables)
let md: String = doc.extract_as_markdown(n)?;

// Remove content from the file (not only cover it), and strip hidden data
let removed = doc.page(n)?.redact_content(&[[x, y, w, h]])?;
let report = doc.sanitize()?;
doc.remove_attachment("data.csv")?;

// Page labels (i, ii, 1, 2 ...)
let labels: Vec<PageLabel> = doc.page_labels()?;
doc.set_page_labels(&labels)?;

// Large or remote files: read only the objects a page needs
let mut lazy = LazyDocument::open(FileSource::open("big.pdf")?)?;
let page = lazy.load_page(1)?;

// Page boxes
let cb: Option<[f32; 4]> = doc.page(1)?.crop_box()?;
doc.page(1)?.set_crop_box([x, y, w, h])?;

// Password protection
Document::from_file_with_password(path, password)?;
doc.set_encryption(user_pw, owner_pw)?;
```

---

## Coordinate System

Coordinates are in **PDF points** (1 pt = 1/72 inch), origin at the **bottom-left** of the
visible page area. Extraction normalizes inherited `CropBox`/`MediaBox` origins, `/UserUnit`,
and right-angle page `/Rotate` into that local coordinate system. Content writing APIs still
accept the source PDF's ordinary page coordinates; use the page box and rotation metadata when
placing new content on rotated or cropped pages.

For OCR tools that output pixel coordinates from the top-left, use the `ocr` feature helper:

```rust
harumi = { version = "1", features = ["ocr"] }
```

```rust
let pdf_y = harumi::ocr::hocr_y_to_pdf(pixel_y, page_height_pts, image_dpi);
let pdf_x = harumi::ocr::hocr_x_to_pdf(pixel_x, image_dpi);
let pt    = harumi::ocr::pixel_size_to_pt(pixel_size, image_dpi);
```

---

## Feature Flags

| Flag | What it enables |
|---|---|
| *(default)* | Text overlay, font embedding, `add_text_box`, metadata, annotations, AcroForm, page ops |
| `draw` | `add_rect`, `add_line`, `add_rect_stroke`, `add_polygon`, `add_ellipse`, `add_path` |
| `image` | `add_image`, `add_image_with_opacity`, `extract_page_image`, `extract_page_images` (enables `draw`; add `jbig2` / `jpx` to decode those images) |
| `ocr` | `ocr::hocr_y_to_pdf`, `ocr::hocr_x_to_pdf`, `ocr::pixel_size_to_pt` |
| `flow` | `FlowDocument` builder with auto-pagination, tables, nested blocks, headers/footers, page footnotes, inline styling, fallback fonts, and widow/orphan controls |
| `html` | `render_html_to_pdf` — HTML → PDF with shared Flow paragraph controls (enables `flow`) |
| `svg` | Supported SVG subset → one vector PDF page |
| `digital-signature` | `verify_signatures`, `add_signature_field`, `sign_document` |
| `json` | Versioned bulk-extraction JSON |
| `render` | `Document::render_page`, `render_size`, `RenderOptions`, `RenderCache`, `fallback_families` — Pure Rust rasterization to RGBA8 |
| `jpx` | Built-in JPEG 2000 (`JPXDecode`) decoding for `render` (Rust 1.92) |
| `jbig2` | Built-in JBIG2 (`JBIG2Decode`) decoding for `render` (Rust 1.92) |
| `standard-fonts` | Built-in substitutes for the non-embedded standard 14 fonts (about 290 KB) |
| `cjk-gb1`, `cjk-cns1`, `cjk-korea1` | Adobe-GB1 / CNS1 / Korea1 CID → Unicode tables (about 38 / 28 / 23 KB) for non-embedded Chinese / Korean CID fonts under `Identity-H/V` without `/ToUnicode`, used by extraction and rendering (Adobe-Japan1 is always built in) |
| `cjk-tables` | `cjk-gb1` + `cjk-cns1` + `cjk-korea1` |
| `render-full` | `render` + `jpx` + `jbig2` + `standard-fonts` + `cjk-tables` |

The MSRV is Rust 1.88. Only `jpx`, `jbig2` and `render-full` need Rust 1.92.

---

## Supported Fonts

| Font format | Status |
|---|---|
| TrueType (`.ttf`, `sfntVersion = 0x00010000`) | Fully supported — pure-Rust subsetting |
| TrueType Collections (`.ttc`) | Fully supported — face index via `embed_font_at(bytes, face_index)` |
| OpenType with CFF outlines (`.otf`, `OTTO`) | Accepted — embedded as-is (no subsetting) |

For CJK, use the TrueType variant of [Noto Sans CJK](https://github.com/notofonts/noto-cjk):

```
NotoSansCJKjp-Regular.ttf  (Japanese)
NotoSansCJKsc-Regular.ttf  (Simplified Chinese)
NotoSansCJKtc-Regular.ttf  (Traditional Chinese)
NotoSansCJKkr-Regular.ttf  (Korean)
```

---

## Internals

```
harumi
├── lopdf v0.48          — parse and modify existing PDF object graph
├── skrifa               — font metadata and glyph metrics
├── [internal TTF subsetter] — pure-Rust TrueType subsetting (no external crates)
└── tiny-skia (`render`)  — rasterization
```

Flow/HTML generation is a new-document typesetting path. It does not promise
pixel-identical reproduction of an existing PDF. For translation overlays,
text that intersects an image preserves the image and is reported as a Major
`image_overlap` issue; background restoration and automatic relocation are not
performed.

Subsetting is **deferred**: `embed_font()` stores raw TTF bytes; at `save()` time, harumi
collects all characters used across every page, subsets once per font, and writes everything
in one pass.

Extraction is best-effort for malformed or underspecified PDFs. In particular, a Type0/CIDFont
without a usable `/ToUnicode` CMap may use an Identity-H/V fallback. Use
`extract_text_runs_verbose()` when the distinction between decoded text and inferred text matters.
The verbose API also reports `WarningKind::UnsupportedFontSubtype` when a font resource has a
missing or unsupported `/Subtype`; text using that font is skipped rather than reported as
successfully decoded. It reports `WarningKind::UnsupportedVerticalWriting` for Type0 fonts using
`/Identity-V` as a boundary diagnostic. Basic `/DW2`/`/W2` vertical metrics and common 90°/270°
placement are supported; complex vertical reflow and mixed composition remain best-effort.
The `TextFragment` bounding box is axis-aligned and may require visual verification.

`TextFragment::opacity` is the effective non-stroking alpha from `/ExtGState /ca` at the page or
directly processed Form XObject level. Deeply nested XObjects and mixed per-glyph styles remain
best-effort and should be checked with a renderer.
