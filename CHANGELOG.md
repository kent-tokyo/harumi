# Changelog

All notable changes to this project will be documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [Unreleased]

## [1.39.2] - 2027-01-02

### Fixed

- Text extraction no longer drops a whole `/ToUnicode` CMap that holds
  non-UTF-8 bytes, such as a legacy-encoded font name in its `/CMapName`.
  Japanese PDFs of that kind were extracted as unrelated characters.

## [1.39.1] - 2027-01-02

### Fixed

- Text extraction: `Q` now restores the font and the rest of the text state that
  `q` saved. Text that relied on a font set before `q`, such as the digits in
  tables written by Microsoft Word, was dropped or decoded with the wrong font.

## [1.39.0] - 2027-01-02

### Changed

- lopdf is used without its `chrono-clock` feature, which compiled C++ on some
  targets. Code that relied on harumi to enable lopdf's `chrono` conversions
  has to enable that feature itself.

## [1.38.0] - 2027-01-01

### Documentation

- More guide pages on the site: Japanese text extraction, merge/split/rotate,
  HTML to PDF, translation with an LLM and a library comparison. Benchmark
  numbers on the guides now match the 1.37.1 results.
- Added `llms-full.txt` and `context7.json` for coding agents.

### Fixed

- `LazyDocument` no longer loops forever on a file over 512 MiB with an object
  that never ends; it reports the object as unreadable.
- `RenderCache` counts an entry once when two threads decode it at the same
  time, so it is no longer emptied early.

### Added

- `RenderedPage::pixel_to_page`: the matrix from rendered pixels to the page's
  drawing coordinates, through CropBox, `/Rotate`, `/UserUnit`, scale and region.
- Lean 4 proofs and TLA+ models in `formal/` (not part of the published crate).

### harumi-ai 0.12.0

- `ocr-backend` now uses [mojifolia](https://github.com/kent-tokyo/mojifolia)
  instead of `ocrs-cjk`, and runs it: `InputTextSource::Ocr(MojifoliaOcr)`
  translates a scanned PDF directly, and `MojifoliaOcr::recognize_pdf` returns the
  lines with their positions. The feature needs Rust 1.94.
- `InputTextSource::OcrJson` also reads mojifolia JSON. HierText JSON, as written
  by `ocrs-cjk`, still works.
- Fixed: translated OCR lines were reported as overflowing even when they fit.

### harumi-mcp 0.1.5

- Installable without Rust: MCP Bundles (`.mcpb`) for macOS, Windows x64 and
  Linux x64 on the "harumi-mcp v0.1.5" GitHub Release.
- New `--root <dir>` option sets the folder that tool paths are relative to.

## [1.37.1] - 2026-12-28

### Fixed

- Text extraction decodes Symbol and ZapfDingbats built-in encodings, GBK fonts,
  non-embedded Arial-like Identity fonts and CMaps with mixed code lengths, which
  came out as garbled or missing characters.
- Words are no longer split in justified or letter-spaced lines ("hav e"): a
  fragment's width now includes word and character spacing.
- Markdown no longer turns running columns into tables or contents-page entries
  into headings.
- `redact_content` also removes text drawn by tiling patterns.

## [1.37.0] - 2026-12-28

### Added
- OpenType/CFF fonts (`.otf`, CFF `.ttc`) are subset and embedded as CID-keyed CFF (#246).
- HTML tables can be nested; beyond 8 levels, or when too narrow, inner text is flowed instead of failing (#247).
- HTML `<col>` and cell `width` hints (`%`, `px`, `pt`) set column widths (#248).

### Fixed
- A short column next to long text is no longer squeezed by intrinsic table sizing (Flow and HTML) (#248).

### Documentation

- The crates.io and docs.rs front pages describe harumi by task (PDF to
  Markdown, CJK text layers, replacement, redaction, forms).
- The GitHub Pages site has task guides in English and Japanese, a sitemap and
  `llms.txt`; the WASM demo moved to `/demo/`.

### harumi-mcp 0.1.4

- New `pdf_to_markdown` tool converts a whole PDF to Markdown.
- Added `server.json` for the MCP Registry; `publish.yml` now publishes
  `harumi-mcp`.

## [1.36.4] — 2026-12-26

### Performance

- Tiled JPEG 2000 images are decoded one tile per thread (about 55% faster to render or extract).
- Large image masks and 1- to 8-bit images are converted on several threads (up to 50% faster on pages with very large masks).
- A gradient shading painted many times on a page is parsed once (about 35% faster on such pages).
- Faster sampled functions and CMYK conversion.

## [1.36.3] — 2026-12-26

### Security

- Redacted forms and images no longer survive in resources shared with other
  pages or inherited from `/Pages`; replacement text in shared property lists
  is erased, and XFA form data is removed.
- `extract_pages` writes only the objects the extracted pages use, and
  `extract_pages`, `merge_from`, `insert_pages_from` and `overlay_from` no
  longer carry redacted content along.
- `sanitize` follows action chains of any length, strips actions in direct
  dictionaries and removes XFA forms.
- Hostile images can no longer force huge allocations: CCITT `/Columns` is
  bounded, and JPEG, JPEG 2000 and JBIG2 data far larger than its image
  dictionary says is refused. Extreme image reduction no longer overflows.
- `verify_signatures` reports signature fields nested under other fields, and
  lists signatures with an unreadable `/ByteRange` or `/Contents` as invalid
  instead of leaving them out.

### Fixed

- Markdown extraction keeps two columns apart when the gutter between them is
  narrow, or when a wide block above or below hid it.
- Markdown extraction separates words set closer together.

## [1.36.2] — 2026-12-26

### Changed

- Redaction and compact saving (`SaveOptions::compact`) are faster: streams are
  compressed at zlib level 6 instead of 9, and redaction reads its output back
  only when that could fail. On 705 real PDFs redaction takes about 40% less
  time and compact saving about 35% less. The documents decode to the same
  content; the compressed bytes differ and are about 0.1% larger.

### Fixed

- Text in fonts whose glyphs are named after their character code (common in
  Type 3 fonts) is now read.
- Markdown extraction finds table columns across spanning subheadings, and
  splits columns of figures that no rule or header gap separates.

## [1.36.1] — 2026-12-26

### Security

- `redact_content` left text inside the groups of soft masks (`/ExtGState
  /SMask /G`) in the saved file, where it could still be extracted. The same
  content as in form XObjects is now removed from them, and soft masks that the
  page never sets are dropped. Files redacted with 1.36.0 or earlier should be
  redacted again from the original.

## [1.36.0] — 2026-12-25

### Added

- Text search with positions: `Document::find_text` and `find_text_all` return
  each match with its boxes, one per line; `Document::text_page` reads a page
  once for several searches. Phrases are found across text operators and line
  breaks (also hyphenated), ligatures and full-width forms match plain letters,
  and right-to-left, rotated and vertical text are searched. Options:
  `SearchOptions::case_sensitive` and `whole_word`.

### Changed

- `extract_page_images` decodes the images of a page on several threads and
  converts colours faster, returning the same bytes. A page with several images
  is extracted in less than half the time.
- Text replacement and redaction read each font once per call instead of once
  per Form XObject. On 705 real PDFs the total time is about 40% lower for
  replacement and 10% lower for redaction.
- `extract_text_chars` allocates less for each character.

### Fixed

- Text extraction ignored the `/FontMatrix` of Type3 fonts, so text from TeX
  (dvips) and similar producers was placed wrongly.
- Inline image data is no longer read as content operators, which could lose
  the graphics state and misplace all text that followed.
- Markdown extraction reads the invisible text layer of scanned (OCRed) pages
  instead of returning nothing.
- Markdown extraction separates words that are spaced only by character
  spacing.
- Markdown extraction no longer reads two long columns of running text between
  rules as a table, and splits a ruled one-column frame into columns by its
  spacing.

## [1.35.0] — 2026-12-25

### Added

- `PageImage::bbox`: where the page draws the image.

### Changed

- `extract_page_image` and `extract_page_images` (`image` feature) now return
  the images a page draws, in painting order, including inline images and
  images inside Form XObjects. All image filters and colour spaces are decoded
  (CCITT, LZW, RunLength, CMYK, Indexed, ICC-based, stencil masks and so on;
  JBIG2 and JPEG 2000 with the `jbig2` / `jpx` features). Images that are in
  `/Resources` but never drawn are no longer returned. The `image` feature now
  also depends on `jpeg-decoder` and `fax`.
- Rendering is faster with unchanged pixels: content streams are parsed with
  far fewer allocations, clip masks are reused, and large images are reduced
  on several threads. On 705 real PDFs the total render time is about 7% lower.
- Width tables for the standard 14 fonts are built one font at a time, on first
  use. The first text extraction in a process is faster.

### Fixed

- Markdown layout: a narrow box of notes beside the text is read as its own
  column instead of line by line into its neighbour, and list markers stay with
  their text.
- Markdown tables: chart labels, captions and source notes are kept out of
  tables, borders filled as thin slivers and drawn as frames are read, and
  contents pages stay text. On opendataloader-bench the overall score rises from
  0.892 to 0.900 and the table score from 0.783 to 0.818.

## [1.34.0] — 2026-12-25

### Added

- `Document::fill_form_with_font`: fill text and choice fields with an embedded
  font, so that Japanese and other non-Latin values show.

### Fixed

- `fill_form` writes appearance streams for filled fields (auto size, multiline
  wrapping, comb cells, alignment, `/MK` colours), so values show in viewers
  and printers that do not rebuild them.
- Check boxes and radio buttons use the field's own state names; a radio value
  selects one button and turns the others off.
- Choice fields accept a displayed option as well as its export value.
- Widgets missing from `/AcroForm /Fields` (or in a document with no
  `/AcroForm`) are found, filled and then listed.
- `form_fields` reports the inherited type and value for every widget of a
  field (radio buttons were `Unknown`).
- Text extraction: ligature glyph names such as `f_i` and `T_h` are read instead
  of dropped, and text is no longer lost where a page splits its `/Contents`
  streams between an operator and its operands.
- Markdown: narrow space characters separate words, drop caps join their word
  instead of merging the lines beside them, wide captions stay one paragraph,
  report codes in the top margin are not headings, and `Table of Contents` is.
  On opendataloader-bench the overall score rises from 0.884 to 0.892 and the
  heading score from 0.811 to 0.836.

### Security

- A small PDF with a `/ToUnicode` CMap that repeats one entry millions of times
  no longer takes over 1 GB of memory during text extraction (now about 0.4 GB
  at the 256 MiB decompression limit).
- `embed_font` followed by saving no longer panics or overflows the stack on a
  TrueType font with out-of-order glyph offsets or a very long chain of
  composite glyphs.

### Changed

- Saving with compression (`SaveOptions::compact`) compresses streams on
  several threads when a document has enough of them, with byte-identical
  output. On 705 real PDFs the total save time is about 14% lower.
- Function-based (Type 1) shadings are rasterised on several threads, with
  unchanged pixels. A page filled by one renders in less than half the time.
- Both use rayon's global thread pool; set `RAYON_NUM_THREADS=1` to keep to one
  thread.

## [1.33.4] — 2026-12-25

### Fixed

- Markdown tables: shaded tables with only column borders keep their columns and
  header cells, wrapped cell lines in padded tables join into one row, chart
  gridlines are no longer read as tables, and narrow two-column gutters are
  found.
- Markdown headings and contents: numbered running heads in the top margin are
  not headings, and lines ending in rising page numbers are not tables. On
  opendataloader-bench the overall score rises from 0.877 to 0.884 and the table
  score from 0.740 to 0.783.

### Changed

- Creating documents is faster with byte-identical output: font tables are
  located once per parsed font instead of once per measured character, and
  glyph ids and path points are written without temporary strings. On a 4-core
  machine, laying out 1,500 paragraphs took about 80% less time, adding text to
  50 pages 60% less, a 2,000-row HTML table 40% less and a large SVG 20% less.
- Extracting a whole document (`extract_all_text_runs`,
  `extract_all_text_runs_verbose`, `extract_text_runs_verbose_page_range`,
  `extract_all_text_chunks`, `extract_all_as_markdown`) reads the pages in
  parallel, with unchanged output. On 705 real PDFs (4 cores) the total time
  fell by 35% for text runs and 48% for Markdown; single-page files are not
  affected.
- Rendering draws large upright images on several threads, with unchanged pixels.
- Both use rayon's global thread pool; set `RAYON_NUM_THREADS=1` to keep to one
  thread.

## [1.33.3] — 2026-12-24

### Changed

- Streams are compressed and decompressed with `flate2`'s `zlib-rs` backend.
  Decoded data is unchanged, but the compressed bytes harumi writes may differ.
  Because Cargo features are additive, other users of `flate2` in the same build
  get this backend too.
- Text extraction builds CMap tables in one pass and no longer allocates a
  string per character for fonts without `/ToUnicode`.

## [1.33.2] — 2026-12-24

### Fixed

- Markdown extraction finds more tables: booktabs tables with narrow columns or
  empty cells, and no longer splits wrapped cells into extra rows or reads a
  chart's gridlines or a sidebar as a table.
- Markdown headings: contents entries stay separate lines rather than headings,
  author lists are not headings, and a chapter number set on its own line joins
  the title below it. On opendataloader-bench the overall score rises from
  0.861 to 0.877 and the table score from 0.626 to 0.740.

### Changed

- Page rendering is faster with unchanged pixels: upright images are drawn by a
  bit-exact replacement for the general bilinear blitter, the white page is
  allocated already filled, and PostScript and sampled functions allocate less.
  On 705 real PDFs the total render time is about 14% lower.
- Text extraction is faster with unchanged text: fonts shared by Form XObjects
  are read once per page, streams are no longer cloned before decoding, and page
  lookup and page geometry are no longer repeated. On the same corpus the total
  extraction time is about half.

## [1.33.1] — 2026-12-24

### Changed

- Shapes are written to content streams about twice as fast when converting large SVGs,
  with byte-identical output: coordinates no longer go through the general float
  formatter.

## [1.33.0] — 2026-12-23

### Changed

- `extract_as_markdown` and `extract_all_as_markdown` now analyse the page
  layout: columns are read in order, wrapped lines join into paragraphs,
  headings are found from size, weight and section numbers, and ruled or
  column-aligned tables come out as pipe tables (HTML `<table>` when cells
  span). On the 200 PDFs of opendataloader-bench the overall score rises from
  0.669 to 0.861. The output text differs from earlier releases;
  `extract_text_chunks` is unchanged.

## [1.32.1] — 2026-12-23

### Security

- `verify_signatures` and `verify_signature_revisions` now require the unsigned
  gap of `/ByteRange` to be exactly the `/Contents` hex string. Content could
  previously be hidden there after signing while the signature still verified.
- Crafted PDFs can no longer exhaust memory or loop without end: decompressed
  streams are capped at 256 MiB outside rendering too, and width arrays, CMap
  ranges, Form XObject invocations, `/Parent` chains, field trees and outlines
  are bounded.
- Fixed panics on malformed CMaps, image sizes, width arrays, `/Rotate`, page
  insertion, deeply nested HTML and SVG, and huge table spans. `render_page`
  returns an error instead of panicking inside the rasterizer.
- harumi-mcp rejects paths that a symbolic link takes outside its working
  directory, and reports a failing tool call instead of exiting.
- harumi-ai no longer follows HTTP redirects, which would forward the API key,
  and keeps rasterization temporary files in a private directory.
- HTML nesting deeper than 256 elements is flattened, SVG nesting deeper than
  256 is rejected, and tables are limited to 1000 columns.

### Changed
- Faster text extraction: about 40% less total time on 705 real PDFs, with
  identical output. `/ToUnicode` CMaps are decompressed and tokenised once per
  font, and content stream tokenising and glyph decoding allocate less.
- Faster rendering of large images, especially 1/2/4-bit images, image masks
  and heavily reduced scans, with unchanged pixels.

## [1.32.0] — 2026-12-23

### Added

- `PageHandle::redact_content` removes glyphs, images, contained paths,
  annotations and form text inside rectangles from the file (the existing
  `redact` only covers them), and refuses pages it cannot measure reliably.
- `Document::sanitize` removes scripts and launch actions, embedded files,
  metadata, thumbnails and private application data.
- `Document::remove_attachment`, `set_page_labels` and `page_labels`.

### Fixed

- Text extraction returned nothing or lost text for: font dictionaries written
  inline in `/Resources`, `Tf` outside `BT`…`ET`, Form XObjects invoked by other
  Form XObjects, Type0 fonts whose embedded CMap uses one-byte codes, and
  Type1 fonts without `/Encoding` (their built-in encoding now applies).
- `extract_text_ordered` now returns what a viewer shows: annotation
  appearance text (form values, free text) is included, text far outside the
  page is dropped, and text drawn twice in one place (fake bold) appears once.
- `replace_text_fragments*` with `shrink_to_fit`, and `BoxFitOptions` shrinking,
  no longer loop forever when rounding leaves the text a hair wider than the box.
- `FlowDocument::push_table_blocks` no longer panics, or rejects the rows, when
  cells use `colspan`.

## [1.31.0] — 2026-12-11

### Fixed

- Form fields were lost when merging (`merge_from` / `insert_pages_from`) a
  PDF whose catalog holds `/AcroForm` as a direct dictionary instead of an
  indirect reference. `form_fields`, `fill_form`, flattening and the
  signature list now read a direct `/AcroForm` too; editing moves it into
  its own object.
- Character positions of Chinese / Korean CID fonts under legacy predefined
  CMaps (`GBK-EUC-H`, `GB-EUC-H`, `GB-H`, `GBT-EUC-H`, `ETen-B5-H`, `B5pc-H`,
  `KSCms-UHC-H`, `KSC-EUC-H`, `KSC-H` and their `-V` forms): codes are now
  mapped to Adobe CIDs before `/W` and `/W2` are looked up, in text
  extraction, text replacement and rendering (embedded fonts also map the
  CID through `/CIDToGIDMap`). Previously the raw code was used as the CID,
  so glyph widths and origins drifted. Tables are generated from Adobe's
  CMap resources by `scripts/gen-legacy-cid-tables.py` (about 30 KB).

### Changed

- The structure-edit comparison (`tools/structure-edit-compare`) now fails a
  page whose text cannot be read from the output (no more `0/0` passes),
  checks that form field names and values survive (pypdf) and that
  incremental saves keep signatures valid (Poppler `pdfsig`), and always adds
  synthetic direct/indirect form and signed PDFs to the corpus. The release
  tag workflow runs it on the commit being tagged, stops the release if
  harumi fails an operation, and attaches the report to the GitHub Release.

## [1.30.0] — 2026-12-11

### Added

- Object-level access: `Document::as_lopdf`, `as_lopdf_mut`, `from_lopdf`
  and `into_lopdf` expose the underlying `lopdf::Document` (re-exported as
  `harumi::lopdf`, now documented) for edits harumi has no method for.
- `SaveOptions` with `save_with_options`, `save_to_bytes_with_options` and
  `save_to_writer_with_options`: drop unreachable objects (linear-time, unlike
  `lopdf::Document::prune_objects`), Flate-compress unfiltered streams, and
  write object streams with a cross-reference stream. `SaveOptions::compact()`
  turns all three on.
- Incremental updates: `save_incremental` / `save_incremental_with_password`
  keep the original bytes and append only changed objects with a new
  cross-reference section (`/Prev`), re-encrypting for encrypted originals.
  `sign_document_incremental` adds a signature without invalidating earlier
  ones, and `verify_signature_revisions` reports whether each signature
  is valid for the revision it signed and whether it covers the whole file.
- Annotations: `annotations(page)` lists every annotation (subtype, page-local
  rect, contents, name, form field name, flags, appearance, object id);
  `remove_annotations(page, predicate)` removes them together with their
  popups and form field entries.
- Flattening: `flatten_annotations(page)` and `flatten_form()` draw normal
  appearances into the page content and remove the annotations; with the
  `render` feature, appearances are generated for annotations and filled
  form fields that lack one (or whose form sets `/NeedAppearances`).
- `insert_pages_from(after, other)` inserts another document's pages at any
  position (`merge_from` appends).
- `tools/structure-edit-compare` and
  `scripts/check-structure-edit-compare.sh`: the same page edits with harumi,
  lopdf 0.48 and pdf_oxide 0.3.78 on a pinned corpus, checked by Poppler.

### Changed

- lopdf 0.46 → 0.48, re-exported as `harumi::lopdf`: `Object::Real` now
  holds an `f64` (see `docs/MIGRATION.md`). lopdf 0.48 also reads object
  streams that contain comments, which 0.46 rejected.

### Fixed

- `merge_from` dropped attributes the merged pages inherited from the other
  document's page tree, so pages lost their `/Resources` (fonts, images) and
  `/MediaBox`; it also dropped the other document's form fields.
- Form fields added by harumi had a `/DA` wrapped in extra parentheses and
  the new `/AcroForm` had no `/DR`, so viewers could not build appearances
  with the `/Helv` font.

## [1.29.0] — 2026-12-11

### Added

- `cjk-gb1`, `cjk-cns1` and `cjk-korea1` features (and `cjk-tables` for all
  three, included in `render-full`): Adobe-GB1, CNS1 and Korea1 CID → Unicode
  tables, delta-encoded (about 38 / 28 / 23 KB). Non-embedded Chinese and
  Korean CID fonts under `Identity-H/V` without `/ToUnicode` are now
  extracted and drawn with a fallback font, as Adobe-Japan1 fonts already
  were (#182).
- `FallbackFamily::SongSC`, `HeiSC`, `MingTC`, `HeiTC`, `BatangKR` and
  `GothicKR`: per-script CJK fallback fonts, chosen from `/CIDSystemInfo
  /Ordering`, then the CMap name, then the font name (SimSun, MingLiU,
  Batang…). When a script's family is not set, `Mincho` / `Gothic` are used
  as before. `fallback_families` reports the script-specific family;
  `FallbackFamily::generic` maps it to `Mincho` / `Gothic`.
  `FontFallbacks::from_system` looks for Chinese and Korean system fonts
  (#184).

### Fixed

- Text extraction decodes predefined Unicode CMaps (`Uni…-UCS2`, `-UTF16`
  with surrogate pairs, `-UTF8`, `-UTF32`) and legacy Chinese / Korean CMaps
  (`GBK-EUC`, `GB-EUC`, `GB-H`, `ETen-B5`, `B5pc`, `HKscs-B5`, `KSC-EUC`,
  `KSCms-UHC`, …) of fonts without `/ToUnicode`, with character boxes split
  like the renderer's codes (#181). The renderer reads `-UTF8` / `-UTF32`
  codes correctly.
- CIDs of a GB1 / CNS1 / Korea1 font are no longer emitted as Unicode code
  points; without the collection's table they stay unmapped and a warning
  names the feature to enable (#182).
- The predefined CMap named just `V` is drawn vertically (#183).

### Documentation

- READMEs (English, Japanese, Korean, Chinese) list reading-order
  extraction, column detection, layout-preserving replacement,
  `render-full` and `LazyDocument`, and point to `harumi-ai` 0.11.
- `docs/FEATURES.md`, `docs/EXAMPLES.md` and `docs/API.md` cover
  `extract_text_ordered`, `extract_text_chars`, `links`, `outline`,
  `page_size`, `LazyDocument`, `ReplaceOptions::fit_to_original_width`,
  `render_page`, `fallback_families` and the `render`, `jpx`, `jbig2`,
  `standard-fonts` and `render-full` features.
- `docs/PDF_ECOSYSTEM.md` lists the real-PDF render comparison; the roadmap
  reflects it.
- Crate docs list the newer APIs and every feature flag, and 30 broken
  intra-doc links are fixed (`cargo doc` builds without warnings).

## [1.28.1] — 2026-12-09

### Added

- `docs/MIGRATION.md`: upgrade guide from 1.1.x to the current 1.x, including
  WebAssembly notes.
- CI builds the `draw` feature alone for `wasm32-unknown-unknown` with warnings
  as errors.

### Fixed

- A dead-code warning when building with only the `draw` feature.
- Non-embedded standard 14 fonts (and aliases such as `Arial`,
  `TimesNewRoman`, `CourierNew`) without `/Widths`, or with codes outside
  `FirstChar..LastChar`, now advance by Adobe's AFM metrics in both text
  extraction and rendering. Character boxes from `extract_text_chars` no
  longer advance by 1 em per glyph and line up with the drawn text (#166).

## [1.28.0] — 2026-11-30

### Added

- `tools/real-pdf-render-compare` and `scripts/check-real-pdf-render-compare.sh`:
  harumi, Pdfium (pinned chromium/8125 build through `pdfium-render` 0.9.6) and
  Poppler render the same pages of a 705-file corpus (the pdf.js reference
  tests, `docs/fixtures/real-pdf-render-corpus.json`) at the same pixel size.
  Pages are compared pairwise (SSIM on blurred luma over content blocks, share
  of differing pixels); the report counts per renderer failures, blank output
  and pages where it is the *outlier* (the other two agree, it disagrees with
  both), plus render times and provenance (commit, host, build, Pdfium and
  Poppler builds).
- `jpx` feature: built-in JPEG 2000 (`JPXDecode`) decoding, including
  `/SMaskInData` alpha and DeviceN images with any channel count.
- `jbig2` feature: built-in JBIG2 (`JBIG2Decode`) decoding with
  `JBIG2Globals`.
- `standard-fonts` feature: non-embedded Latin fonts without a configured
  fallback are drawn with built-in substitutes for the standard 14 fonts (the
  Foxit fonts Pdfium uses, BSD-3-Clause, about 290 KB), choosing serif / sans /
  mono, bold and italic faces, Symbol and ZapfDingbats.
- `render-full` feature: `render` with `jpx`, `jbig2` and `standard-fonts`.
  The decoders need Rust 1.92; `render` alone keeps the 1.88 MSRV.
- Function-based (Type 1) and mesh (Types 4–7: free-form and lattice
  triangles, Coons and tensor-product patches) shadings are rasterised instead
  of being approximated by a solid colour.
- Annotations without an appearance stream are drawn from their dictionary,
  as Pdfium and pdf.js do: `Square`, `Circle`, `Line`, `Polygon`,
  `PolyLine`, `Ink`, text markup (`Highlight`, `Underline`, `StrikeOut`,
  `Squiggly`), the `Text` note icon, `FreeText`, and text, choice and check
  box field values (also when the form sets `/NeedAppearances`).
- Optional-content visibility expressions (`/VE` of an OCMD) are evaluated.
- Soft-mask transfer functions (`/TR`) are applied.
- Non-embedded CID TrueType fonts under an Identity CMap without a usable
  ToUnicode map whose name is a common Windows font (Arial, Times New Roman,
  Verdana, Calibri, ...) are drawn: their codes are read as glyph ids of the
  Windows font's glyph order (table from pdf.js). Text that was skipped before
  now draws, and reads correctly where Pdfium and Poppler draw wrong glyphs.
- Non-embedded Adobe-Japan1 CID fonts without ToUnicode (MS-Gothic, Ryumin,
  ... under `Identity`, `H`/`V`, `EUC` or `90ms-RKSJ` CMaps) are drawn with a
  configured CJK fallback through the collection's CID → Unicode table, and
  their widths come from the right CIDs.
- Non-embedded Chinese and Korean CID fonts under the `GBK`, `Big5` (`B5`) or
  `UHC` CMaps (Adobe-GB1, CNS1, Korea1) are drawn with the CJK fallback: their
  codes use the right byte widths and are decoded through the legacy encoding.
- Rendering speed: glyphs are rasterised once per page for each size and
  sub-pixel position and then blended from a cache (text-heavy pages render
  about twice as fast); repeated soft masks are reused; a form's page-sized
  `/BBox` no longer builds a clip mask; and transparency groups and clips only
  touch the pixels inside their bounds.
- `real-pdf-render-compare` gives harumi a CJK fallback font
  (`HARUMI_CJK_FALLBACK`, by default the system Japanese font `fc-match`
  picks), as Pdfium and Poppler use system fonts; the report records it.

### Fixed

- A page's resources fall back to those of its `/Pages` ancestors when a name
  is missing from the page's own `/Resources`, as Pdfium does.
- Content streams are parsed leniently: a stray `-`, an unbalanced `]` or an
  unknown token no longer drops the rest of the page.
- A damaged FlateDecode stream (bad Adler-32 checksum, truncated tail) keeps
  every byte inflated so far; lopdf could return it cut short, which lost
  embedded fonts.
- Embedded TrueType fonts without a usable `cmap` map codes through their
  `post` glyph names, then codes as glyph ids; symbolic fonts that declare a
  Unicode cmap are looked up by raw code.
- A form XObject's unbalanced `Q` no longer restores its caller's graphics
  state.
- Inline images are parsed by the renderer itself: filtered inline images
  (DCT, CCITT, Flate, …) and named colour spaces were dropped before.
- `/Contents` given as a reference to an array of streams is followed (the
  page was blank).
- Glyphs of a Type3 font that start with `d1` are painted in the text colour,
  ignoring their own colour operators.
- Non-embedded Symbol and ZapfDingbats use their built-in encodings.
- JPEG 2000 images with an `/Indexed` colour space keep their palette
  indices (the codestream palette, or 8-bit scaling, turned them black).
- A `/Mask` image without `/ImageMask` is read as a soft mask, and a mask
  finer than its image keeps its resolution.
- A luminosity soft mask without `/BC` uses an all-zero backdrop in the group
  colour space (white for CMYK groups).
- Embedded fonts are recognised by their data when the `/FontFile*` key
  names the wrong format; a TrueType `head.indexToLocFormat` outside 0–1 is
  repaired from the `loca` size; `gNNN` / `gidNNN` glyph names map to glyph
  ids.
- Codes outside `/FirstChar`–`/LastChar` of an embedded simple font take
  `/MissingWidth`; a no-break space or soft hyphen missing from a substitute
  font draws as a space or hyphen.
- An empty MediaBox falls back to US Letter, and a CropBox that does not
  overlap the MediaBox to the MediaBox (rendering failed before).
- Images thinner than a device pixel are widened to one pixel.
- A truncated JPEG (no end-of-image marker) is decoded as far as it goes
  instead of failing.
- DeviceCMYK converts like Poppler (and closely Pdfium) instead of the naive
  subtractive formula: 100 % black is the press's rich dark grey
  (35, 31, 32) and process colours match their printed look.
- CalRGB applies its gamma and matrix (through XYZ, adapted to D65) instead
  of being read as DeviceRGB; linear-light CalRGB no longer renders too dark.
- `BrotliDecode` streams undo their `/DecodeParms` predictor (PNG or TIFF),
  as for FlateDecode.
- A tiling pattern selected between building a path and painting it (`re`
  … `scn` … `f`) no longer swallows the pending path into its cell.
- An axial, radial or function-based shading whose function takes the wrong
  number of inputs (or cannot be parsed) paints nothing instead of black.
- An embedded TrueType font whose `head`/`maxp`/`loca` tables cannot be
  reconciled (for example byte-swapped) is substituted by name instead of
  drawing nothing.
- Shadings painted with `sh` only cover the clip's bounds, and clipping only
  blends the mask inside the clip path's bounds: a page with 3,500 clipped
  shadings renders in 3 s instead of 64 s.
- Faster pages with clips, soft masks and transparency groups:
  - a rectangle that contains the current clip (or the whole page) no
    longer builds a new clip mask;
  - a page-sized rectangle filled under a small clip only shades the clip's
    area;
  - a soft mask group is drawn into a layer of its `/BBox` only;
  - source-over transparency groups are composited directly, skipping
    empty pixels, and only within the clip;
  - a pattern-filled image mask only touches the image's area.

  The slowest pages of the comparison corpus drop several-fold: 1.7 s to
  0.3 s, 712 ms to 114 ms and 369 ms to 36 ms.
- Glyphs are rasterised by exact signed-area accumulation instead of
  supersampling: faster on text-heavy pages and closer to Pdfium's
  anti-aliasing.

## [1.27.0] — 2026-11-29

### Added

- `Document::extract_text_ordered(page)` returns a page's text as lines in
  reading order: a new line per baseline or vertical column (columns right to
  left), word spaces from the gaps between runs (0.15 em; 1 em between CJK
  characters), lines of a block top to bottom, and Arabic/Hebrew lines in
  logical order.
- The real-PDF extraction comparison scores reading order, word spacing and
  line breaks against expected text for 15 pages
  (`docs/fixtures/real-pdf-extract-truth.json`).
- `Document::links(page)` reads a page's link annotations as `Link { rect,
  quad_points, target }`, with coordinates normalized like text extraction
  (CropBox, UserUnit, rotation). `LinkTarget` covers URIs, in-document pages
  (explicit and named destinations, `/Dest` and GoTo actions, with x/y/zoom),
  remote and launch actions, named actions, and other action types. The
  destination resolver is shared with `Document::outline()` (#158).
- `render_page` draws annotation appearance streams (`/AP /N`, picking the
  `/AS` state) over the page content, mapped onto `/Rect` through `/BBox` and
  `/Matrix`, so highlights, stamps, ink and filled form fields appear. `/F`
  flags (Hidden, NoView, Print) and optional content are honoured.
  `RenderOptions::with_annotations(AnnotationMode::{View, Print, None})`
  chooses what is drawn; the default is `View` (#159).
- `Document::extract_text_chars(page)` returns one `TextChar` per glyph with
  its origin, advance, axis-aligned `bbox` and rotated `quad`, following the
  PDF text model glyph by glyph (font widths, `Tc`, `Tw`, `Tz`, `TJ`, `Ts`,
  vertical `/W2` / `/DW2` metrics). Each glyph names its `TextFragment`, and
  `TextChar::bbox_top_left` converts to a top-left origin (#157).
- `Document::page_size(page)` returns the displayed page size (CropBox,
  UserUnit and rotation applied).
- `LazyDocument` opens a PDF from a `RangeSource` and reads objects only as
  they are needed: `open` reads the trailer, cross-reference sections
  (tables, streams, `/Prev` chains, hybrid `/XRefStm`) and the page tree's
  inner nodes; `load_page(n)` fetches just page n's objects; `load_outline()`
  the bookmarks and named destinations; `document()` then renders, extracts
  and reads links with the file's page numbers. Sources: in-memory buffers,
  `FileSource` (native), and `ChunkedSource`, which reports
  `Error::RangeNotLoaded(ranges)` so WASM callers can fetch HTTP byte ranges
  and retry (#160).

### Fixed

- Simple-font `/Widths` stored as an indirect object, and widths, `/W`
  entries, `/DW` or `/MissingWidth` written as reals, were ignored or shifted;
  glyphs then advanced 1 em and later text was misplaced.
- Glyph names resolve through the full Adobe Glyph List (bundled,
  BSD-3-Clause) and suffixed names (`a.sc`) through their base name.
- Text replacement (both the embedded-font and the preserve-font paths) now
  matches and re-encodes text in non-embedded Adobe-Japan1 fonts that use the
  mixed one/two-byte `EUC-H` / `90ms-RKSJ-H` CMaps. Such text was already
  extracted, but replacing it found no match. The pinned real-PDF round trip
  goes from 28/32 to 32/32 targets.
- Vertical-writing text: `/DW2` is read as `[vy w1y]` (the advance was taken
  from `vy`), and consecutive strings in a vertical `Tj` / `TJ` now advance
  down the column instead of along x, so later fragments of vertical lines are
  placed correctly.

### Changed

- CI runs the pinned real-PDF round trip and fails on any regression against
  the committed report (`docs/fixtures/real-pdf-roundtrip.json`). Real-PDF
  reports now carry a `provenance` block (harumi version, git commit, build
  profile, host, toolchain) instead of the evaluation tool's own version.

## [1.26.0] — 2026-11-29

### Added

- `Document::outline()` reads the document outline (bookmarks) as a tree of
  `OutlineItem { title, page, y, children }`. Destinations are resolved from
  explicit arrays, named destinations (`/Dests` and the `/Names` tree) and
  GoTo actions; titles are decoded from PDFDocEncoding, UTF-16BE and UTF-8;
  cycles in malformed `/First` / `/Next` chains are cut (#150).
- `Document::fallback_families(page)` and `fallback_families_all()` (`render`
  feature) report the `FallbackFamily` values the renderer would need for
  non-embedded fonts, by inspecting font dictionaries only, so a viewer can
  fetch just those fonts before rendering (#151).
- `scripts/check-real-pdf-roundtrip.sh` and `tools/real-pdf-roundtrip`: a
  reproducible extract → replace → re-extract → render evaluation on a pinned
  public corpus (`docs/fixtures/real-pdf-corpus.json`), with the first report in
  `docs/fixtures/real-pdf-roundtrip.json`.
- `scripts/check-real-pdf-extract-compare.sh` and `tools/real-pdf-extract-compare`:
  same-corpus text extraction comparison against `pdf_oxide` 0.3.78 and `unpdf`
  0.55.1 with a Poppler reference (`docs/fixtures/real-pdf-extract-compare.json`).

### Performance

- Flow pagination is no longer quadratic in the page count. `insert_blank_page`
  stopped cloning the root `/Pages` dictionary (with its full `/Kids` array) for
  every existing page and skips pages already parented by the root, and Flow keeps
  an ordered page-id cache instead of walking the page tree on each lookup. The
  1,000-page Flow benchmark drops from ~6 s to ~0.12 s on the same host
  (100 pages: ~0.2 s → ~0.02 s). Output is unchanged.
- Flow shares its font bytes (`Arc<[u8]>`) instead of copying the whole font for
  every heading and paragraph.

### Fixed

- Text extraction now writes Latin ligature glyphs (U+FB00 to U+FB06, such as
  `ﬁ` and `ﬂ`) as their letters, so extracted text is searchable as typed.
  Text replacement matches them the same way (`"file"` finds `ﬁle`).
- ToUnicode CMaps written without whitespace between tokens
  (`<21><21><0054>`) or with several entries on one line are now parsed.
  Text in such fonts was previously extracted as its raw character codes.
- Text extraction decodes Adobe-Japan1 CID fonts that have no `/ToUnicode`
  (common for non-embedded MS-Gothic/Ryumin): `Identity-H/V`, `H/V`, `EUC-H/V`
  and `90ms-RKSJ-H/V`, using tables generated from Adobe's CMap resources
  (BSD-3-Clause, `src/cjk_cid/`). Identity and JIS fonts can now also be
  matched by text replacement.
- `replace_text_preserve_font` now rewrites matches inside Form XObjects. It
  already counted them, so it could report a match but change nothing.
- Text extraction keeps the advance of glyphs that have no Unicode mapping, so
  the text after them (and fragment widths) is positioned correctly.
- Nested outlines written with `add_outline_item` lost a sibling that
  followed another item's children (for example a second chapter after a
  section): its `/Prev` / `/Next` links were not set.
- `tools/flow-benchmark-check` wrote `requested_pages` and `actual_pages` swapped.

### Documentation

- `docs/PDF_ECOSYSTEM.md` and the README now describe the built-in `render`
  feature and note that `unpdf` and `pdf_oxide` also render pages.

## [1.25.0] — 2026-11-29

### Added

- New `render` feature (off by default): `Document::render_page` rasterises a
  page to straight RGBA8 with tiny-skia, in pure Rust and on WASM.
  `RenderOptions` sets the scale or a fit box, the background, a region (tile)
  and anti-aliasing; `Document::render_size` gives the raster size for tiling.
  This release covers the graphics state, paths, clipping, Device/ICC/Lab/
  Indexed/Separation/DeviceN colour, axial and radial shadings, tiling
  patterns, Form XObjects, transparency groups, soft masks, optional content,
  the CropBox, `/Rotate` and `/UserUnit`. Unsupported operators are reported in
  `RenderedPage::warnings` without stopping the page (#143).
- Text rendering for `render`: embedded TrueType/OpenType (glyf and CFF), bare
  CFF (Type1C, CIDFontType0C), Type1 and Type3 fonts; simple-font encodings
  and `/Differences`; Type0 fonts with Identity-H/V, embedded and predefined
  CMaps, `CIDToGIDMap`, `/W`, and vertical writing with `/W2` / `/DW2`; all
  text render modes (invisible OCR text is skipped, clip modes clip).
  Non-embedded fonts are drawn with `FontFallbacks` (Serif, SansSerif,
  Monospace, Mincho, Gothic), passed in by the caller or found with
  `FontFallbacks::from_system()` on native targets, with synthetic bold and
  oblique (#144).
- `render`: image XObjects and inline images — all bit depths, Indexed and
  other colour spaces, `/Decode`, colour-key and stencil masks, soft masks,
  `/Interpolate`, CCITT fax and built-in baseline/progressive JPEG.
  JPEG 2000 and JBIG2 go through a pluggable `ImageDecoder`
  (`RenderOptions::with_image_decoder`) and are drawn as grey placeholders
  with a warning when none is set (#145).
- `render`: `RenderCache` (`RenderOptions::with_cache`) shares parsed
  content streams, fonts and decoded images between renders, scales, tiles
  and threads; large JPEGs are decoded at a reduced size when drawn small.
  Criterion benchmarks (`cargo bench --features render --bench render`)
  run against the base branch in CI, and CI checks that `render` adds at
  most 1 MiB gzipped to a WASM build (#146).

## [1.24.0] — 2026-11-29

### Added

- `ReplaceOptions::fit_to_original_width` (with `fit_min_horizontal_scale`,
  default 0.8, and `fit_min_font_scale`, default 0.6): a replacement wider than
  the text it replaces is compressed with `Tz`, then reduced in size, to fit the
  original width. The width includes horizontal `Td` gaps of per-character PDFs.
- `PageHandle::replace_text_preserve_font_opts` to use these options (and
  `normalize_whitespace`) with the embedded font.
- `PageHandle::replace_text_resubset_opts` with `ReplaceOptions::wrap_to_original_width`,
  `wrap_max_width` and `wrap_line_height`: wrap a longer replacement at the
  width of the original text, using the stream's leading (`TL`) or 1.2 × the
  font size. The `fit_*` options also apply to resubset replacements.
- `ReplaceOptions::fit_width_factor`: let the fit use more than the original
  width (e.g. when free space follows the text).
- `harumi-ai`: `InPlace` replacements use the new fit (horizontal compression,
  then a smaller size) within the free space after each line, and benefit from
  the layout fixes below. See `harumi-ai/CHANGELOG.md`.

### Fixed — layout-preserving text replacement

- Text after a replacement on the same line no longer moves. Width compensation
  used `Td`, which is relative to the line start rather than the current
  position, so following text jumped left (or past the line start for longer
  replacements). It is now a `TJ` kerning number and accounts for the active
  `Tc`, `Tw` and `Tz`. Applies to `replace_text*`, `replace_text_preserve_font`
  and `replace_text_resubset*`.
- `TJ` arrays are no longer split into `Tj` + `Td` pairs, which stacked every
  element after the first at the line start.
- Matches that start or end inside an operator (e.g. `World` in `<HelloWorld> Tj`)
  or span kerned `TJ` elements are now replaced; previously they were counted
  but left unchanged.
- Positioning and state operators inside a multi-operator match (`Td`, `Tm`,
  `Tf`, `Tc`, ...) are kept after the replacement instead of dropped, so the
  rest of the line and block keep their original state.
- Ligature glyphs whose ToUnicode maps to several characters (e.g. `fi`) can be
  matched.
- Embedding a font into a PDF that already uses `/HR0`, `/HR1`, ... (any PDF
  previously saved by harumi) now picks an unused resource name instead of
  overwriting the existing font entry, which garbled the original text.
- `replace_text_resubset_with_wrap` restores the line matrix after the wrapped
  lines so the text that follows in the same block is not shifted down, and a
  `line_height` of `0.0` now uses the stream's leading or 1.2 × the font size
  as documented (it was a fixed 14.4).

## [1.23.9] — 2026-11-28

### Added

- Added `ReplaceOptions::font_scale_override` and `char_spacing_em_override`. They size
  in-place replacements relative to the content stream's `Tf`, so text drawn with
  `/F1 1 Tf` inside a scaled `Tm` (e.g. `10 0 0 10 x y Tm`) keeps its visual size instead
  of being multiplied by the text matrix a second time.

### Fixed — digital signatures

- Rebuild digital signatures on the RustCrypto `cms`, `x509-cert` and `rsa`
  crates. `sign_document` previously overwrote object `1 0` (leaving signed PDFs
  with no pages), wrote a `/ByteRange` that did not match `/Contents`, hashed the
  wrong bytes and used a fixed signing time; it now writes a detached CMS
  `SignedData` with signed attributes over the real `/ByteRange` (validated with
  poppler's `pdfsig`), using RSA blinding instead of a hand-rolled `modpow`.
- `verify_signatures` now parses CMS/X.509 properly, checks `messageDigest`,
  rejects ranges that do not cover the whole file, and documents that the
  signer certificate is not checked against a trust anchor.
- `SigningContext::from_cert_and_key` rejects a key that does not match the
  certificate. The test certificate fixture was an unrelated ECDSA certificate
  and is replaced by one for the RSA test key.
- The old public helpers `sign_hash`, `hash_pdf_content`,
  `hash_pdf_content_with_byte_range` and `calculate_byte_range` are kept for
  compatibility but are no longer used by `sign_document`; `sign_hash` now
  uses the `rsa` crate with blinding.

### Changed

- `Error`: removed the `#[doc(hidden)]` placeholder variants (`_ImageDecode`,
  `_InvalidCertificate`, `_InvalidPrivateKey`, `_Pkcs12Parse`, `_SignatureFailed`)
  whose `Display` hit `unreachable!()`. `Error` is `#[non_exhaustive]`, so the
  feature-gated variants stay covered without them.
- The trailer `/ID` is generated with `getrandom` instead of a clock+PID mixer,
  which also fixes a panic on `wasm32-unknown-unknown`.
- `Document` methods share one finalized-document check instead of 21 copies.
- Dropped the unused `num-bigint` and `zeroize` dependencies from the
  `digital-signature` feature.

### Fixed — dependencies and workspace crates

- Security: bumped `url` to 2.5.9 (RUSTSEC-2026-0592) and `quinn-proto` /
  `quinn-udp` (RUSTSEC-2026-0523/0524/0538) in the lockfile.
- `harumi-ai`: translation keeps form/table layout (cells are translated and
  placed per column, text is never enlarged beyond the source size, and
  `InPlace` mode no longer produces giant glyphs on `Tm`-scaled text). Added
  `SegmentAdapter` / `SegmentTranslator` and HTTP timeouts
  (`.timeout()`) for the Anthropic/OpenAI providers. See
  `harumi-ai/CHANGELOG.md`.
- `harumi-mcp`: MCP protocol compliance (MCP-shaped `initialize` /
  `tools/list` / `tools/call` results, `tools` capability, protocol version
  negotiation, JSON-RPC error objects, silent notifications, crate version
  reporting, `success: false` on tool errors).

### Project

- Added `LICENSE-MIT` and `LICENSE-APACHE`, fixed broken links and aligned the
  localized READMEs; removed stale `.bak` files.
- CI: consolidated 13 jobs into 4, cancel superseded PR runs, install tools as
  prebuilt binaries, and skip docs-only changes.

## [1.23.8] — 2026-10-26

- Inherit presentation attributes and inline styles from the root `<svg>` element.
- Compose nested SVG `opacity` values when rendering child primitives.
- Shorten the crates.io guide and examples, and align the reference documents.

## [1.23.7] — 2026-10-25

- Remove the unmaintained `ttf-parser` dependency from the published SVG and
  workspace dependency graphs; all font metadata parsing now uses `skrifa`.
- Add a CI contract that rejects `ttf-parser` from the published `svg` graph.

## [1.23.6] — 2026-10-25

- Add bounded bulk extraction with page-local diagnostics, retries, Markdown, and opt-in JSON output.
- Add structure audits, mutation reports, and explicit page contents/resources repair reports.
- Expand Phase 52 fixtures for viewer editing, complex typesetting, object surgery, extraction, and minimal writing.
- Preserve SVG conversion, dashed drawing, `lopdf` 0.46, and the Rust 1.88 dependency boundary.

## [1.23.1] — 2026-10-25

- Fixed SVG text anchoring, baseline positioning, short hex colors, and marker definitions.
- Updated `lopdf` to 0.46 and removed direct `ttf-parser` usage.
- Fixed the report-generation CI fixture for the updated `lopdf` API.

## [1.23.0] — 2026-10-25

- Added optional pure-Rust SVG-to-PDF conversion for the supported drawing subset.
- Preserved inherited page `/Resources` during page repair.
- Added validated dashed-line and polyline drawing APIs.
- Refactored extraction, replacement, layout, outline, Flow-table, and finalization internals without changing the public API.

- **Finalization refactoring**: separated pending-font character collection and
  font subset/embed resolution from `Document::finalize()`, and moved
  page-local content-stream/resource emission into `emit_pending_page()`,
  keeping the save pipeline behavior unchanged while reducing its orchestration
  responsibility.
- **Bulk semantic extraction**: added `Document::extract_all_text_chunks()` and
  `Document::extract_all_as_markdown()`. Page numbers and empty pages are
  preserved, and Markdown emits deterministic `<!-- page: N -->` markers for
  downstream ETL/RAG pipelines.
- **Page-local bulk diagnostics**: added `Document::extract_all_text_runs_verbose()`
  and `PageTextExtraction`, keeping extraction warnings attached to their source
  page for resumable ETL and troubleshooting.
- **Versioned JSON handoff**: added the opt-in `json` feature and
  `Document::extract_all_text_runs_json()`, emitting a `harumi-extraction-v1`
  envelope for bulk ETL/RAG consumers.
- **Bounded bulk extraction**: added callback-based page batches and inclusive
  page-range retries for resumable extraction without full-document collection.
- **Auditable structure changes**: added `audit_structure()` and
  `mutation_report()` with bounded counts for pages, streams, annotations,
  XObjects, fields, attachments, metadata, outlines, and names.
- **Bounded contents repair**: added `repair_page_contents()` for explicit,
  warning-producing repair of missing or invalid top-level page `/Contents`
  values while preserving valid direct and indirect representations.
- **Bounded resources repair**: added `repair_page_resources()` with the same
  explicit warning boundary for invalid top-level `/Resources`; a missing page
  entry now materializes a valid inherited resource dictionary when available.
- **Contents representation round-trip checks**: added coverage proving direct
  and indirect `/Contents` arrays survive save/reload unchanged.
- **Object-editing workflow audit**: added an end-to-end structure report check
  covering page insertion, link annotation, bookmark, and attachment mutations.
- **Selection-oriented documentation**: clarified harumi's position between
  low-level PDF object editing and new-document generation, with explicit
  guidance for choosing or combining it with the major Rust PDF alternatives.
- **Complex typesetting contract**: expanded the Phase 52C fixture with nested
  tables, spans, templates, footnotes, TOC anchors, and modern HTML break/keep
  cases plus explicit overflow and marker-order acceptance rules; the manifest
  validator now rejects regressions in those required cases. An executable Flow
  integration contract covers nested tables, footnotes, bookmarks, and TOC together.
- **Competitive domain contract fixtures**: added one machine-readable operation
  and oracle contract for each Phase 52 comparison domain, with manifest reference
  and schema validation.
- **Competitive domain manifest**: added a machine-readable Phase 52 contract
  covering viewer editing, complex typesetting, object surgery, bulk extraction,
  and minimal writing with required oracles, metrics, and runtime boundaries.
## [1.22.1] — 2026-09-07

- **HTML paragraph keep-together**: `break-inside: avoid` and
  `page-break-inside: avoid` now use the measured Flow paragraph reservation
  path for fitting paragraphs; oversized paragraphs still paginate normally.
- **Modern HTML page-break aliases**: the HTML renderer now maps
  `break-before: page` and `break-after: page` (including compact CSS
  spacing) alongside the existing `page-break-*` forms.
- **Page footnote reservation**: `FlowDocument::push_footnote` reserves space
  below the body on the current page and renders a numbered footnote without
  allowing body content to overlap it. Automatic reference insertion and
  endnotes remain outside this contract.
- **Opt-in table keep-together**: `FlowDocument::push_table_cells_keep_together`
  moves a measured table to the next page when it fits as one block; oversized
  tables retain normal bounded pagination.
- **Opt-in paragraph keep-together**: `FlowDocument::push_paragraph_keep_together`
  moves a fitting paragraph to the next page while preserving normal pagination
  for paragraphs taller than one page.
- **Section page templates**: `FlowDocument::push_section` starts a new page and
  switches the header and footer for that section without changing prior pages.
- **Template-aware geometry**: Flow now reserves excess header/footer height
  when margins are too small, preventing body content from entering the template
  bands while preserving standard-margin geometry.
- **Safe `rowspan` pagination**: vertical-span tables can now continue across
  page-sized row segments with empty continuation cells, preserving merged
  borders and avoiding duplicate extraction text. Measured cell lines are
  distributed across continuation segments.
- **Nested table blocks**: `FlowDocument::push_table_blocks` and the additive
  `FlowTableBlockCell`/`FlowTableCellBlock` API render one-level nested tables
  inside parent cells, with measured child widths, borders, and extraction-order
  preservation. The HTML entry point maps direct nested `<table>` elements to the
  same model. Outer tables and isolated child tables split at row boundaries,
  including multiple child tables beside sibling parent cells; an individual
  child row that exceeds one page is rejected explicitly.
- **Grapheme-safe wrapping**: combining marks, emoji modifiers, and the
  character following a zero-width joiner remain attached during measured line
  breaking. Full Unicode Line Breaking and bidi shaping remain explicit future
  boundaries.
- **Unicode spacing boundaries**: common breakable Unicode spaces now participate
  in measured word-boundary wrapping while non-breaking spaces remain protected.
  RTL/Bidi behavior is documented and tested as logical-order-only until shaping
  and visual reordering are implemented.
- **Additional cluster safety**: common Arabic, Indic, and Thai combining marks,
  emoji modifiers, and emoji tag sequences are kept together during wrapping.
- **Bracket boundary safety**: common ASCII and Unicode closing brackets cannot
  start a line, and opening brackets are kept with the following scalar.
- **Additional Unicode break boundaries**: the shared breaker recognizes soft
  hyphen, zero-width space, and additional Unicode hyphen characters, while
  expanding combining-mark attachment for Hebrew, Indic, and Southeast Asian
  scripts. Full Unicode Line Breaking remains outside the current contract.
- **Page decoration templates**: `PageDecoration` adds bounded page backgrounds
  and borders, while `set_page_decoration` and
  `push_section_with_decoration` apply them to the current and subsequent pages.
- **Section margin templates**: `push_section_with_margins` switches body
  margins at a page boundary and preserves the prior section's geometry.
- **First/odd/even templates**: `PageTemplateVariants` selects independent
  header/footer, margin, and decoration templates for page 1 and later odd/even pages.
- **Numeric line-break boundaries**: measured wrapping keeps common decimal,
  date, thousands-separator, and currency-prefix sequences together. Full
  Unicode Line Breaking remains outside the current contract.
- **Script separator boundaries**: Tibetan tsheg, Ethiopic wordspace, Hebrew
  maqaf, and Khmer sentence separators now expose deterministic break points.
- **Dash line-break boundaries**: em dash, horizontal bar, and double-em dash
  punctuation now provide deterministic post-dash break points.
- **Template-aware block reflow**: paragraphs and figures are remeasured or
  repositioned when pagination switches to a page with a different active
  template geometry; styled paragraphs follow the same coordinate path.
- **Named Flow bookmarks**: `FlowDocument::push_bookmark` adds a levelled
  outline entry at the current flow position for generated TOCs and anchors.
- **Generated Flow TOC**: `FlowDocument::push_table_of_contents` appends a
  stable trailing contents page from bookmarks collected before the call.

## [1.22.0] — 2026-09-06

- **Typesetting fixture v2**: expanded the fixed Flow/HTML/printpdf/genpdf report
  contract with mixed CJK/Latin paragraphs, styled spans, long cells, marker-order
  checks, and page-boundary validation. Repeated table headers remain future work.
- **Paragraph line breaking**: the shared Flow/HTML/text-box greedy breaker now
  prevents a supported set of CJK closing punctuation from starting a line.
- **HTML paragraph breaks**: `<br>` now becomes an explicit newline in the shared
  styled paragraph model, preserving the break during measurement and extraction.
- **HTML page-break-before**: `page-break-before: always` and the
  `page-break-before` class now start the element on a new Flow page.
- **Measured paragraph layout**: Flow and HTML paragraph entry points now reuse
  one measured line collection and line-height model for pagination and drawing.
- **Whitespace-preserving wrapping**: ASCII word-boundary spaces are retained in
  the measured line stream so extraction can reconstruct the source paragraph.
- **Unicode cluster safety**: combining marks, variation selectors, and ZWJ
  joining marks are prevented from becoming the first character of a line.
- **Mixed-font fallback**: `FlowOptions::fallback_font_bytes` can now supply an
  opt-in fallback font for body characters missing from the primary font,
  preserving per-run advances during normal and styled paragraph drawing.
- **Configurable widow/orphan protection**: `FlowOptions::paragraph_min_lines`
  controls the minimum number of lines kept at page boundaries, defaulting to
  the existing two-line behavior.
- **Kinsoku boundary safety**: the shared greedy breaker now keeps a broader
  deterministic set of CJK opening/closing punctuation and Unicode marks from
  invalid line boundaries.
- **Measured paragraph alignment**: `FlowOptions::body_alignment` supports
  deterministic left, center, and right alignment for normal and styled paragraphs.
- **Per-paragraph spacing**: Flow exposes explicit trailing spacing for normal and
  styled paragraphs, and HTML exposes the same default spacing through
  `HtmlRenderOptions::paragraph_spacing`.
- **Stable baselines**: `FlowOptions::baseline_offset` and the matching HTML
  option apply one finite, deterministic baseline adjustment to flow text.
- **Unicode no-break boundaries**: the shared line breaker keeps common Unicode
  no-break spaces and Word Joiner boundaries intact during overflow handling.
- **Fallback diagnostics**: `diagnose_font_fallback` reports primary, fallback,
  and missing resolution for each distinct character in the current two-font chain.
- **Expanded CJK line boundaries**: the shared breaker now protects common
  iteration marks, middle dots, wave dashes, and ellipsis marks in addition to
  the existing punctuation and Unicode mark rules.
- **Flow figures**: `FlowDocument::push_figure` adds centered PNG/JPEG blocks;
  `FlowOptions::keep_figures_with_next` can reserve the first following body line.
- **Vertical table spans**: `FlowTableCell::with_rowspan` supports deterministic
  row-spanning cells with combined row-height negotiation and border geometry on
  single-page tables; repeated headers and page-split rowspan tables remain bounded.
- **Large-report benchmark**: added a 100/1,000-page Flow benchmark with a
  three-page warm-up, wall time, PDF size, standalone-process peak RSS, and
  post-render page-count verification.
- **HTML table parity**: HTML tables now map `colspan` and `rowspan` into the
  shared Flow table-cell layout instead of the legacy two-column-only path.
- **HTML cell styles**: table-cell `text-align` and simple `padding` values in
  `pt` or `px` now map to the shared Flow cell alignment and padding model.
- **HTML/Flow parity**: `HtmlRenderOptions` now exposes the shared fallback font,
  paragraph boundary, heading keep-with-next, and body alignment controls.
- **HTML text alignment**: paragraph `text-align: left|center|right` now uses
  the same measured alignment path as Flow paragraphs.
- **Report metrics**: the fixed four-backend report runner now records generation
  and end-to-end runner time in each backend artifact; peak RSS is measured on the
  standalone prebuilt runner process when the host exposes the supported probe.
- **Heading keep-with-next**: opt-in `FlowOptions::keep_headings_with_next`
  reserves the first following body line when a heading is near a page boundary.
- **Table keep-with-next**: opt-in `TableOptions::keep_with_next` keeps a
  one-page table with the first following body line when the combined block fits.
- **Generic table layout**: `FlowDocument::push_table` now supports arbitrary
  column counts, intrinsic/fixed/fractional widths, shared wrapping, and bounded
  continuation across pages, with opt-in repeated header rows. Spans and nested
  blocks remain planned follow-up work. Horizontal cell spans, per-cell padding
  and alignment, optional per-column min/max constraints, and
  `measure_table_widths` are supported. Table border color and width are
  configurable.

## [1.21.0] — 2026-09-06

- **Flow pagination safety**: oversized headings and code blocks now split at page
  boundaries, including bounded code-block backgrounds, instead of overflowing.
- **Specification CI contracts**: the fixed Poppler corpus and Pdfium compile-only
  runner contract now execute in CI with read-only workflow permissions.
- **Renderer evidence retention**: Poppler specification and report-generation
  PDFs, PNGs, and JSON reports are uploaded as CI artifacts for review.
- **Backend comparison diagnostics**: the report-generation fixture now emits a
  multi-page renderer comparison with per-page classifications for all four backends.
- **Renderer dimension diagnostics**: sub-point page-size differences are classified
  separately as physical-size rounding differences instead of layout mismatches.
- Renderer comparison reports now include candidate-minus-reference page-size deltas
  in points when dimensions are parseable.
- **Pdfium runtime path**: CI now has an opt-in runtime job that downloads only a
  repository-configured library URL and verifies its SHA-256 before rendering.
- **PDF specification corpus**: added reproducible page-tree, Resources/Contents,
  font/CMap, and image-XObject probes with Poppler render artifacts.
- **Flow layout safety**: multi-line paragraphs avoid a single orphan line at a
  page bottom, and oversized table rows split into bounded page chunks instead
  of rendering outside the content area.
- **Renderer contract**: Poppler reports now include page dimensions, raster
  dimensions, and per-page SHA-256; Pdfium runs require an explicitly pinned
  `PDFIUM_LIBRARY_PATH`.
- **CI compatibility**: updated `lopdf` and `crossbeam-epoch` to patched
  releases, migrated password loading to lopdf's options API, and adapted
  image/text chunk iteration to the current Clippy lint.
- **Workflow security**: restricted CI, publishing, and dependency-audit jobs
  to `contents: read`; test fixture generation no longer logs key-related
  paths or byte counts.
- **Flow geometry planner**: centralized page bounds, baselines, line heights,
  and text-width calculations used by pagination and rendering.
- **Pdfium artifact contract**: the host-side Pdfium runner now reports page
  dimensions, raster dimensions, and SHA-256 alongside its PNG output.
- **Renderer comparison**: added a report comparator that keeps metadata and
  pixel differences diagnostic instead of mislabeling renderer differences as
  harumi defects.
- **Extraction boundary**: verbose extraction now reports unsupported or
  malformed font subtypes instead of silently treating skipped text as success.
- **Generator comparison**: reran the fixed report contract across harumi
  Flow/HTML, printpdf, and genpdf with extraction, write-back, and Poppler checks.
- **Report-generation runner**: added one reproducible command for the four
  backend comparison and fixed-DPI Poppler artifacts.
- **Flow header/footer regression**: added a multi-page save/reload test for
  repeated header/footer text and `{{page}}`/`{{total}}` substitution.
- **Missing-glyph safety**: overlay and in-place translation now fail fast with
  the unavailable code points when no configured font or fallback can render a
  translated character.
- **Image-overlap policy**: documented the conservative default of preserving
  Image XObjects, skipping source cover rectangles, overlaying translated text,
  and reporting a Major `image_overlap` diagnostic.
- Added an integration fixture that verifies image preservation and the Major
  `ImageOverlap` quality issue for overlapping digital text.
- Added regression coverage for Flow heading/code font embedding and reconciled
  the legacy roadmap entries for multi-image extraction and multi-font Flow.
- **Vertical-writing boundary**: verbose extraction now reports
  `UnsupportedVerticalWriting` for `/Identity-V` fonts instead of implying full
  vertical metrics or reflow support.
- **Overlay text styles**: translated runs now retain the extracted source RGB
  color and synthetic italic/bold styling, with a save/reload color regression.
- **Overlay opacity**: translated runs now retain page-level and directly processed
  Form XObject `/ExtGState /ca` values, including graphics-state `q/Q` restoration,
  with a save/reload regression.
- **Form XObject opacity**: private `/Resources /ExtGState /ca` values are now
  resolved for directly processed Form XObjects and override inherited page values.
- **Mixed-style overlays**: source line fragments now retain color, opacity, bold,
  and italic boundaries; translated text is split proportionally across those
  spans before font fallback rendering.
- **Rotated/sheared image collision**: image placements now use the transformed
  unit-square corners and a conservative axis-aligned bbox for layout diagnostics
  and overlay cover decisions.
- **Identity-V vertical text**: basic `/DW2` and `/W2` CID metrics are now used
  for vertical advances, bounding boxes, and 90/270-degree overlay placement.
  Complex tate-chu-yoko and mixed vertical/horizontal composition remain best effort.
- **Multi-page renderer comparison**: render artifact reports now compare every
  page and emit per-page diagnostics instead of inspecting only the first page.
- **Pdfium runtime contract**: the optional renderer probe now supports an explicit
  compile-only check and requires a SHA-256-pinned shared library for runtime artifacts.
- **Identity-V specification fixture**: the PDF specification corpus now generates
  a Type0 `/Identity-V` sample with `/DW2` and `/W2`, and verifies it with Poppler.
- **Dependency snapshot**: updated the ecosystem comparison to the repository's
  current `lopdf 0.42.0` dependency.

---

## [1.20.0] — 2026-09-05

### Added

- **Layout-safe text extraction**: quote operators, horizontal scale, text rise,
  multi-scalar ToUnicode mappings, CropBox/MediaBox origins, UserUnit, page rotation,
  and axis-aligned bboxes for rotated or sheared text.
- **Rotation-aware write-back**: common 90°/270° text direction is exposed through
  `TextFragment::rotation_degrees` and preserved by `harumi-ai` overlay placement.
- **Scanned-PDF translation**: multi-page OCR JSON input with page validation and
  page-specific coordinate conversion.
- **PDF ecosystem contracts**: pinned fixtures and boundary checks for rendering,
  report generation, bulk extraction, and WASM/native dependency separation.

### Changed

- Updated layout quality diagnostics and replacement handling for safer best-effort
  translation. Complex vertical writing, mixed styles, and visual identity still
  require rendered-PDF review.
- **`harumi-ai` v0.10.0**: synchronized with harumi 1.20 and the rotation-aware
  extraction/overlay pipeline.

---

## [1.19.0] — 2026-06-26

### Added

- **`harumi-ai` v0.9.0**: `InputTextSource` enum — unified translation API for digital and
  scanned PDFs. Pass `InputTextSource::OcrJson(json_bytes)` to translate scanned PDFs using
  pre-produced OCR JSON (ocrs-cjk, PaddleOCR, or any HierText-format tool). Default is
  `InputTextSource::DigitalPdf` (existing behaviour).

- **`QualityResult::Warn`** (`harumi-ai`): intermediate quality state for font-shrink-only
  violations. `is_ok()` returns `true` for both `Pass` and `Warn`. `is_pass()` returns
  `true` for `Pass` only.

- **`ocrs-cjk` optional dependency** (`harumi-ai`): `features = ["ocr-backend"]` links to
  the now-published `ocrs-cjk` crate. `InputTextSource::RunOcr` API is a follow-on.

- **Publish CI** (`.github/workflows/publish.yml`): automated `cargo publish` triggered on
  `v*` tags using `CARGO_REGISTRY_TOKEN`.

- **ocrs-cjk integration examples and fixtures**: `examples/ocrs_cjk_to_searchable_pdf.rs`,
  `examples/fixtures/scanned_sample.pdf`, `ocrs_sample.json`, `ocrs_sample_raw.json`,
  `ocrs_sample_corrected.json`, `ai_correction_report.json`.

---

## [1.18.0] — 2026-06-26

### Added

- **`ReplaceOptions::font_size_override: Option<f32>`** (`src/replace.rs`) — overrides the
  font size used when writing the replacement glyph sequence. When `None` (default),
  the original `Tf` size is preserved.

- **`ReplaceOptions::char_spacing: f32`** (`src/replace.rs`) — inserts a `Tc` character-spacing
  operator before the replacement text. Default `0.0` (no effect).

- **`TextReplaceOp::font_size_override`** and **`TextReplaceOp::char_spacing`**
  (`src/replace.rs`) — per-operation overrides, passed through `resolve_replacements`
  into `ResolvedReplacement`.

- **`ResolvedReplacement::font_size_override`** and **`ResolvedReplacement::char_spacing`**
  (`src/replace.rs`) — carry the per-replacement sizing and spacing values into the
  content-stream rewrite stage.

---

## [1.17.0] — 2026-06-23

### Added

- **`VectorRule`** struct (`src/extract.rs`) — represents a stroked line or thin filled
  rectangle (≤3 pt) extracted from a PDF content stream.  Methods: `new()`,
  `is_horizontal()`, `is_vertical()`, `bbox()`.

- **`extract_vector_rules(content, page_height) -> Vec<VectorRule>`** (`src/extract.rs`) —
  parses stroked lines and thin filled rectangles from a decompressed content stream,
  tracking the full CTM stack (`q`/`Q`/`cm`).  Rotated or sheared rules are omitted.

- **`Document::extract_vector_rules(page_number) -> Result<Vec<VectorRule>>`**
  (`src/document/mod.rs`) — convenience wrapper over `extract_vector_rules`.

- **`Document::assess_page_layout_quality_with_rules(page_number, plans, rules)`**
  (`src/document/mod.rs`) — like `assess_page_layout_quality` but additionally detects
  text-vs-table-border collisions using the supplied `VectorRule` slice.

- **`LayoutIssueKind`** extended (`src/extract.rs`) with: `TextVsTableBorder`,
  `TableCellSpillover`, `ClippedText`, `BaselineMismatch`, `FontSizeOutlier`.

- **`detect_text_vs_rule_collisions(text_rects, rules) -> Vec<Collision>`** (`src/extract.rs`) —
  standalone function for callers who work with raw bounding boxes.

- **`SimplePlacement`** struct (`src/extract.rs`) — lightweight alternative to
  `RegionFitPlan` for callers that cannot depend on `#[non_exhaustive]` internals.
  Fields: `source_rect`, `placed_rect`.

- **`PageLayoutQuality::from_simple_placements(placements, page_width, page_height)`**
  (`src/extract.rs`) — constructs a quality report from `SimplePlacement` slices;
  does not require `LayoutRegion` or `RegionFitPlan`.

- **`PageLayoutQuality::from_plans_with_rules(plans, image_bboxes, rules, page_width, page_height)`**
  (`src/extract.rs`) — rule-aware variant of `from_plans`.

---

## [1.16.0] — 2026-06-21

### Added

- **`LayoutIssueKind`** enum (`src/extract.rs`) — problem category for a single layout issue:
  `TextOverflow`, `TextCollision`, `ImageOverlap`, `BboxDrift`, `AcceptedShrink`.
  `#[non_exhaustive]`.

- **`LayoutIssueSeverity`** enum (`src/extract.rs`) — `Minor` / `Moderate` / `Major`
  (mirrors `CollisionSeverity`; implements `From<CollisionSeverity>`).
  `#[non_exhaustive]`.

- **`LayoutIssue`** struct (`src/extract.rs`) — one concrete layout problem in a quality
  report.  Fields: `page`, `id`, `kind`, `severity`, `rect`, `source_rect`,
  `placed_rect`, `overlap_area`, `message`.  `#[non_exhaustive]`.

- **`PageLayoutQuality`** struct (`src/extract.rs`) — page-level layout quality report
  combining `PageFitSummary`, detailed `Vec<LayoutIssue>`, and image-overlap detection.
  Fields: `page_num`, `summary`, `issues`, `overflow_count`, `collision_count`,
  `image_overlap_count`, `bbox_drift_count`, `worst_severity`.

- **`Document::assess_page_layout_quality(page_number, plans) -> Result<PageLayoutQuality>`**
  (`src/document/mod.rs`) — convenience method that calls `page_image_bboxes` and
  `PageLayoutQuality::from_plans` together.  Useful as a single-call layout quality gate
  before writing the final translated PDF.

---

## [1.15.0] — 2026-06-21

### Added

- **`PendingText::char_spacing: f32`** (internal, `src/document/types.rs`) — PDF `Tc`
  character-spacing value carried through the pending-op pipeline. Default `0.0` (no effect).

- **`text_stream()` now accepts `char_spacing: f32`** (`src/content/text.rs`) — emits
  `{value} Tc` immediately after `Tf` when non-zero, and resets with `0 Tc` before `ET`
  to avoid leaking spacing state to subsequent text operators.

- **`PageHandle::add_text_styled_with_char_spacing()`** (`src/document/page.rs`) —
  new public method following the existing `add_text_with_*` naming convention.
  Accepts the same parameters as `add_text_styled` plus `char_spacing: f32`.
  Formula: `Tc = (target_width_pt − natural_width_pt) / char_count`.
  Practical range approximately `−1.0` to `+2.0` pt.

- **`Document::page_image_bboxes(page_number) -> Result<Vec<[f32; 4]>>`**
  (`src/document/mod.rs`) — returns `[x, y, width, height]` in PDF points for every
  axis-aligned Image XObject on the page, without requiring the `image` feature.
  Uses a minimal CTM tracker (`q`/`Q`/`cm`/`Do`) over the page content stream;
  rotated/sheared placements are omitted. Useful for detecting image regions that
  should not be covered by white overlay rectangles during translation.

- **`extract_image_bboxes_from_page()`** (internal, `src/extract.rs`) — CTM-tracking
  helper for `page_image_bboxes`.

---

## [1.14.0] — 2026-06-21

### Added (harumi)

- **`CollisionSeverity`** enum (`src/extract.rs`) —
  How bad a [`ClassifiedCollision`] is relative to the smaller of the two involved
  boxes: `Minor` (< 5 % of the smaller box area — likely a rounding artifact),
  `Moderate` (5–20 % — visible but may be structurally acceptable),
  `Major` (> 20 % — requires font shrinking or AI text shortening).
  `#[non_exhaustive]` — additive, not breaking.

- **`CollisionSeverity::severity`** field on `ClassifiedCollision` (`src/extract.rs`) —
  Added to the existing `ClassifiedCollision` struct.  Computed automatically by
  `classify_collisions` using each region's `source_bbox` area as the reference.
  Falls back to absolute pt² thresholds (`< 50` = Minor, `< 400` = Moderate,
  else Major) when a region index is out of range.
  `ClassifiedCollision` is `#[non_exhaustive]` — additive, not breaking.

- **`collision_severity(overlap_area, box_a_area, box_b_area) -> CollisionSeverity`**
  (`src/extract.rs`) —
  Standalone function for callers who work with raw [`PlacedBox`]es rather than
  [`LayoutRegion`]s.  Pass `0.0` for an area to trigger the absolute fallback.

- **`LabelValuePair`** struct (`src/extract.rs`) —
  Groups one [`LayoutRegionRole::LeftLabel`] region with all same-row
  [`LayoutRegionRole::RightValue`] siblings.  `values` is sorted by column index.

- **`extract_label_value_pairs(regions: &[LayoutRegion]) -> Vec<LabelValuePair>`**
  (`src/extract.rs`) —
  Pairs label and value regions from a `extract_layout_regions` result.
  Useful for detecting dense form/table layouts in downstream translation workflows
  (e.g. harumi-ai Auto mode) and for building label→value context for AI correction.

---

## [1.13.0] — 2026-06-21

### Added (harumi)

- **`Collision::overlap_area`** (`src/extract.rs`) —
  Pre-computed area of `overlap_rect` in PDF points².  Callers can use this
  directly without recomputing to assess collision severity or rank overlaps.
  `#[non_exhaustive]` — additive, not breaking.

- **`PlacementStatus`** enum (`src/document/types.rs`) —
  High-level outcome of a `fit_text_to_box` call: `Ok`, `Shrunk`, `ShrunkToMin`,
  `Overflow` (only with `OverflowPolicy::Report`), `Truncated` (only with
  `OverflowPolicy::Truncate`).  Lets callers decide whether to accept a placement,
  retry with different options, or fall back to shorter text without re-examining
  all overflow flags.

- **`FitResult::status`** (`src/document/types.rs`) —
  New field of type `PlacementStatus` on `FitResult`.  `#[non_exhaustive]` —
  additive, not breaking.

- **`PageFitSummary`** (`src/extract.rs`) —
  Page-level aggregate quality summary derived from a batch of `RegionFitPlan`s via
  `PageFitSummary::from_plans`.  Fields: `overflow_count`, `collision_count`,
  `shrunk_count`, `worst_overlap_area`, `worst_overlap_rect`.  Use as a quality
  gate before writing the final translated PDF.

- **`DebugOverlayOptions`** and **`PageHandle::add_fit_debug_overlay`** (`src/document/page.rs`,
  `draw` feature) —
  Draws colored stroke rectangles on a page to visualise source boxes, planned
  placement boxes, and collision overlap regions from a set of `RegionFitPlan`s.
  Useful for diagnosing layout quality of translated PDFs without an external PDF
  viewer.

### Fixes (issue #24)

- Callers can now measure collision severity (`overlap_area`), query placement
  outcomes (`PlacementStatus`), and get page-level layout diagnostics
  (`PageFitSummary`) — eliminating the need to reimplement those heuristics
  outside harumi.

### Fixed (harumi)

- **`OverflowPolicy::Report` + `max_lines` silent line drop** (`src/document/helpers.rs`) —
  When `max_lines` truncated lines under the `Report` policy and the remaining
  lines fit inside the rect, `overflow_vertical` was `false` and status stayed
  `Ok`, giving callers no signal that content was dropped.  Status now correctly
  returns `PlacementStatus::Truncated` when `max_lines` caps output under `Report`.

- **`WrapThenShrink`/`Shrink` reports `Ok` when already at `min_font_size` with overflow**
  (`src/document/helpers.rs`) —
  When `initial_font_size == min_font_size` the shrink loop exited immediately
  (`fs <= min_fs` on the first iteration) without reducing the font, so `fs < fs0`
  was `false` and status was `Ok` even when `overflow_vertical` was `true`.  The
  post-hoc fixup now sets `ShrunkToMin` when `fs <= min_fs` and text still
  overflows, consistent with `PlacementStatus::Ok`'s doc contract ("fit without
  any adjustments").

- **`OverflowPolicy::Truncate` with `rh == 0` kept all lines with `Ok` status**
  (`src/document/helpers.rs`) —
  When `rh == 0` the height-based cap was `else { lines.len() }` (no cap),
  keeping all lines with `status = Ok` while `overflow_vertical = true`.
  The else-branch now returns `0` so `cap.max(1)` keeps exactly one line minimum
  and `PlacementStatus::Truncated` is reported correctly.

- **NaN coordinates in `add_fit_debug_overlay` caused unexpected `Err` mid-loop**
  (`src/document/page.rs`) —
  The guard `r[2] > 0.0 && r[3] > 0.0` skipped zero/negative width and height
  but not NaN x or y.  A malformed PDF with extreme CTM values can produce
  fragments with NaN coordinates that survive `extract_table_cells` filtering.
  The guard now checks all four components with `is_finite()`, and `line_width`
  is validated at function entry rather than per-rect, matching the convention of
  the rest of `PageHandle`'s draw methods.

---

## [1.12.0] — 2026-06-21

### Added (harumi)

- **`CollisionKind`** (`src/extract.rs`) —
  Structural classification of the relationship between two overlapping `LayoutRegion`s:
  `SameRegion` (same row and col), `SameRow`, `AdjacentRow`, `SameColumn`,
  `HeaderFooter` (either region has that role), `Unknown`.
  `#[non_exhaustive]` — future variants are semver-safe additions.

- **`ClassifiedCollision`** (`src/extract.rs`) —
  Wraps a raw `Collision` with a `CollisionKind` and the `LayoutRegionRole`
  of each side (`region_a`, `region_b`).  Roles are `None` when the collision
  index is out of range.

- **`classify_collisions(regions: &[LayoutRegion], collisions: &[Collision]) -> Vec<ClassifiedCollision>`**
  (`src/extract.rs`) —
  Annotates each raw collision with structural context.  Classification priority:
  `HeaderFooter` (role check) → `SameRegion` → `SameRow` → `AdjacentRow` → `SameColumn` → `Unknown`.
  Downstream callers can use `CollisionKind` to decide whether to shrink, shorten, reflow,
  or accept a placement — replacing ad-hoc structural heuristics outside harumi.

### Changed (harumi)

- **`RegionFitPlan.collisions`** — type changed from `Vec<Collision>` to
  `Vec<ClassifiedCollision>`.  Callers that previously read `.collisions` as
  `Vec<Collision>` must update: access `.collision` inside each entry for the raw geometry,
  or use `.kind` / `.region_a` / `.region_b` for structural context.
  Both `plan_text_for_regions` and `plan_text_for_regions_with_policy` now call
  `classify_collisions` internally and return classified results.

---

## [1.11.0] — 2026-06-20

### Added (harumi)

- **`LayoutRegionRole`** (`src/extract.rs`) —
  Functional role assigned by `extract_layout_regions` based on column position, row siblings,
  and proximity to the page edge: `LeftLabel` (col 0 with a higher-col sibling), `RightValue`
  (col ≥ 1 with a col-0 sibling), `ParagraphBody`, `SectionHeading`, `HeaderFooter`, `Unknown`.

- **`LayoutRegion::role`** (`src/extract.rs`) —
  New field added to `LayoutRegion` (`#[non_exhaustive]` — semver-safe additive change).

- **`BaselinePolicy`** (`src/extract.rs`) —
  Vertical placement strategy for `RegionTextFitOptions`:
  `PreserveSourceBaseline` (fits into source glyph rect — safest for dense forms),
  `TopAlignToRegion` (v1.10 behaviour), `CenterInRegion`.

- **`WidthPolicy`** (`src/extract.rs`) —
  Horizontal width strategy: `SourceLineWidth`, `RegionUsableWidth`, `ClampToColumn`,
  `ClampBeforeNextRegion` (extends to just before the nearest same-row sibling).

- **`RegionTextFitOptions`** (`src/extract.rs`) —
  Per-region fitting policy: `baseline`, `width`, `min_font_size`, `max_lines`,
  `preserve_source_x`.  `RegionTextFitOptions::for_role(&role)` returns sensible defaults:
  `LeftLabel` → preserve source baseline + source width;
  `RightValue` / `SectionHeading` → preserve baseline + clamp to column;
  `ParagraphBody` → top-align + full usable width.

- **`Document::plan_text_for_regions_with_policy(regions, replacements, font, options)`**
  (`src/document/mod.rs`) —
  Like `plan_text_for_regions` but with per-region `RegionTextFitOptions`.
  If `options.len() < regions.len()`, the remainder use `RegionTextFitOptions::for_role`.
  Pass `&[]` to use role-based defaults for all regions automatically.

### Fixed (harumi)

- **NaN guard in `HeaderFooter` role detection** (`src/extract.rs`) —
  `top_y` and `bot_y` are now checked with `.is_finite()` before the page-edge comparison,
  preventing non-finite `source_bbox` values (from degenerate cells) from producing incorrect
  `HeaderFooter` classification via `NaN > number` / `Infinity > number` comparisons.

---

## [1.10.0] — 2026-06-20

### Added (harumi)

- **`extract_layout_regions(fragments, page_width, page_height, options) -> Vec<LayoutRegion>`**
  (`src/extract.rs`) —
  Detects layout regions on a page and returns each one with both `source_bbox` (glyph bounds)
  and `usable_rect` (inferred available area).
  The key difference from `extract_table_cells`: `usable_rect.width` extends to the **start of
  the next column** (or the page edge), not just to the end of the source glyphs.
  A short label like "名前:" (~30 pt) in a 150 pt column gets `usable_rect.width ≈ 148 pt`
  so `fit_text_to_box` can plan the full replacement without width constraints.
  `usable_rect.height` spans from the current row's ascender down to the next row's ascender
  (or a 1.5× source-height estimate for the last row).
  Internally reuses `extract_table_cells` + `detect_text_columns`.

- **`LayoutRegion`** (`src/extract.rs`) —
  `#[non_exhaustive]` struct returned by `extract_layout_regions`:
  `kind: LayoutRegionKind`, `row: Option<usize>`, `col: Option<usize>`, `text: String`,
  `source_bbox: [f32; 4]`, `usable_rect: [f32; 4]`, `fragments: Vec<TextFragment>`.

- **`LayoutRegionKind`** (`src/extract.rs`) —
  `#[non_exhaustive]` enum: `Heading(u8)` (levels 1–4 via font-size ratio, same thresholds as
  `TextChunk`), `Paragraph` (single-column non-tabular), `TableCell`, `Unknown`.

- **`LayoutRegionOptions`** (`src/extract.rs`) —
  `#[non_exhaustive]` options struct: `infer_row_heights: bool` (default `true`),
  `infer_column_widths: bool` (default `true`), `margin: f32` (default `2.0` pt).
  Construct with `LayoutRegionOptions::default()` and override fields.

- **`Document::plan_text_for_regions(regions, replacements, font, opts) -> Result<Vec<RegionFitPlan>>`**
  (`src/document/mod.rs`) —
  Fits each replacement string into `region.usable_rect` via `fit_text_to_box`, then runs
  `detect_collisions` on all `used_rect`s and attaches the relevant collisions to each plan.
  Initial font size is derived from the mean of the region's source fragment `font_size` values.

- **`RegionFitPlan`** (`src/extract.rs`) —
  `#[non_exhaustive]` result of `plan_text_for_regions`:
  `region: LayoutRegion`, `fit: FitResult`, `collisions: Vec<Collision>`.

---

## [1.9.0] — 2026-06-20

### Added (harumi)

- **`Document::measure_text(text, font, font_size) -> Result<f32>`** (`src/document/mod.rs`) —
  Returns the total advance width of `text` in PDF points using the font registered as `font`.
  Parses the original TTF bytes at call time via ttf-parser; characters not covered by the font
  contribute zero width.  Useful for sizing boxes before drawing.

- **`Document::fit_text_to_box(text, font, rect, font_size, opts) -> Result<FitResult>`** (`src/document/mod.rs`) —
  Plans how `text` lays out within `rect = [x, y, width, height]` without mutating the document.
  Returns `FitResult` with the final wrapped lines, effective font size, actual occupied
  `used_rect`, and per-axis overflow flags (`overflow_horizontal`, `overflow_vertical`).
  The geometry — `line_height = font_size × 1.2`, `wrap_paragraph` algorithm — is identical to the
  draw path, so `used_rect` values can be fed directly to `detect_collisions` before drawing.

- **`BoxFitOptions`** (`src/document/types.rs`) —
  `#[non_exhaustive]` options struct for `fit_text_to_box`.  Fields:
  `min_font_size: f32` (default `6.0`), `max_lines: Option<usize>` (default `None`),
  `wrap: bool` (default `true`), `overflow: OverflowPolicy` (default `WrapThenShrink`).

- **`OverflowPolicy`** (`src/document/types.rs`) —
  `#[non_exhaustive]` enum controlling how `fit_text_to_box` handles text that does not fit:
  - `Shrink` — shrink font (no wrap) until single line fits in width
  - `WrapThenShrink` — wrap first; if height still overflows, shrink font and re-wrap
  - `Truncate` — wrap and drop lines that exceed `max_lines` or the rect height
  - `Report` — return as-is; only set overflow flags

- **`FitResult`** (`src/document/types.rs`) —
  `#[non_exhaustive]` result of `fit_text_to_box`:
  `lines: Vec<String>`, `font_size: f32`, `used_rect: [f32; 4]`,
  `overflow_horizontal: bool`, `overflow_vertical: bool`.
  Convenience method `overflow() -> bool` returns the OR of both flags.

- **`PlacedBox::new(rect: [f32; 4]) -> PlacedBox`** (`src/extract.rs`) —
  Constructor for the `#[non_exhaustive]` `PlacedBox` struct used as input to `detect_collisions`.

- **`detect_collisions(boxes: &[PlacedBox]) -> Vec<Collision>`** (`src/extract.rs`) —
  O(n²) pairwise axis-aligned bounding-box overlap detection.
  Returns one `Collision { index_a, index_b, overlap_rect }` for every pair of boxes
  whose intersection has positive area.  Adjacent boxes sharing only an edge are not reported.
  NaN/Infinity coordinates are treated as non-overlapping.

---

## [1.8.0] — 2026-06-20

### Added (harumi)

- **`TableCell::fragments: Vec<TextFragment>`** (`src/extract.rs`) —
  Each cell produced by `extract_table_cells` now carries the source fragments
  it was built from.  Pass `&cell.fragments` directly to
  `replace_text_fragments_batch_opts` or `replace_fragments_fit_to_bbox` to
  suppress originals and place translations without any manual fragment lookup.

- **`TableCell::bbox() -> [f32; 4]`** (`src/extract.rs`) —
  Convenience method that returns `[x, y, width, height]`.  Intended for
  direct use as the `bbox` argument to `replace_fragments_fit_to_bbox`.

- **`BatchEntry<'a>`** (`src/document/types.rs`) —
  One entry for the new `replace_text_fragments_batch_opts` method.  Carries
  its own `FragmentReplaceOpts`, enabling per-cell `font_size`, `max_width`,
  `shrink_to_fit`, and `color` in a single batch call.

- **`FitOptions`** (`src/document/types.rs`) —
  Options struct for `replace_fragments_fit_to_bbox`.  Fields:
  `shrink_to_fit: bool` (default `true`), `min_font_size: f32` (default `6.0`),
  `color: Option<Color>` (default black).

- **`PageHandle::replace_text_fragments_batch_opts`** (`src/document/page.rs`) —
  Like `replace_text_fragments_batch` but each entry carries its own
  `FragmentReplaceOpts`.  All suppressions are collected in a single pass
  before any new text is placed, keeping byte offsets stable across entries.

- **`PageHandle::replace_fragments_fit_to_bbox`** (`src/document/page.rs`) —
  Convenience wrapper that suppresses `fragments` and places `new_text` sized
  to fit within a cell bounding box.  Derives `max_width` from `bbox[2]`
  automatically; pass `TableCell::bbox()` directly.

### Changed (harumi)

- **`extract_table_cells` uses `tm_lm_x` for column assignment when available**
  (`src/extract.rs`) — When a majority of fragments have `tm_lm_x` set (from
  the v1.7.0 T_lm tracking), columns are derived from the exact T_lm anchors
  rather than the X-density histogram.  This gives correct label/value column
  separation for form PDFs that use a single BT block with Td jumps.  Falls
  back to the histogram for PDFs without scaled Tm.

- **`TableCell` is now `#[non_exhaustive]`** (`src/extract.rs`) —
  Allows future field additions without a semver-breaking change.

### Internal (no API change)

- **`src/document.rs` split into `src/document/` module** — Pure mechanical
  refactoring; no public API changes.  The 6857-line file is now four files:
  `types.rs` (types), `helpers.rs` (utility functions + tests), `page.rs`
  (`PageHandle` + replace methods), `mod.rs` (`impl Document`).  Maximum file
  length is now ~3100 lines.

- **`src/extract.rs` tests moved to `src/extract_tests.rs`** — `extract.rs`
  reduced from 4748 to 3314 lines.  Tests are linked via
  `#[path = "extract_tests.rs"] mod tests`.

---

## [1.7.0] — 2026-06-19

### Added (harumi)

- **`TextFragment::tm_lm_x / tm_lm_y: Option<f32>`** (`src/extract.rs`) —
  X/Y position of the *text line matrix* (T_lm) at the start of each `Tj`.
  Unlike `tm_origin_x` (set only by `Tm` and never moved by `Td`), this field
  updates on every `Td` operator, giving the **row anchor** for each Td-based
  line inside a BT block.
  For in-place translation of form/table PDFs, use `tm_lm_x` as the placement
  coordinate — it provides a clean column start free of accumulated glyph-advance
  drift, which `x` accumulates across multiple `Tj` calls on the same line.
  `None` when no `Tm` was seen before the first `Tj` in the current BT block.

### Fixed (harumi)

- **`Td` / `TD` now correctly implement PDF spec T_lm semantics** (`src/extract.rs`) —
  Per PDF spec, `tx ty Td` sets
  `T_lm_new = [[1,0,0],[0,1,0],[tx,ty,1]] × T_lm` and resets the text cursor
  (`T_m`) to `T_lm_new`, clearing any intra-line glyph-advance accumulation.
  The previous implementation (`x += tx * tm_x_scale`) instead accumulated from
  the current cursor, causing column positions to drift by the advance width of
  all previous glyphs on the same line.
  After this fix, form/table PDFs that use a single BT block with alternating
  `Td` jumps between a label column and a value column correctly report each
  column's clean starting position in `TextFragment::x` and `tm_lm_x`:
  labels always land at the left margin, values always land at the value column,
  regardless of how much text the previous row contained.
  This is a **behavioral change** for PDFs with non-identity Tm and horizontal Td
  movements; uniform-scale PDFs see correct positions where they previously
  drifted. The regression test `form_pdf_column_stability` covers this pattern.

---

## [1.6.0] — 2026-06-19

### Added (harumi)

- **`TextFragment::tm_x_scale: Option<f32>`** (`src/extract.rs`) —
  X-scale factor from the most recent `Tm` matrix: √(a² + b²).  Symmetric to the
  existing `tm_y_scale` field.  For axis-aligned Tm (no rotation) this equals the
  horizontal scaling factor applied to glyph advances and `Td` offsets.  Useful
  for distinguishing the effective visual size from the raw `Tf` font size when a
  PDF encodes text with `font_size=1` and a large Tm scale factor.
  `None` when no `Tm` was seen before the first `Tj` in the current BT block.

### Fixed (harumi)

- **Glyph advance width uses Tm x-scale, not y-scale** (`src/extract.rs`) —
  `TextFragment::width` now uses `tf_font_size × tm_x_scale × ctm_scale` (the
  horizontal axis scaling) instead of the y-axis `font_size`.  For uniform Tm
  (a == d, b == c == 0) the result is identical; for non-uniform Tm (different
  horizontal and vertical scaling) the reported width is now geometrically
  correct.

- **TJ kerning uses Tm x-scale** (`src/extract.rs`) —
  Numeric elements in `TJ` arrays are in *thousandths of a text-space unit*
  (horizontal).  The kern cursor advance now uses `tf_font_size × tm_x_scale`
  instead of the y-axis `font_size`, fixing cursor drift for non-uniform Tm.

- **`tm_origin_x/y` is `None` when no `Tm` operator precedes the first `Tj`**
  (`src/extract.rs`) — Previously, the `tm_origin_set` flag was missing, causing
  Td-only BT blocks (no `Tm`) to expose a spurious `Some(0.0)` as `tm_origin_x`.
  Regression test `tm_origin_preserves_column_anchor` covers this.

---

## [1.5.19] — 2026-06-19

### Fixed (harumi)

- **`tm_origin_x/y` is `None` when no `Tm` operator precedes the first `Tj`**
  (`src/extract.rs`) — Added `ParseCarryState::tm_origin_set: bool` flag, reset
  on `BT` and set on `Tm`.  Fragments produced by streams that use only `Td` (no
  `Tm`) no longer report a spurious `Some(0.0)` for `tm_origin_x`.

---

## [1.5.18] — 2026-06-19

### Added (harumi)

- **`PageHandle::replace_text_fragments_batch(entries, font, opts)`** (`src/document.rs`) —
  Replaces text for multiple logical lines in a single content-stream pass.
  All suppression targets are collected up-front before any stream is written,
  so each content stream is rewritten exactly once.  This eliminates the
  byte-offset shift that occurs when `replace_text_fragments` is called
  repeatedly on the same stream; subsequent callers no longer see stale
  `source_op_end` values.  Fragments from different `source_stream` indices or
  Form XObjects are all handled correctly in the same batch call.

- **`FragmentReplaceOpts.dry_run: bool`** (`src/document.rs`) —
  When `true`, count how many `Tj`/`TJ` operators would be suppressed without
  writing any content stream or queueing new text.  Both
  `replace_text_fragments_opts` and `replace_text_fragments_batch` respect this
  flag.  Useful for pre-flight checks before committing to an in-place
  replacement.  Default `false`.

- **`FragmentReplaceFailureReason` enum** (`src/document.rs`) —
  Structured diagnostic returned by `can_suppress_fragment`.  Variants:
  `NoSourceInfo`, `StreamIndexOutOfRange`, `XObjectNotFound`,
  `OperatorNotFound`, `DecompressFailed`.  Exported from `lib.rs`.

- **`PageHandle::can_suppress_fragment(fragment)`** (`src/document.rs`) —
  Read-only check: returns `Ok(())` if the fragment's source operator is
  locatable in the current stream state, or `Err(FragmentReplaceFailureReason)`
  when it cannot be suppressed.

### Changed (harumi)

- **`replace_text_fragments` doc comment** — offset stability warning added,
  pointing callers to `replace_text_fragments_batch`.

- **`replace_text_fragments_batch` doc comment** — cross-stream behaviour
  clarified: fragments spanning multiple `source_stream` indices are all handled
  in one batch call; `opts.dry_run` is honoured.

- **Internal refactor** — `suppress_ops_in_object` and `count_ops_in_object`
  extracted as module-level free functions, shared by both
  `replace_text_fragments_opts` and `replace_text_fragments_batch`.

---

## [1.5.17] — 2026-06-19

### Added (harumi)

- **`text_fragment_bounds(fragments: &[TextFragment]) -> Option<[f32; 4]>`** (`src/extract.rs`) —
  Returns the axis-aligned bounding box `[x, y, width, height]` in PDF points
  covering all fragments in the slice.  Each fragment's vertical extent is
  estimated as baseline ± `font_size × 0.25/0.75` (descender/ascender
  approximation, accurate for most Latin and CJK fonts).  Returns `None` for an
  empty slice.  Useful for computing the cover rectangle needed to erase original
  text in overlay fallback mode.  Exported from the top-level crate.

- **`FragmentReplaceOpts.shrink_to_fit: bool`** (`src/document.rs`) —
  When `true` and `max_width` is set, the replacement font size is reduced
  proportionally (using `calculate_text_width`) until the text fits on one line
  within `max_width`.  Size is never reduced below `min_font_size`.  Default `false`.

- **`FragmentReplaceOpts.min_font_size: f32`** (`src/document.rs`) —
  Floor font size for `shrink_to_fit`.  Default `4.0` pt.

---

## [1.5.16] — 2026-06-18

### Added (harumi)

- **`TextFragment.source_xobject`** (`src/extract.rs`) —
  New public field `source_xobject: Option<(u32, u16)>` on `TextFragment`.
  When a fragment is extracted from a Form XObject stream, this field holds the
  lopdf `ObjectId` `(object_number, generation_number)` of that XObject.
  Complements the existing `source_stream` / `source_op_start` / `source_op_end`
  fields so every extractable fragment — whether it comes from a page content
  stream or a Form XObject — carries a complete source reference.

- **`PageHandle::replace_text_fragments_opts(fragments, new_text, font, opts)`** (`src/document.rs`) —
  Like `replace_text_fragments` but with full placement control via
  `FragmentReplaceOpts`.  Both page content streams and Form XObject streams are
  now handled: fragments with `source_xobject` have their originating operator
  suppressed inside the XObject stream directly, and the replacement text is
  placed on the page at the anchor fragment's coordinates.

- **`FragmentReplaceOpts`** (`src/document.rs`, re-exported from `src/lib.rs`) —
  New `#[non_exhaustive]` options struct for `replace_text_fragments_opts`:
  - `font_size: Option<f32>` — override the anchor fragment's font size (`None` = use fragment's).
  - `max_width: Option<f32>` — wrap the replacement text to this width using `wrap_paragraph`.
  - `y_offset: f32` — shift the placement Y coordinate (default `0.0`).
  - `color: Option<Color>` — text color override (default black).

### Changed (harumi)

- **`replace_text_fragments`** now delegates to `replace_text_fragments_opts`
  with `FragmentReplaceOpts::default()`.  Behaviour is unchanged for existing
  callers.

- **`replace_text_fragments` XObject support** — the function now suppresses
  operators in Form XObject streams (in addition to page content streams).
  Fragments from XObjects (identified by `source_xobject.is_some()`) are grouped
  by ObjectId, and each XObject stream is rewritten with the same
  decompress → `parse_ops` → rebuild → write-back pattern as page streams.

---

## [1.5.15] — 2026-06-18

### Added (harumi)

- **`TextFragment` source-operator fields** (`src/extract.rs`) —
  Three new public fields on `TextFragment` link each fragment back to the
  content-stream operator that produced it:
  - `source_stream: Option<usize>` — zero-based index into the page `/Contents`
    array.  `None` for fragments that come from Form XObjects.
  - `source_op_start: Option<usize>` — byte offset of the `Tj` / `TJ` keyword
    in the decompressed stream identified by `source_stream`.
  - `source_op_end: Option<usize>` — byte offset one past the keyword end
    (`source_op_start + 2` for both operators).
  These fields enable `replace_text_fragments` (below) and give callers full
  traceability from a rendered glyph back to its PDF operator.

- **`PageHandle::replace_text_fragments(fragments, new_text, font)`** (`src/document.rs`) —
  Suppress the `Tj`/`TJ` operators that produced the given `TextFragment` slice
  and place `new_text` at the first fragment's position.
  Each fragment with a valid `source_stream` / `source_op_start` has its
  source operator rewritten to `() Tj` (empty string — glyph not rendered).
  `new_text` is then queued as a `PendingOp::Text` run at the anchor fragment's
  `(x, y, font_size)`.  Returns the number of operators suppressed.
  Primary use case: per-character PDFs (PScript5/Distiller or Type3 layouts)
  where each glyph lives in a separate `BT (ch) Tj ET` block, making
  `replace_text("original line", "translation")` structurally impossible.

### Changed (harumi)

- **`tokenize()` internal return type** (`src/extract.rs`) —
  Changed from `Vec<Token>` to `Vec<(Token, usize)>` to carry the byte offset
  of each token.  This is a private function; no public API is affected.

- **`parse_content_stream()` signature** (`src/extract.rs`) —
  Added `stream_idx: Option<usize>` parameter (private function; callers in
  `extract_text_runs_from_page` pass the loop index; XObject paths pass `None`).

---

## [1.5.14] — 2026-06-18

### Fixed (harumi)

- **Cross-stream BT/ET text state carry** (`src/extract.rs`) —
  `parse_content_stream()` previously reset `in_bt`, the current font name,
  font size, and text position to defaults at the start of every call.
  PScript5.dll/Distiller PDFs occasionally split a single logical BT…ET block
  across multiple stream objects in the page `/Contents` array; the Tj/TJ
  operators in the second and subsequent streams were silently discarded because
  `in_bt` was `false` at their start.  All text-state variables (`in_bt`,
  `font_name`, `tf_font_size`, `font_size`, `tm_y_scale`, `text_x`, `text_y`)
  are now stored in `ParseCarryState` and survive stream boundaries, matching
  the existing behaviour for graphics state (CTM, colour, render mode).

---

## [1.5.13] — 2026-06-18

### Fixed (harumi)

- **XObject font resolution for PScript5.dll/Distiller PDFs** (`src/extract.rs`) —
  `xobject_fonts()` previously fell back to page-level fonts only when the Form XObject
  had *no* `/Resources` dict at all.  When the XObject carried a `/Resources` dict that
  lacked a `/Font` sub-entry (common in PDFs generated by PScript5.dll/Distiller, where
  fonts are declared on the page rather than inside each XObject), the function returned
  an empty font map and all text inside that XObject was silently discarded.  The
  function now always starts with the page fonts as a base and overlays any
  XObject-specific fonts on top, so fonts are resolved correctly in all three cases:
  no XObject `/Resources`, `/Resources` with `/Font`, and `/Resources` without `/Font`.

---

## [1.5.12] — 2026-06-17

### Fixed (harumi)

- **Silent content stream skip on decompression failure** (`src/extract.rs`) —
  `page_content_streams()` and `decode_form_xobject()` previously discarded any
  stream where `stream.decompress()` returned `Err`, producing silently incomplete
  text extraction.  For AES-256 encrypted PDFs generated by PScript5.dll/Acrobat
  Distiller, lopdf may have already decoded the stream during `load_with_password()`,
  leaving the final uncompressed bytes in `stream.content` with the `/Filter` entry
  still present; calling `decompress()` on those bytes fails, dropping the stream.
  Both functions now fall back to `stream.content` directly when `decompress()` fails
  and content is non-empty.  This fixes PDFs returning only 13 fragments instead of
  the expected 40–50+ per page.

- **Zero advance-width fallback** (`src/extract.rs`) — `decode_chars_to_fragment()`
  now uses `char_count × font_size × 0.5` when `total_width == 0.0` after the glyph
  loop.  Prevents `detect_text_columns()` from treating zero-width fragments as
  1-point-wide blobs, which skewed column boundary detection.

### Added (harumi)

- **`ExtractionWarning` diagnostic API** (`src/extract.rs`, `src/document.rs`) —
  New `WarningKind` enum (`StreamDecompressFailed` / `XObjectSkipped`) and
  `ExtractionWarning { kind, stream_id, message }` struct exported from `harumi`.
  New `Document::extract_text_runs_verbose(page)` returns
  `(Vec<TextFragment>, Vec<ExtractionWarning>)` — a non-empty warning list identifies
  which stream object IDs fell back to raw content.

- **`TextFragment.tf_font_size` and `TextFragment.tm_y_scale`** (`src/extract.rs`) —
  Two new fields on the `#[non_exhaustive]` `TextFragment` struct (non-breaking):
  `tf_font_size` is the raw size from the `Tf` operator; `tm_y_scale` is `√(c²+d²)`
  from the last `Tm` matrix.  PDFs using the pattern `1 Tf  9 0 0 9 x y Tm` emit
  `tf_font_size=1` and `tm_y_scale=9`, allowing harumi-ai to recover the true visual
  size without guessing.

---

## [1.5.11] — 2026-06-17

### Fixed (harumi)

- **Horizontal `Tm` in cross-op matching** (`src/replace.rs`) —
  Traditional Japanese PDF generators position each character with an absolute
  `Tm` operator on the same visual line (e.g. `100 700 Tm <65E5> Tj  113 700 Tm <672C> Tj`).
  The intermediate-ops whitelist in `find_cross_op_matches_inner()` and
  `find_cross_tf_matches_inner()` rejected `Tm`, discarding every cross-op or
  cross-Tf match that spanned per-character `Tm` positioning.
  Five coordinated changes:
  (1) `collect_char_segments()` now detects vertical `Tm` (y-delta ≥ 1 pt = new line)
  and flushes; horizontal `Tm` (same y) is silently accumulated, guaranteeing that
  any `Tm` inside a cross-op match range is horizontal and safe to suppress.
  (2) `collect_cross_tf_segments()` applies the same y-delta check — horizontal `Tm`
  no longer breaks cross-Tf segment accumulation.
  (3) `find_cross_op_matches_inner()` adds `Tm` and text-state ops (`Tc`, `Tw`, `Tz`,
  `TL`, `Ts`) to the allowed-intermediate-ops whitelist.
  (4) `find_cross_tf_matches_inner()` same extensions.
  (5) `rewrite_content_stream()` suppresses `Tm`, `Tc`, `Tw`, `Tz`, `TL`, `Ts` ops
  that fall inside a cross-op match region, analogous to the existing `Td`/`Tf`
  suppression.

---

## [1.5.10] — 2026-06-17

### Fixed (harumi)

- **Cross-BT match count always zero** (`src/replace.rs`) —
  `count_matches_in_raw_streams()` had no cross-BT counting pass; only
  intra-segment and cross-Tf passes existed.  For Chrome/Skia Type3 PDFs (one
  character per `BT`/`Tj`/`ET` block), `count_matches_in_page()` returned 0
  even after whitespace normalization, so `replace_text_opts()` never queued
  `PendingOp::Replace`.  Added a cross-BT pass that tracks `cur_font` without
  an `in_bt` guard (PDF text state persists across `BT`/`ET`), collects
  characters with their BT-block index, and counts only matches where the
  first and last characters come from different BT blocks — preventing
  double-counting of intra-BT matches already handled by the existing passes.

- **`find_cross_bt_matches()` font tracking** (`src/replace.rs`) —
  The character-collection loop cleared `cur_font` on every `BT` operator and
  gated `Tf` processing on `in_bt`, causing empty font names for BT blocks
  where a `Tf` from outside or before the block was still in effect (legal per
  PDF spec: text state persists across `BT`/`ET`).  Fixed by removing
  `cur_font.clear()` from the `BT` handler and removing the `in_bt` guard from
  `Tf`, mirroring the proven logic in `diagnose_match_failure()` Tier 3.

---

## [1.5.9] — 2026-06-17

### Added (harumi)

- **`ReplaceOptions` + `PageHandle::replace_text_opts()`** (`src/document.rs`) —
  New options struct and method variant of `replace_text()`.  The primary option is
  `normalize_whitespace: bool`: when `true`, all whitespace is stripped from `old_text`
  before matching and replacement.  This lets callers assembled from
  `TextFragment.text` values joined with spaces (e.g. harumi-ai's default grouping
  produces `"T h e F r e e"`) still match text stored as bare glyphs in Chrome/Skia
  Type3 BT-per-char PDFs (`"TheFree"`).  The matching pipeline in `replace.rs` is
  unchanged; normalization is a one-liner at the API boundary.  `replace_text()`
  itself is unchanged — no semver break.

- **`TextFragment.space_advance`** (`src/extract.rs`) —
  New field on the `#[non_exhaustive]` `TextFragment` struct (non-breaking addition).
  Holds the advance width of the space glyph (U+0020) in PDF points at the
  fragment's font size, or `0.0` when the font has no space glyph.  Callers
  (e.g. harumi-ai) can compare `gap = next.x - (prev.x + prev.width)` against
  `prev.space_advance` to decide whether adjacent fragments represent a word space
  or tight character spacing, avoiding unconditional space insertion that turns
  `"10M+"` into `"1 0 M +"`.

---

## [1.5.8] — 2026-06-17

### Fixed (harumi)

- **`finalize()` CTM isolation** (`src/document.rs`) —
  `finalize()` now calls `wrap_page_contents_in_q_q()` before `append_to_contents()`
  when flushing pending text/draw operations onto an existing page.  Previously, any
  unbalanced `cm` operator in the existing page content could leak into the newly
  appended stream and misplace the added content.  `overlay_from()` already had this
  fix; the `finalize()` path was simply missed.

- **`ctm_stack` persists across multiple content streams** (`src/extract.rs`) —
  `ParseCarryState` gains a `ctm_stack: Vec<[f32; 6]>` field (initialized to
  `[IDENTITY_CTM]`) that replaces the local `ctm_stack` variable inside
  `parse_content_stream()`.  Per the PDF spec, multiple streams in a `Contents`
  array share the same graphics state; previously each stream restarted the CTM
  stack from `state.ctm` (last `Do`-time CTM only), causing incorrect text
  coordinates when a page had several content streams with `cm` operators between
  them.  `extract_text_from_xobjects()` saves/restores the stack around each
  Form XObject call so every XObject gets a fresh stack seeded with its own
  `multiply_ctm(do_ctm, xobj_matrix)`.

- **Cross-BT `Tj` replacement for Type3 fonts** (`src/replace.rs`) —
  Chrome/Skia PDFs place each character in its own `BT … Tj … ET` block.
  The existing `rewrite_content_stream()` only matched text within a single BT/ET
  block, so `replace_text()` always returned 0 on these PDFs.
  New `CrossBtMatch` struct + `find_cross_bt_matches()` function detect replacement
  targets that span multiple BT/ET blocks.  The rewriter condenses all matched
  blocks into one, preserving the first block's positioning setup (Tf/Tm/Td),
  emitting the replacement text, and suppressing the remaining blocks.

---

## [1.5.6] — 2026-06-15

### Changed

- The English changelog now documents cross-`Tf` text matching,
  `TranslationMode::InPlace`, `TranslateOptions::cover_color`, synthetic bold
  rendering, and related harumi-ai features (previously documented only under v1.4.5).

---

## [1.5.5] — 2026-06-15

### Fixed (harumi)

- **Overlay CTM coordinate transform** (`src/extract.rs`) —
  `parse_content_stream()` now tracks `q`/`Q`/`cm` graphics-state operators and
  maintains an internal CTM stack.  Text coordinates are transformed to page space
  at emission time via `apply_ctm()`.  The CTM that is active at each `Do` operator
  is captured in `ParseCarryState.ctm` and forwarded to
  `extract_text_from_xobjects()`, which composes it with each Form XObject's own
  `/Matrix` before parsing the XObject's content stream.

  Chrome/Skia PDFs open with `q → 0.24 0 0 -0.24 0 841.92 cm → Do → Q` at the top
  of the page content stream.  Before this fix, `TextFragment` coordinates were in
  the XObject's local space (e.g. x=500, y=3000) rather than page space (x=120,
  y=121).  Overlay mode used the raw local coordinates, causing translated text to
  appear tiny, inverted, and clustered in the top-left corner of the page.

---

## [1.5.4] — 2026-06-15

### Fixed (harumi)

- **Type3 font support in text extraction** (`src/extract.rs`) —
  `collect_font_dict_entries()` matched only `Type0`, `Type1`, `MMType1`, and
  `TrueType` subtypes; `/Subtype /Type3` fonts fell through to `_ => continue`
  and were never added to the font map.  Chrome/Skia-generated PDFs (e.g. fonts
  F34/F35/F36 in Sample.pdf) use exclusively Type3 fonts, so the `fonts`
  `HashMap` was empty and no `TextFragment`s were produced — causing
  `harumi-ai` translation output to be zero.
  Type3 fonts share the same 1-byte character-code scheme and `/ToUnicode` CMap
  structure as Type1/TrueType, so routing them through `collect_simple_font()`
  is sufficient.  A single `| Some(b"Type3")` added to the match arm fixes the
  extraction path.

---

## [1.5.3] — 2026-06-15

### Fixed (harumi)

- **Form XObject discovery via inherited `/Resources`** (`src/extract.rs`) —
  `extract_text_from_xobjects()` previously looked only at the page dict's own
  `/Resources` key; when it was absent (Chrome/Skia places `/Resources` on a
  parent `/Pages` node per PDF §7.7.3), the function returned early and produced
  zero text fragments.  A new `collect_inherited_xobject_ids()` helper walks the
  `/Parent` chain to find `/Resources/XObject`, matching the fix applied to
  `collect_fonts_inner()` in v1.5.2.  Chrome/Skia-generated PDFs now have their
  text correctly extracted via the Overlay fallback path.

- **`replace_text()` now rewrites Form XObject content streams** (`src/replace.rs`,
  `src/document.rs`) — `count_matches_in_page()` and `rewrite_page_streams()` only
  scanned the page's `/Contents` streams.  Text in Form XObjects (the common structure
  in Chrome/Skia PDFs) was never found, so `replace_text()` always returned 0 and
  `harumi-ai` InPlace mode fell back to Overlay for every line.
  - `count_matches_in_page()` refactored into `count_matches_in_raw_streams()` (shared
    helper, ReDoS guard + cross-Tf pass) and extended to also search XObject streams via
    `count_matches_in_inherited_xobjects()`.
  - `rewrite_form_xobject_streams()` discovers Form XObjects from inherited resources,
    rewrites each one's content with the new font encoding, and returns the modified
    `(xobj_id, new_content, fonts_used)` triples.
  - `add_font_to_xobject_resources()` registers the new font in the XObject's own
    `/Resources/Font` dict (inline or indirect), keeping XObject resources self-contained.
  - `finalize()` Replace pass calls `rewrite_form_xobject_streams()` after
    `rewrite_page_streams()`, updates XObject stream content in-place (removes `/Filter`,
    sets `/Length`), and registers the new font per XObject.

### Tests

- `extract_xobjects_from_inherited_resources` — Type1 font + inherited `/Resources/XObject`
  (validates the P0 parent-chain walk).
- `extract_cid_xobject_inherited_resources` — Type0/CID font + Identity-H + ToUnicode CMap
  + `<XXXX> Tj` hex glyph IDs inside an inherited XObject (validates the actual Chrome/Skia
  decode path that was previously untested).
- `replace_text_in_form_xobject_inherited_resources` — end-to-end round-trip: build a
  synthetic Chrome/Skia style PDF (Type0/CID + inherited `/Resources/XObject`), call
  `replace_text("Hi", "Bye", font)`, save and reload, assert text was replaced.

---

## [1.5.2] — 2026-06-15

### Fixed (harumi)

- **Font inheritance from ancestor Pages nodes** (`src/extract.rs`) —
  `collect_fonts_inner()` now walks the `/Parent` chain when a page has no
  `/Resources` dictionary.  PDF §7.7.3 permits fonts to be declared on ancestor
  Pages nodes; Chrome/Skia-generated PDFs commonly do this, causing the font map
  to be empty and all text extraction to fail silently.

### Fixed (harumi-ai)

- **JSON repair for LLM-emitted unescaped quotes** (`src/extractor.rs`) —
  `json_to_translated_pages()` now tries a direct `serde_json` parse first, then
  falls back to `repair_json_strings()`, a char-level state machine that escapes
  interior unescaped `"` inside `"text"` string values that LLMs sometimes emit
  without the required `\"` escaping (e.g. section references).  4 unit tests added.
- **Prompt instruction for quote escaping** (`src/prompts.rs`) —
  `translation_system_prompt()` and `layout_correction_prompt()` now explicitly
  instruct the model to escape double-quotes inside translated text values as `\"`.
- **Default `max_tokens` raised 4 096 → 16 000** (`src/providers/anthropic.rs`) —
  prevents mid-translation truncation on dense documents.

---

## [1.5.1] — 2026-06-15

### Fixed (harumi-ai)

- **CJK byte-slice panic in InPlace debug log** (`harumi-ai/src/inplace.rs`) —
  debug logging truncated `line.text` by byte index (`&s[..s.len().min(60)]`), which panicked
  when a Japanese/Chinese/Korean string had byte offset 60 inside a multi-byte UTF-8 character
  (e.g. the kana `く`).  Fixed by switching to `chars().take(60).collect::<String>()`.
  Added 10 unit tests to guard against regression.

### Changed (harumi-ai)

- `repeat().take()` → `std::iter::repeat_n()` in `inplace.rs` and `overlay.rs` (Clippy lint).
- Manual `div_ceil` arithmetic replaced with `div_ceil()` in `overlay.rs` (Clippy lint).

---

## [1.5.0] — 2026-06-15

### Added (harumi)

- **`group_text_fragments(fragments, strategy) -> Vec<TextGroup>`** (`src/extract.rs`) —
  merges individual `TextFragment`s into logical text blocks before handing them to a
  translation model.  Three strategies are available via `GroupingStrategy`:
  - `Raw` — identity (one fragment = one group)
  - `Line` — fragments within ±½ font-size on the same baseline are merged
  - `Paragraph` — adjacent lines separated by a gap ≤ 1.5 × line height are merged
  `TextGroup` exposes `text: String`, `fragments: Vec<TextFragment>`, and a bounding box
  `(x, y, width, height)`.  Exported from the crate root along with `GroupingStrategy` and
  `TextGroup`.

- **`font_covers_char(font_bytes: &[u8], ch: char) -> bool`** (`src/document.rs`) —
  queries the font's `cmap` table via ttf-parser to determine whether the font contains a
  glyph for `ch`.  Returns `false` when `font_bytes` cannot be parsed.  Useful for choosing
  between primary and fallback fonts before embedding.

- **Form XObject recursive text extraction** (`src/extract.rs`) —
  `extract_text_runs` now descends into `Form`-subtype XObjects referenced by `Do` operators
  in the page content stream.  Headers, footers, and watermarks stored as Form XObjects are
  included in the extracted fragments.  Recursion depth is capped at 5.  Each XObject uses
  its own `/Resources` font dictionary, falling back to page-level fonts when absent.

- **Cross-content-stream graphics state** (`src/extract.rs` — `ParseCarryState`) —
  When a page `/Contents` entry is an array of streams, the PDF spec requires colour and
  render-mode state to carry over between streams.  A new `ParseCarryState { cur_color,
  cur_render_mode }` struct is propagated across `parse_content_stream` calls so that text
  in the second stream inherits colour or render-mode operators set in the first stream.

- **`extract_table_cells(fragments, page_width, page_height) -> Vec<TableCell>`** (`src/extract.rs`) —
  detects table structure from a flat `TextFragment` slice using two independent passes:
  - **Columns** — delegates to `detect_text_columns` (reuses the X-density gap algorithm).
  - **Rows** — after `sort_by_reading_order`, fragments are clustered by Y proximity: a gap
    larger than `½ × font_size` of the row's first fragment starts a new row.
  Each occupied `(row, col)` pair becomes one `TableCell` with 0-based `row`/`col` indices,
  merged `text` (fragments within the cell are joined left-to-right), and a bounding box
  `(x, y, width, height)`.  Results are sorted by row then column.
  **Limitation (documented):** detection is heuristic.  PDFs without visible grid lines,
  merged cells, or nested tables may produce incorrect row/column assignments.
  `TableCell` and `extract_table_cells` are exported from the crate root.

### Added (harumi-ai)

- **`OverflowStrategy`** (`harumi-ai/src/pdf_translator.rs`) — controls what happens when
  translated text is wider than the original bounding box:
  - `Shrink { min_font_size: f32 }` — scale the font down to `min_font_size` (default
    `6.0 pt`).  This was the only behaviour before; it is now the explicit default.
  - `Truncate { min_font_size: f32 }` — scale down first; if still too wide at
    `min_font_size`, clip the text and append `"…"`.
  Set via `TranslateOptions::overflow` or `TranslateOptionsBuilder::overflow(strategy)`.

- **`TranslateOptions::font_fallbacks: Vec<Vec<u8>>`** — additional TTF/OTF fonts tried in
  order when the primary `font` does not contain a glyph for a character.  harumi-ai
  partitions each translated text run into sub-runs by font (using `split_by_font`), embeds
  only fonts that are actually used, and renders each sub-run at the correct x offset.
  Add fallbacks via `TranslateOptionsBuilder::add_font_fallback(bytes)`.

- **`TranslateOptions::progress_fn`** — optional callback invoked after each batch of pages
  is translated, with signature `Fn(pages_done: u32, total_pages: u32)`.  Intended for
  streaming progress to clients that would otherwise time out on large PDFs.  Register via
  `TranslateOptionsBuilder::on_progress(fn)`.  Works for all three `TranslationMode`s.

---

## [1.4.5] — 2026-06-15

### Added (harumi)

- **Cross-Tf (cross-font) text matching in `replace_text`** (`harumi/src/replace.rs`) —
  `replace_text` / `can_replace_text` now match text that spans `Tf` (font-change) operators
  within the same BT/ET block.  Japanese PDFs frequently encode a single visual line across
  multiple font runs (e.g. body Kanji in `F1`, bracket characters in `F2`), so the old
  single-segment matching missed these lines entirely.  New helpers:
  `collect_cross_tf_segments()` merges characters across `Tf` without splitting; the
  existing `find_cross_op_matches_inner()` whitelist is extended with `b"Tf" => true`;
  `find_cross_tf_matches_inner()` emits matches only when the op range contains at least
  one `Tf` (no double-counting with same-font matches); and `rewrite_content_stream()`
  suppresses intermediate `Tf` ops inside a match region the same way it already
  suppressed intermediate `Td` ops.  `Tm` operators always break the merged segment
  (absolute position reset = new visual line).  `CharEntry` gains a `font_name` field so
  per-character advance widths are computed from the correct font in the cross-Tf case.

- **`PageHandle::diagnose_replace_failure(old_text) -> &'static str`** — public helper
  that classifies why `replace_text` returned 0 for a given string.  Returns one of
  `"cross-Tf"` (text found in merged view but not in per-font segments — should not
  appear after this release), `"vertical-Td-or-Tm"` (text found in a single-font segment
  but a line break interrupted the op range), or `"text-not-in-stream"` (text not present
  in any segment at all).  Intended for debug logging in harumi-ai fallback branches.

### Added (harumi-ai)

- **Per-character PDF support for InPlace mode** (`harumi/src/replace.rs`) — `find_cross_op_matches_inner()`
  now allows horizontal-only `Td`/`TD` operators (ty == 0) between `Tj`/`TJ` operators when building
  cross-operator matches.  The per-character advance pattern common in Japanese PDFs (`(A)Tj 12 0 Td (B)Tj …`)
  is now matched and the intermediate `Td` operators are suppressed in the rewritten stream.
  Width compensation uses `Tz` (horizontal scale) when 70%–130% of the original advance, falling back
  to `Td` otherwise.  Both `rewrite_content_stream` and `rewrite_stream_preserve_font` updated.

- **InPlace fallback debug logging** (`harumi-ai/src/inplace.rs`) — in debug builds
  (`cfg!(debug_assertions)`), each line that falls back to overlay now emits an
  `[harumi-ai] fallback page=N reason=R text=…` line to stderr, where `R` is the reason
  returned by `PageHandle::diagnose_replace_failure`.  Zero overhead in release builds.

- **`TranslationMode::InPlace`** (`harumi-ai/src/inplace.rs`, `pdf_translator.rs`) — new translation
  mode that rewrites PDF content streams directly via `harumi::PageHandle::replace_text()`. The
  original `Tj`/`TJ` operators are replaced in-place so the source text is eliminated from the
  stream; white cover rectangles are not needed. Lines where no match is found (e.g. per-character
  Japanese PDFs with `Td` between each `Tj`) fall back automatically to the overlay approach for
  that line only.  Enable with `opts.mode = TranslationMode::InPlace`.

- **`TranslateOptions::cover_color`** (`harumi-ai/src/pdf_translator.rs`) — optional RGB cover
  color for overlay mode (default: `None` = white `[1.0, 1.0, 1.0]`). Useful when the source
  PDF has a non-white background (safety signs, coloured headers). Also exposed via
  `TranslateOptionsBuilder::cover_color()`.

### Changed (harumi-ai)

- **Synthetic bold for headings/bold lines** (`harumi-ai/src/overlay.rs`) — translated text on
  lines where `is_heading || is_bold` is now rendered with `add_text_styled(bold=true)`, which
  uses PDF render mode 2 (fill+stroke, `stroke_width ≈ font_size × 0.04`). No extra font file
  required.

---

## [1.4.3] — 2026-06-15

### Changed (harumi-ai)

- **Per-line font size in overlay mode** (`harumi-ai/src/overlay.rs`) — replaced the
  global `global_body_fs` heuristic (derived from inter-line gaps) with
  `TextFragment.font_size` for each translated line. The global estimate was
  systematically smaller than the actual font size in dense CJK layouts, causing
  translated text to render too small and white cover rectangles to be too short.

---

## [1.4.2] — 2026-06-15

### Changed (harumi-ai)

- **Overlay mode layout accuracy** (`harumi-ai/src/overlay.rs`) — seven fixes for
  layout-preserving PDF translation:
  - **White rect height** now uses per-line `line_height` (derived from actual inter-line
    gap) instead of the global `body_font_size * 1.3` constant.
  - **White rect width** now uses the actual right edge of text fragments plus 2 pt
    padding instead of `page_width - x - 20` fixed margin.
  - **White rect descender coverage** now computed from the font's real descender ratio
    via `ttf-parser` (`face.descender() / face.units_per_em()`) instead of `body_fs * 0.08`.
  - **Translated text Y coordinate** now places text exactly at the original baseline Y
    (`line.y`) instead of applying an arbitrary `- scaled * 0.1` shift.
  - **Multi-column support** — `harumi::detect_text_columns()` detects column boundaries;
    fragments are grouped per column independently, preventing row interleaving on
    2-column PDF layouts. `avail_w` is now bounded by the column right edge rather than
    the page edge.
  - **Heading detection improvement** — `TextFragment::is_bold` (v1.4.1) now contributes
    to `is_heading` detection alongside the existing gap + margin heuristic.
  - **Reading-order sort** now delegates to `harumi::sort_by_reading_order()` (NaN-safe)
    instead of a custom inline comparator.

---

## [1.4.1] — 2026-06-15

### Added

- **`TextFragment::is_bold`** — `true` when the font name indicates a bold weight
  (keywords: Bold, Heavy, Black, Semibold, Demibold, Extrabold).

- **`TextFragment::is_italic`** — `true` when the font name indicates italic or oblique
  style (keywords: Italic, Oblique, Slanted).

- **`TextFragment::font_family`** — font family name derived from the PostScript
  `/BaseFont` entry, with subset prefix (e.g. `"ABCDEF+"`) and style suffixes stripped.
  Empty string when no `/BaseFont` is present.

- **`TextFragment::base_font`** — full PostScript base font name (subset prefix stripped).
  Examples: `"Helvetica-BoldOblique"`, `"NotoSansJP-Regular"`.
  Empty string when no `/BaseFont` is present.

- **`detect_text_columns(fragments, page_width) -> Vec<ColumnZone>`** — infers column
  layout from an X-density histogram of text fragments. Gaps of at least 15 pt with no
  text are treated as column separators. Returns one `ColumnZone` per detected column.

- **`ColumnZone`** — struct with `x_start: f32` and `x_end: f32` (PDF-point coordinates)
  returned by `detect_text_columns`.

---

## [1.4.0] — 2026-06-14

### Added

- **`PageHandle::scale_page_content(scale_x, scale_y)`** — scales all existing page content
  by inserting a `cm` (Concatenate Matrix) operator as a new leading content stream.
  Useful for enlarging a page from A4 to A3 while keeping content proportional.
  See also `resize_page_with_content` for the common "change page size + scale content" workflow.

- **`PageHandle::resize_page_with_content(new_width, new_height)`** — resizes the page's
  MediaBox and scales all existing content proportionally in one call.

- **`Document::overlay_from(other)`** — overlays each page of `other` on top of the
  corresponding page of `self` using a PDF Form XObject. Useful for stamping watermarks,
  signatures, or full-page graphics from a second document. Pages in `self` beyond
  `other`'s page count are left untouched.

- **`Document::clear_outline()`** — removes all bookmarks/table-of-contents entries from
  the document, including any not-yet-saved pending bookmarks and any `/Outlines` tree
  already present in a loaded PDF.

- **`Document::attach_file(filename, data, mime_type)`** — embeds an arbitrary file as a
  PDF attachment (`/EmbeddedFiles`). The file is compressed with FlateDecode before
  embedding.

- **`Document::list_attachments()`** — lists all file attachments embedded in the document.
  Returns `Vec<AttachmentInfo>` with filename, size, and optional MIME type.

- **`AttachmentInfo`** — returned by `list_attachments()`. Fields: `filename: String`,
  `size: usize`, `mime_type: Option<String>`.

### Fixed

- **`add_text_with_opacity` and `add_text_with_rotation` now appear on docs.rs** — these
  methods were defined inside the `#[cfg(feature = "draw")]` impl block (because opacity
  uses the `draw` feature's `ExtGStateRegistry`), so they were invisible when docs.rs
  built with default features only. Added `[package.metadata.docs.rs]` to Cargo.toml
  to build docs with all features enabled.

---

## [1.3.2] — 2026-06-14

### Fixed

- **`build_hmtx` advance_width wrong for "mono" glyphs** (`gid >= num_h_metrics`) —
  the lsb-only section bytes were misread as advance_width and the next glyph's lsb
  was misread as the current glyph's lsb. Fixed to read the last longHorMetric's
  advance_width for mono glyphs and the correct per-glyph lsb offset.

- **`hhea.numberOfHMetrics` undercount** — was capped with `.min(original_num_h_metrics)`.
  Since `build_hmtx` writes all subset glyphs as full 4-byte longHorMetric entries, the
  field must equal `gids_to_keep.len()`.

- **`head.checkSumAdjustment` always 0** — the per-table and full-font checksums were
  never computed. `assemble_font` now writes correct per-table checksums to the table
  directory and sets `checkSumAdjustment = 0xB1B0AFBA − full_font_sum`. The original
  font's non-zero checkSumAdjustment was also being copied into the subset, corrupting
  the sum; it is now zeroed before assembly.

- **Glyph data not 4-byte aligned** — TrueType requires each glyph's data to start on
  a 4-byte boundary. `build_glyf` now pads each glyph with zero bytes to the next
  4-byte boundary. The `loca` format auto-upgrades to long (format 1) if any offset
  exceeds the 131 070-byte short-format limit, with `head.indexToLocFormat` updated
  accordingly.

- **`hhea` and `head` advisory metrics not updated after subsetting** —
  `advanceWidthMax`, `minLeftSideBearing`, `minRightSideBearing`, and `xMaxExtent` in
  `hhea`, and the font bounding box in `head`, are now recomputed from the rebuilt hmtx
  and glyf tables.

- **`char_to_gid` dropped second char when two chars share a glyph** — `char_to_gid`
  was built by inverting `gid_to_char` (one char per GID), silently dropping any
  Unicode codepoint that maps to the same glyph as an earlier codepoint. `SubsetResult`
  now carries a pre-built `char_to_gid` mapping derived directly from all input chars,
  so both codepoints correctly encode to the same new GID.

- **`hhea`/`maxp` bounds checks too loose** — `hhea.len() >= 34` allowed reading bytes
  34–35 with only 34 bytes present; corrected to `>= 36`. `maxp.len() >= 4` allowed
  reading bytes 4–5 with only 4 bytes; corrected to `>= 6`.

- **`head.indexToLocFormat` upgrade logic dead and incorrect** — the previous upgrade
  check compared a long-format loca length against a short-format expected size,
  triggering incorrectly for large subsets of long-format fonts. When it did trigger it
  wrote only the high byte of the big-endian u16, producing 0x0100 (256) instead of
  0x0001. Replaced with a correct check: upgrade only when the max glyph offset exceeds
  the short-format limit (131 070 bytes).

---

## [1.3.1] — 2026-06-14

### Fixed

- **Embedded fonts rendered as ● in macOS Preview and PSPDFKit** — the internal TTF
  subsetter was copying all optional tables verbatim from the source font, including
  `GSUB`, `GPOS`, `gvar`, `fvar`, `post`, `vhea`, `vmtx`, and others. After subsetting
  to a small character set these tables contain stale GID references pointing to glyphs
  that no longer exist. macOS Core Text and PSPDFKit validate embedded fonts and reject
  them as malformed when GID references are inconsistent, causing every glyph to render
  as a ● replacement character.

  The subsetter now uses a whitelist approach: only the core TrueType tables (`head`,
  `hhea`, `maxp`, `glyf`, `loca`, `hmtx`) and safe hinting tables (`fpgm`, `prep`,
  `cvt`, `gasp`) are included in the subset. All other tables — OpenType layout
  (`GSUB`, `GPOS`, `GDEF`, `BASE`), variable-font data (`gvar`, `fvar`, `avar`, `HVAR`,
  `STAT`), and metadata tables (`post`, `name`, `vhea`, `vmtx`, `kern`) — are stripped.
  This is correct for PDF CIDFont embedding with Identity-H encoding, where no OpenType
  shaping is applied.

- **Composite glyph component GIDs not rewritten after subsetting** — when a glyph
  composited from component glyphs was included in the subset, `build_glyf` was copying
  the composite record verbatim, leaving component GID references pointing to the original
  (pre-subset) GID values. After subsetting those GIDs are remapped to new sequential
  positions, so the component references were wrong. `build_glyf` now rewrites component
  GIDs in composite glyph records to their new positions.

- **GID→char mapping incorrect when composite deps expand the kept-glyph set** — the
  char-to-GID mapping was derived from `GlyphRemapper` which only knew about explicitly
  requested glyphs, not the composite dependencies added inside `subset()`. If a composite
  dependency glyph had an original GID that sorted before a requested glyph, the new-GID
  positions were off by one or more. The mapping now uses the final `gids_to_keep` set
  (returned from `subset()`) which includes all composite dependencies.

---

## [1.3.0] — 2026-06-13

### Added (Phase 24: Text Extraction Quality)

- **`sort_by_reading_order(fragments: &mut [TextFragment])`** — reorder text fragments from
  content-stream order to human-readable reading order: top-to-bottom, left-to-right. Handles
  NaN/Infinity coordinates safely. Useful for post-processing `extract_text_runs()` output
  when visual scanning order matters (e.g., multi-column layouts, RTL scripts with fall-back).

- **`glyph_name_to_char()` uni<XXXX> pattern support** — extended AGL glyph name decoding
  to recognize `uni0041`-style (AGL 2.0) patterns, where the hex code directly maps to a
  Unicode scalar. Example: `uni30A2` → `'ア'` (U+30A2). Validates hex length (1-8 chars)
  to reject malformed glyphs silently rather than panic.

- **`Document::extract_page_images(page) -> Vec<PageImage>`** — extract all images from a
  scanned PDF page (previously only returned the largest image). Returns an error if no
  Image XObjects are found.

### Added (Phase 25: AI/RAG Utilities)

- **`TextChunk` struct** — semantic text block extracted from a page, with fields:
  - `text: String` — concatenated fragment text
  - `bbox: [f32; 4]` — bounding box `[x, y, width, height]`
  - `chunk_type: ChunkType` — `Heading(1..=4)` or `Paragraph`
  - `avg_font_size: f32` — average font size of constituent fragments

- **`ChunkType` enum** — `Heading(u8)` (levels 1–6 inferred from font size ratio) or
  `Paragraph`. Marked `#[non_exhaustive]` for future heading levels.

- **`Document::extract_text_chunks(page) -> Vec<TextChunk>`** — extract semantic text blocks
  from a page with automatic heading detection. Algorithm:
  1. Extract text fragments via `extract_text_runs()`
  2. Sort by reading order (top→bottom, left→right)
  3. Filter out invisible fragments (OCR layers)
  4. Group fragments into lines by y-coordinate (±`font_size * 0.5` tolerance)
  5. Estimate baseline font size (minimum of first 10 lines)
  6. Classify lines as headings or paragraphs by font size ratio:
     - ≥1.8× → H1, ≥1.5× → H2, ≥1.3× → H3, ≥1.15× → H4
     - Otherwise → Paragraph
  7. Merge consecutive same-type lines into chunks
  8. Compute bbox as union of constituent fragments

- **`Document::extract_as_markdown(page) -> String`** — extract text from a page as
  Markdown-formatted output. Uses `extract_text_chunks()` internally:
  - Headings: `"#".repeat(level) + " " + text`
  - Paragraphs: plain text
  - Double newlines between blocks

### Security & Robustness

- **NaN/Infinity defensive programming** — all new functions filter malformed floating-point
  values (NaN, Infinity, negative font sizes) that can occur in untrusted PDFs:
  - `group_into_lines()`: fallback tolerance if `font_size` is non-finite
  - `estimate_baseline_font_size()`: exclude NaN/Infinity from baseline calculation
  - `classify_by_ratio()`: treat NaN ratios as paragraphs (unclassified)
  - `sort_by_reading_order()`: place NaN/Infinity coordinates at the end of sort order

### Test Coverage

- Phase 24: 2 integration tests (`uni_glyph_name_pattern_decoding`, `sort_by_reading_order_*`)
- Phase 25: 7 integration tests (`extract_text_chunks_*`, `extract_as_markdown_*`)
- All doctests compile and pass

---

## [0.8.0] — 2026-06-06

### Added

- **`PageHandle::replace_text_resubset(old_text, new_text, font_bytes)`** — replace text in an
  existing content stream while expanding the font subset to include new characters. Accepts the
  original (unsubsetted) TTF/OTF bytes; harumi generates a new subset covering all existing
  characters plus the new ones, re-encodes every content stream that references the font (GIDs
  may shift), and performs the replacement in one `save()` call. Works for any language —
  Chinese, Korean, Arabic — as long as the supplied font contains the characters.
  Only CIDFontType2 fonts with `CIDToGIDMap /Identity` are supported.

- **`InlineSpan`** struct + **`FlowDocument::push_paragraph_styled(spans)`** — mixed bold/italic/
  color inline text within a `FlowDocument` paragraph. Bold is rendered with PDF fill+stroke mode
  (render mode 2, stroke width = 4% of font size); italic uses a 12° horizontal shear text matrix.
  Both are synthetic effects that require no separate bold/italic font file.

- **`PageHandle::add_text_styled(text, font, pos, size, color, bold, italic)`** — lower-level
  styled text method exposed on `PageHandle` for use outside `FlowDocument`.

- HTML inline styles in `render_html_to_pdf`: `<strong>`/`<b>` → bold, `<em>`/`<i>` → italic,
  `<span style="color: #RRGGBB">` → color (hex, 3-digit, and `rgb()` forms), `<a href>` → blue
  link color `[0, 0, 0.8]`.

- TTC (TrueType Collection) E2E tests — `tests/e2e_ttc.rs` (5 cases) using a synthetic 2-face
  TTC constructed at runtime from the existing NotoSansJP fixture.

- WASM smoke test — `tests/wasm_smoke.rs` with `#[wasm_bindgen_test]`, runnable via
  `wasm-pack test --node`.

- CI: `cargo semver-checks` job (default + all-features); `wasm-test` job (`wasm-pack test --node`).

- **`Document::set_encryption_aes256(user_password, owner_password)`** — AES-256-CBC write
  encryption (PDF 2.0 V5/R6). A fresh 32-byte key is generated per `save()` via
  `getrandom::fill()` (OS RNG — never falls back to a weaker source). Requires
  Acrobat X+ / Chrome / Firefox or any modern PDF reader. Use `set_encryption` (RC4-128) for
  maximum backward compatibility with older viewers. `getrandom = "0.4"` added as a direct
  dependency; WASM targets continue to use the `wasm_js` backend.

### Fixed

- **Nested `/Pages` tree inherited-attribute loss** (`remove_page`, `insert_blank_page`,
  `reorder_pages`) — when these methods re-parent pages directly to the root `/Pages` node, any
  attributes inherited from intermediate `/Pages` nodes (`/MediaBox`, `/CropBox`, `/Rotate`,
  `/Resources`, `/UserUnit`) were silently lost. The new `realize_page_inherited_attrs()` helper
  materializes those values directly onto each page dict before the `/Parent` reference is changed.
  Three regression tests added (`nested_pages_*`).

---

## [0.7.0] — 2026-06-03

### Added

- **`Document::set_encryption(user_password, owner_password)`** — encrypts the document at
  `save()` / `save_to_bytes()` / `save_to_writer()` time using 128-bit RC4 (PDF revision 3).
  Pass an empty `user_password` to allow anyone to open the file while still restricting editing
  to the owner password. The document `/ID` trailer entry required by encryption is generated
  automatically from system time + process ID.
  Returns `Error::InvalidInput` if called after `save()`.

- **`PageHandle::add_squiggly(rect, color)`** — wavy underline markup annotation.
  Completes all four PDF standard text-markup subtypes: Highlight, Underline, StrikeOut, Squiggly.

- **`PageHandle::media_box()`** / **`PageHandle::set_media_box(rect)`** — read (with parent-chain
  inheritance) and override the page's physical size (`/MediaBox`).

- **`PageHandle::crop_box()`** / **`PageHandle::set_crop_box(rect)`** — read/write the visible-area
  clip (`/CropBox`). Returns `None` when unset.

- **`PageHandle::trim_box()`** / **`PageHandle::set_trim_box(rect)`** — read/write the intended
  print area (`/TrimBox`). Returns `None` when unset.

- **`PageHandle::bleed_box()`** / **`PageHandle::set_bleed_box(rect)`** — read/write the bleed area
  for print production (`/BleedBox`). Returns `None` when unset.

All box methods use `[x, y, width, height]` in PDF points (bottom-left origin), consistent with
the rest of the harumi API.

---

## [0.6.0] — 2026-06-03

### Added

- **`Document::from_file_with_password(path, password)`** /
  **`Document::from_bytes_with_password(bytes, password)`** — load and decrypt password-protected
  PDFs. Both user and owner passwords are accepted; the document is fully decrypted in memory.

- **`Document::is_encrypted()`** — returns `true` if the PDF was encrypted when it was loaded.
  Remains `true` after a successful `from_*_with_password` call.

- **`Error::WrongPassword`** — dedicated error variant returned when the supplied password does not
  match the document's user or owner password.

- **`PageHandle::add_highlight(rect, color)`** — highlight markup annotation.
  Includes auto-generated `QuadPoints` (upper-left → upper-right → lower-left → lower-right order,
  matching Adobe Acrobat's convention).

- **`PageHandle::add_underline(rect, color)`** — underline markup annotation (with `QuadPoints`).

- **`PageHandle::add_strikeout(rect, color)`** — strikethrough markup annotation (with `QuadPoints`).

- **`PageHandle::add_sticky_note(point, contents)`** — Text (sticky-note) annotation.
  `contents` is encoded as UTF-16BE for full Unicode support. The icon appears at `[x, y]`
  in PDF points; default collapsed state (`/Open false`).

- **`Document::form_fields() -> Result<Vec<FormField>>`** — lists all interactive form fields.
  Recursively traverses the AcroForm `/Fields` tree; only leaf fields are returned with their
  full dotted name path, `FieldType`, and current string value.

- **`Document::fill_form(values: &[(&str, &str)]) -> Result<usize>`** — fills form fields by name.
  Text fields receive the string value directly. Checkbox / radio fields are set to
  `/Yes` for truthy strings (`"true"`, `"yes"`, `"on"`, `"1"`, case-insensitive) and `/Off` for
  everything else. Automatically sets `/NeedAppearances true` on the AcroForm dictionary so
  viewers regenerate the visual appearance. Returns the number of updated fields.
  Returns `Error::InvalidInput` if called after `save()`.

- **`FormField`** — public struct: `name: String`, `field_type: FieldType`, `value: String`.
  Marked `#[non_exhaustive]`.

- **`FieldType`** enum — `Text`, `Checkbox`, `Radio`, `Choice`, `Signature`, `Unknown`.

- **AGL table expanded 214 → ~330 entries** — adds Central European characters (Abreve/abreve,
  Cacute/cacute, Dcaron/dcaron, Nacute/nacute, Uring/uring, and ~60 more), the common ligatures
  `ff` / `ffi` / `ffl`, and lowercase `euro`. Improves `extract_text_runs` coverage for Polish,
  Czech, Hungarian, Turkish, and Romanian documents.

- **Identity-H GID fallback** in `extract_text_runs` — Type0 CID fonts that lack a `/ToUnicode`
  CMap entry are now decoded by treating the 2-byte character code directly as a Unicode scalar
  value (best-effort; correct for BMP characters encoded in Identity-H fonts).

### Fixed

- `from_file_with_password` / `from_bytes_with_password` — `lopdf::Error::IO` is now correctly
  mapped to `harumi::Error::Io` instead of `harumi::Error::Pdf`.

---

## [0.5.1] — 2026-05-28

### Changed

- **WASM demo** — replaced the simple stamp/OCR form with a full annotation editor:
  text placement, rectangle highlight, straight line, and freehand pen tools.
  PDF.js renders a live preview; annotations are applied via harumi's `draw` API
  and downloaded as a modified PDF.
- **WASM demo** — default Hack Regular font bundled; no font upload required.
- **CI** — fixed macOS-only `Geneva.ttf` test skipping on Linux runners.

---

## [0.5.0] — 2026-05-27

### Added

- **`Document::add_bookmark`** — appends a named PDF document outline entry (flat bookmarks list).
  Bookmarks are visible in the PDF viewer's navigation/outline panel.
  Title strings containing non-ASCII characters (CJK, accented Latin, etc.) are automatically
  encoded as UTF-16BE with BOM for full Unicode compatibility.

- **`PageHandle::add_link_url`** — adds an invisible URI link annotation to a page.
  Clicking the area in a PDF viewer navigates to the given URL. Uses the standard `/A /URI` action.

- **`PageHandle::add_link_internal`** — adds an invisible internal link annotation that jumps to
  a specific page number within the same document. Uses a `/Dest [pageRef /XYZ]` destination.

- **`HeaderFooter`** (`flow` feature) — header/footer configuration struct for [`FlowDocument`].
  Set `FlowOptions::header` or `FlowOptions::footer` to render left / center / right text on
  every page. Supports `{{page}}` and `{{total}}` placeholder substitution at render time.
  Includes a `HeaderFooter::page_number()` convenience constructor.

- **`FlowOptions::header` / `FlowOptions::footer`** (`flow` feature) — `Option<HeaderFooter>`
  fields on `FlowOptions` (both default to `None`).

- **`FlowOptions::auto_bookmarks`** (`flow` feature) — when `true` (default), every
  `push_heading` call automatically records a PDF bookmark pointing to the top of that heading.
  Set to `false` to suppress outline generation.

### Fixed

- **`build_outlines_from_bookmarks`** now **merges** new bookmarks into an existing `/Outlines`
  tree instead of overwriting it. Loading a PDF that already has bookmarks and calling
  `add_bookmark()` no longer silently discards the original outline entries.
- **`set_metadata()`** now returns `Error::InvalidInput` when called after `save()` / `save_to_bytes()`,
  matching the `finalized` guard on all other mutating methods.
- **`hf_measure` fallback** in `FlowDocument` now uses `text.chars().count()` instead of
  `text.len()` (byte length). This fixes right-aligned and centered header/footer text being
  mis-positioned when the font face is unavailable and the text contains CJK or other multi-byte
  characters.
- **`parse_bfrange_line`** now uses `checked_add` to guard against `u32` overflow in adversarially
  crafted ToUnicode CMap streams. Overflow silently broke Unicode extraction; now the range is
  truncated instead.

### Changed

- **`add_link_url`** doc comment adds an explicit security note: callers are responsible for
  ensuring `url` does not contain `javascript:`, `data:`, or other potentially unsafe URI schemes.

### Internal

- `pdf_text_string` helper: ASCII strings use literal encoding; non-ASCII strings use UTF-16BE
  with BOM for /Title and similar text-string fields.
- `build_link_annot_base` + `append_annotation_to_page` helpers handle direct/indirect /Annots
  arrays and missing /Annots entries on existing pages.
- `find_cross_op_matches` and `find_cross_op_matches_preserve` merged into a shared
  `find_cross_op_matches_inner` function, eliminating ~150 lines of duplicated logic.
  `CrossOpMatchPreserve` struct removed; `CrossOpMatch` now used by both code paths.
- All Clippy warnings resolved (`is_multiple_of`, `excessive_precision`, `needless_late_init`,
  `too_many_arguments`).

---

## [0.4.2] — 2026-05-23

### Fixed

- Corrected broken intra-doc link: `Error::InvalidInput` → `crate::Error::InvalidInput` in `flow/mod.rs`.

---

## [0.4.1] — 2026-05-23

### Added

- **`Document::extract_page_image`** (`image` feature) — extracts the embedded raster image from a
  single-image scanned PDF page. Returns a `PageImage` with `format` (`Jpeg` or `Png`) and `bytes` bytes.
  Useful for round-tripping scanned PDFs: load with `from_file`, call `extract_page_image`, process the
  raw image, then re-embed with `add_image`.

---

## [0.4.0] — 2026-05-23

### Added

- **`flow` feature** (`draw` implied) — `FlowDocument`, a push-style document builder with automatic pagination.
  Push block elements in order; page breaks are inserted automatically when content overflows a page.
  - `FlowDocument::new(font_bytes, options)` — create a document with an embedded font
  - `push_heading(text, level)` — heading at level 1–6; font size scaled by `FlowOptions::heading_size_scale`
  - `push_paragraph(text)` — body-text paragraph with automatic word wrapping (Latin word boundaries / CJK break-anywhere)
  - `push_key_value_table(rows)` — two-column key/value table with light-gray horizontal separator lines
  - `push_list(items, ordered)` — bulleted (`•`) or numbered list
  - `push_page_break()` — explicit page break
  - `render()` → `Vec<u8>` — finalize and return the PDF bytes
  - `FlowOptions` — `page_size`, `margins`, `body_font_size`, `heading_size_scale`, `line_height_factor`, `paragraph_spacing`, `table_key_ratio`, `max_pages`
  - `Margins` — `uniform(pt)` and `a4_standard()` (≈ 20 mm, 56.7 pt, on all sides)

- **`html` feature** (implies `flow`) — `render_html_to_pdf(html, options) -> Result<Vec<u8>>` converts an HTML string to PDF bytes.
  Backed by `FlowDocument`; HTML is parsed with `scraper` (html5ever-based).
  - Supported elements: `<h1>`–`<h6>`, `<p>`, `<table>/<tr>/<th>/<td>`, `<ul>/<ol>/<li>`, `<div>/<section>/<article>/<body>` (block containers)
  - Page breaks: `style="page-break-after: always"` or `class="page-break"`
  - Skipped entirely: `<head>`, `<script>`, `<style>`, `<meta>`, `<link>`, `<noscript>`
  - Deeply nested HTML (5 000+ div levels) handled without stack overflow (iterative DFS walker)
  - `HtmlRenderOptions` — `font_bytes` (required), `page_size`, `margins`, `body_font_size`, `line_height_factor`, `max_pages`
  - `HtmlRenderOptions::font_bytes` is required; returns `Error::InvalidInput` when empty

### Security

- **`max_pages` limit** (`flow` and `html` features) — `FlowOptions::max_pages` and `HtmlRenderOptions::max_pages` (both default 2000) cap the number of pages that may be generated. `ensure_space` returns `Error::InvalidInput` if the limit would be exceeded, preventing unbounded memory growth when rendering untrusted HTML.
- **Iterative HTML tree walker** — `walk_iterative` uses an explicit `Vec` stack instead of recursion, preventing stack overflows from deeply nested HTML (tested with 5 000 `<div>` levels).

---

## [0.3.0] — 2026-05-21

### Added

- **`PageHandle::add_text_with_rotation`** — overlays text at an arbitrary counter-clockwise rotation (degrees).
  Uses the PDF `Tm` (text matrix) operator: `cos(θ) sin(θ) -sin(θ) cos(θ) x y Tm`.
  Zero degrees falls back to the standard `Td` operator for backward compatibility.
  Accepts the same font/size/color/opacity parameters as `add_text_with_opacity`.

- **Simultaneous fill + stroke for shapes** (`draw` feature) — `add_ellipse` and `add_polygon` now accept
  a `stroke_width: f32` parameter (appended as the last argument). When both `filled = true` and
  `stroke_width > 0.0`, the PDF `B` (fill-then-stroke) operator is used. Setting `stroke_width = 0.0`
  preserves the previous behavior (`f` / `S` depending on `filled`).
  **Breaking change**: callers must append `0.0` (or a positive stroke width) to existing calls.

- **`PageHandle::add_path`** (`draw` feature) — unified path API that subsumes `add_polygon` and `add_polyline`.
  Parameters: `points`, `closed: bool`, `color`, `filled: bool`, `stroke_width: f32`, `opacity`.
  `closed = true` appends the PDF `h` (closepath) operator; `closed = false` leaves the path open.
  Supports the same fill/stroke/both modes as the updated `add_ellipse`/`add_polygon`.
  The existing `add_polygon` and `add_polyline` methods are unchanged (additive, not replaced).

- **Cross-operator text replace** — `replace_text` and `replace_text_preserve_font` now match
  `old_text` that is split across consecutive `Tj`/`TJ` operators within the same font context
  (same `Tf` operator, same `BT`/`ET` block). Previously only single-operator exact matches were supported.
  Matches that span a positional operator (`Td`, `Tm`, etc.) between the operators are intentionally
  skipped to avoid reordering text. `can_replace_text` likewise counts cross-operator matches.

- **`TextFragment::font_name`** — PDF resource name of the font at the extracted position (e.g. `"HR0"`, `"F1"`). Useful for identifying which font family a run belongs to, especially for CJK glyph diagnostics.
- **`TextFragment::color`** — RGB fill color `[f32; 3]` at the extracted position, tracking the most recent `rg` or `g` content-stream operator. Defaults to black `[0.0, 0.0, 0.0]`.
- **`TextFragment::invisible`** — `true` when the text render mode is 3 (OCR search layer, `Tr 3`). Lets callers distinguish invisible OCR text from visible content.
- **`TextFragment` is now `#[non_exhaustive]`** — future field additions will not require semver breaking changes.
- **`PageHandle::replace_text` now returns `Result<usize>`** (was `Result<()>`). The return value is the number of occurrences of `old_text` found on the page. A return value of `0` means no match was found and no operation is queued. The match count is computed eagerly at call time (read-only scan).
- **`PageHandle::replace_text_preserve_font` now returns `Result<usize>`** (was `Result<()>`). Glyph validation is now performed eagerly at call time — `Err(FontCharNotMapped)` is returned immediately if any character in `new_text` is absent from the existing font's ToUnicode mapping, enabling 1-pass fallback patterns without waiting until `save()`.
- **`PageHandle::can_replace_text(old_text, new_text) -> Result<usize>`** — pure read-only scan that returns the number of occurrences of `old_text` and validates that all characters in `new_text` are present in the existing font's subset. No document modification. Useful for preflight checks before deciding which replace method to call.
- **`PageHandle::add_ellipse(rect, color, opacity, filled)`** (`draw` feature) — draws an ellipse or circle approximated with 4 cubic Bézier curves (`c` operator). `filled = true` uses `rg`/`f`; `filled = false` uses `RG`/`S`.

### Changed

- **`replace_text_preserve_font` validation timing**: `FontCharNotMapped` is now returned at call time instead of `save()` time. This is a behavioral change for callers that previously relied on the error being deferred.

---

## [0.2.0] — 2026-05-16

### Added

- **`PageHandle::replace_text_preserve_font(old_text, new_text)`** — in-place text replacement that reuses the font already embedded in the PDF at the matched position. No `FontHandle` is required: harumi reads the font reference from the preceding `Tf` operator.
  If any character in `new_text` is absent from the font's ToUnicode mapping (e.g. the font was subsetted and the glyph was not included), `save()` returns `Error::FontCharNotMapped` so the caller can fall back to `replace_text` with an explicit font.
  Width compensation (`Td`) is applied automatically.

- **`PageHandle::replace_text(old_text, new_text, font)`** — true in-place text replacement in existing PDF content streams.
  Decodes existing `Tj` and `TJ` operators, locates the first occurrence where the decoded Unicode string matches `old_text`,
  and rewrites the stream with the new text encoded in `font` (a newly embedded font).
  Font-switching (`Tf`) is injected automatically; a `Td` operator is appended after each replacement to compensate for
  the width difference between the old and new glyphs, preventing subsequent text from drifting.
  For `TJ` arrays, the matching element is split out as a standalone `Tj` so the `Tf` can appear outside the array.
  Returns `Ok(())` without modifying the PDF if `old_text` is not found on the page.
  **Limitation**: `old_text` must match the complete decoded content of one `Tj` operator or one string element within a
  `TJ` array. Text that spans multiple operators is not matched.

- **`Document::extract_text_runs(page)`** — extracts positioned text runs from a page, returning `Vec<TextFragment>`.
  Each `TextFragment` carries `text` (Unicode string), `x`/`y` (PDF-point coordinates, bottom-left origin),
  `width` (estimated from advance widths), and `font_size`.
  Supports **Identity-H CID fonts** (Type0, as written by harumi) and **standard simple fonts**
  (Type1, MMType1, TrueType) with WinAnsiEncoding, MacRomanEncoding, StandardEncoding,
  or `/Encoding` dictionaries with `/Differences` arrays.
  Both `/ToUnicode` CMaps (`beginbfchar` and `beginbfrange`) and encoding-table fallback are handled.
  Literal PDF strings `(...)` as well as hex strings `<...>` are decoded in both `Tj` and `TJ` operators.
  Pending (not-yet-saved) operations are not included — call `save_to_bytes()` and reload first if needed.
  Returns `PageNotFound` for out-of-range page numbers.

- **`TextFragment`** — public struct returned by `extract_text_runs`: fields `text: String`, `x: f32`, `y: f32`, `width: f32`, `font_size: f32`.

- **`Document::new(size)`** — creates a blank single-page PDF from scratch (`size` is `(width, height)` in PDF points).
  Returns `InvalidInput` if size is zero, negative, or non-finite.
  Add more pages with `insert_blank_page`; add text or shapes with `page(1)?`.

- **`Document::extract_pages(page_numbers)`** — returns a new `Document` containing only the specified pages
  (1-indexed, caller-controlled order). Page content, fonts, and images are preserved;
  Outlines/Bookmarks, AcroForm, `/Names`, `/PageLabels`, `/OpenAction`, and `/StructTreeRoot` are stripped.
  Returns `InvalidInput` for empty or duplicate page numbers; `PageNotFound` for out-of-range numbers.
  The source document (`self`) is not modified.

- **`Document::merge_from(other)`** — appends all pages from `other` to the end of this document.
  All page content, fonts, and images from `other` are preserved.
  Outlines/Bookmarks, AcroForm, and `/Info` metadata are not carried over.
  `other` must have no unflushed pending operations (load with `from_file`/`from_bytes`
  or reload after `save_to_bytes()`).

- **Page manipulation API** — operate on the page tree without touching content streams
  - `Document::rotate_page(number, degrees)` — adds `degrees` (multiple of 90) to the page's `/Rotate` entry; accumulates on repeated calls; negative values rotate counter-clockwise
  - `Document::remove_page(number)` — removes a page and renumbers the rest; returns `PageNotFound` for invalid numbers, `InvalidInput` when removing the last page
  - `Document::insert_blank_page(after, (width, height))` — inserts a blank page at position `after` (0 = prepend, `page_count()` = append); handles nested `/Pages` trees by flattening
  - `Document::reorder_pages(new_order)` — reorders pages using 1-indexed old page numbers; validates length, range, and uniqueness
  - All four methods return `InvalidInput` if called after `save()`

- **`draw` feature** (zero extra dependencies)
  - `PageHandle::add_rect(rect, color, opacity)` — filled rectangle with per-channel RGB color and fill opacity
  - `PageHandle::add_line(from, to, color, line_width, opacity)` — stroked line segment
  - `ExtGStateRegistry` — deduplicates `/ExtGState` entries across draw ops on the same page
- **`image` feature** (adds `image` crate; enables `draw`)
  - `PageHandle::add_image(bytes, rect)` — embed JPEG or PNG at full opacity
  - `PageHandle::add_image_with_opacity(bytes, rect, opacity)` — embed with alpha
  - JPEG files are embedded without re-encoding (DCTDecode pass-through)
  - PNG and other formats are decoded to raw RGB and compressed with FlateDecode; alpha channel is composited against a white background
- `MediaBox` parent-chain traversal in `page.size()` (up to 32 hops, cycle-safe) — pages that inherit their MediaBox from a parent `/Pages` node are now handled correctly
- CFF2 variable font early detection: `save()` now returns a clear `FontParse` error instead of silently producing a broken PDF
- TTC collection magic-byte detection (`ttcf`) — `embed_font` now accepts `.ttc` files (index 0 is used; allsorts and ttf-parser handle TTC natively)

- **`Document::metadata()`** — reads the document's `/Info` dictionary, returning a `PdfMetadata` with `title`, `author`, `subject`, `keywords`, and `creator` fields (all `Option<String>`).
  Returns `PdfMetadata::default()` (all `None`) when no `/Info` dictionary is present.
  Handles UTF-16BE strings (BOM `\xFE\xFF`) as well as raw UTF-8/Latin-1 byte strings.

- **`Document::set_metadata(&PdfMetadata)`** — writes (or replaces) the `/Info` dictionary.
  Only `Some` fields are written to the dictionary; `None` fields are omitted.
  Can be called at any point before or after adding text/shapes — independent of font subsetting.

- **`PdfMetadata`** — public struct with `title`, `author`, `subject`, `keywords`, `creator` fields, all `Option<String>`. Derives `Debug`, `Clone`, `Default`, `PartialEq`.

### Fixed

- **`remove_page` correctness** — pending text/draw operations queued for a removed page
  are now discarded before `save()`, preventing a write to a deleted page object.
  The deleted page's dictionary object is also removed from the PDF object graph,
  reducing orphaned-object bloat. (Stream objects referenced by the page are not
  removed as they may be shared by other pages.)
- `build_widths_array`: replaced `unwrap()` with `unwrap_or(units_per_em)` — missing advance-width entries no longer panic
- `finalize()`: replaced `embedded.get().unwrap()` with `.ok_or(Error::InvalidFont(...))` — invalid font handles return an error instead of panicking
- `FontFile3` stream for CFF/OTF fonts now includes the `Length1` entry required by some validators

---

## [0.1.0] — 2026-04-xx

### Added

- `Document::from_file` / `from_bytes` — load existing PDFs
- `Document::save` / `save_to_bytes` — write without corrupting the original object graph
- `Document::embed_font(ttf_bytes)` — register a TrueType or OpenType font; subsetting is deferred to `save()` time
- `PageHandle::add_invisible_text` — OCR invisible text layer (render mode 3)
- `PageHandle::add_text` — visible text overlay with RGB color
- `PageHandle::add_invisible_text_runs` — batch API; one subset pass regardless of run count
- `page.size()` — query page dimensions from MediaBox (PDF points, width × height)
- Full CJK support: CID font object graph (`Type0 → CIDFontType2 → FontDescriptor → FontFile2`), ToUnicode CMap, GID remapping after allsorts subsetting
- `ocr` feature: `hocr_y_to_pdf`, `hocr_x_to_pdf`, `pixel_size_to_pt` coordinate helpers
- Verified end-to-end with `NotoSansJP-Regular.ttf` (Japanese), `NotoSansCJKsc-Regular.ttf` (Simplified Chinese), `NotoSansCJKkr-Regular.ttf` (Korean)
