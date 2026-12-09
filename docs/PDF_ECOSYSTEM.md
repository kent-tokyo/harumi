# PDF ecosystem comparison contract

This document defines the comparison boundary for harumi. Rendering, extraction,
new-document layout, PDF object editing, and existing-PDF write-back are different
jobs and must not be reduced to one ranking.

## Current position

harumi **v1.28.1** extracts positioned text from existing PDFs and writes translated,
replaced, or OCR-searchable CJK text back using Pure Rust. The optional `render`
feature adds a Pure Rust page rasterizer (`Document::render_page`, tiles, shared
caches; WASM-ready). No build depends on a native PDF runtime.

| Primary job | Useful reference | harumi's boundary |
|---|---|---|
| Viewer display and raster rendering | `pdfium-render` | Built-in Pure Rust `render` feature for previews; Pdfium/Poppler remain the compatibility oracle |
| New reports and typesetting | `printpdf` / `genpdf` | Flow/HTML provide tables, templates, and pagination |
| Direct PDF object editing | `lopdf` | Higher-level page, text, annotation, and save/reload APIs |
| Bulk extraction (both also render pages) | `unpdf` / `pdf_oxide` | Position-aware extraction and JSON/Markdown handoff |
| Low-level PDF writing | `pdf-writer` | CJK fonts, ToUnicode maps, and existing-PDF editing |

## Comparison rules

Record these axes separately:

- **Preservation:** whether the original objects and page content survive
- **Extraction:** text, order, coordinates, CJK, and table recovery
- **Write-back:** replacement count, glyph coverage, coordinates, and diagnostics
- **Layout:** pagination, tables, fonts, and templates
- **Rendering:** output from a pinned renderer
- **Dependencies:** native runtimes, external tools, and WASM support
- **Throughput:** time and memory on the same input, host, and repetitions

A fixed corpus is a contract signal, not a general accuracy or speed claim. Raster
differences are diagnostic; they are not pixel-parity evidence across renderers.

## Verification assets

| Area | Contract |
|---|---|
| WASM dependencies | [`scripts/check-wasm-deps.sh`](../scripts/check-wasm-deps.sh) |
| PDF specification | [`docs/fixtures/pdf-spec-coverage.json`](fixtures/pdf-spec-coverage.json) |
| Bulk extraction | [`docs/fixtures/bulk-extraction.json`](fixtures/bulk-extraction.json) |
| Report generation | [`docs/fixtures/report-generation.json`](fixtures/report-generation.json) |
| Domain comparison | [`docs/fixtures/competitive-domains.json`](fixtures/competitive-domains.json) |
| Poppler rendering | [`scripts/check-poppler-render-fixture.sh`](../scripts/check-poppler-render-fixture.sh) |
| Pdfium probe | [`scripts/check-pdfium-render-fixture.sh`](../scripts/check-pdfium-render-fixture.sh), [`docs/fixtures/pdfium-render.json`](fixtures/pdfium-render.json) |
| Render comparison | [`scripts/compare-render-artifacts.py`](../scripts/compare-render-artifacts.py), [`docs/fixtures/render-compatibility.json`](fixtures/render-compatibility.json) |
| Real-PDF rendering vs Pdfium and Poppler | [`scripts/check-real-pdf-render-compare.sh`](../scripts/check-real-pdf-render-compare.sh), [`docs/fixtures/real-pdf-render-corpus.json`](fixtures/real-pdf-render-corpus.json), [`docs/fixtures/real-pdf-render-compare.json`](fixtures/real-pdf-render-compare.json) |
| Real-PDF round trip | [`scripts/check-real-pdf-roundtrip.sh`](../scripts/check-real-pdf-roundtrip.sh), [`docs/fixtures/real-pdf-corpus.json`](fixtures/real-pdf-corpus.json), [`docs/fixtures/real-pdf-roundtrip.json`](fixtures/real-pdf-roundtrip.json) |
| Same-corpus extraction | [`scripts/check-real-pdf-extract-compare.sh`](../scripts/check-real-pdf-extract-compare.sh), [`docs/fixtures/real-pdf-extract-compare.json`](fixtures/real-pdf-extract-compare.json) |
| Flow benchmark | [`scripts/check-flow-benchmark.sh`](../scripts/check-flow-benchmark.sh), [`docs/fixtures/flow-benchmark.json`](fixtures/flow-benchmark.json) |

When updating a result, record the input, version, host, build profile, repetitions,
renderer, and whether memory was measured. The fixture and runner are the primary
source; prose summaries should not introduce stronger claims.

## Implemented contract

- CJK TrueType/TTC embedding, ToUnicode maps, and subsetting
- Existing-PDF extraction, overlays, replacement, and page operations
- Flow/HTML paragraphs, tables, templates, footnotes, and page breaks
- Basic SVG shapes, curves, ellipses, transforms, colors, root styles, and nested primitive opacity
- Page-scoped extraction, JSON/Markdown handoff, and structure audits
- WASM dependency checks and post-save Poppler smoke tests
- Optional Pure Rust page rendering (text, images, paths, shadings) compared against Poppler on synthetic fixtures

## Real-PDF round trip

`scripts/check-real-pdf-roundtrip.sh` downloads a SHA-256-pinned public corpus
(16 files from the pdf.js test suite, 7 of them Japanese) or uses `CORPUS_DIR`,
then for up to 3 pages per file: extracts text runs, replaces up to 3 targets with
two strategies (existing font, embedded Noto Sans JP), saves, reloads, re-extracts
and renders before and after. It records match and extraction rates, missing
characters, untouched text that moved or disappeared, font/XObject/annotation
counts, render warnings, render time, and the share of changed pixels outside the
replaced lines.

Current run (23 pages):

| Metric | Existing font | Embedded font |
|---|---:|---:|
| Targets matched | 32/32 | 32/32 |
| New text re-extracted | 32/32 | 32/32 |
| Untouched fragments moved > 0.05 pt | 0/3,512 | 0/3,512 |
| Untouched fragments lost | 0 | 0 |
| Pages losing fonts/XObjects/annotations | 0 | 0 |

Extraction: 3 of 23 pages returned no text and 9 returned CJK text; all 7
Japanese files now extract Japanese. Render: 0 failures; 12 pages warned only about
non-embedded fonts drawn with a fallback.

Fixed after the first run:

- Japanese CID fonts without `/ToUnicode` (non-embedded MS-Gothic/Ryumin with
  `Identity-H/V`, `H/V`, `EUC-H`, `90ms-RKSJ-H`) extracted no Japanese text; they
  now decode through bundled Adobe-Japan1 tables (CJK pages with text: 1 → 9).
- Existing-font replacement reported a match inside a Form XObject but rewrote
  only the page stream (4/23 targets were not re-extracted).
- Extraction ignored the advance of glyphs without a Unicode mapping, so text
  after a custom-encoded space was placed too far left (5.24 pt on one line; the
  replacement itself was correct and matched Poppler).

- Replacement did not match text in non-embedded fonts with the mixed
  one/two-byte `EUC-H` / `90ms-RKSJ-H` CMaps (4 of 32 targets, including both in
  `issue13343.pdf`); it now splits, decodes and re-encodes those codes.

CI (`fixtures` job) re-runs this evaluation on every pull request and fails when
any count regresses against the committed report; each report records its
provenance (harumi version, git commit, build profile, host, toolchain).

This is a small diagnostic corpus, not a general accuracy claim.

## Same-corpus extraction comparison

`scripts/check-real-pdf-extract-compare.sh` extracts every page of the same 16
PDFs with harumi, `pdf_oxide` 0.3.78 and `unpdf` 0.55.1 (5 in-process runs each,
median), and compares each output with Poppler `pdftotext` 24.02 as a multiset
of non-whitespace characters. harumi's text comes from
`Document::extract_text_ordered`.

| Backend | Char recall | Char precision | Errors | Total median time |
|---|---:|---:|---:|---:|
| harumi | 0.612 | 0.953 | 0 | 108 ms |
| pdf_oxide 0.3.78 | 0.612 | 0.954 | 0 | 256 ms |
| unpdf 0.55.1 | 0.610 | 0.977 | 0 | 319 ms |

Reading the numbers:

- All three miss the same ~49k characters in `TAMReview.pdf`, which Poppler
  decodes from glyph names; recall is otherwise close to Poppler for all three.
- harumi matches the most reference characters (77,577, against 77,556 for
  pdf_oxide and 77,235 for unpdf) and is about 2.4x faster on this corpus. It
  extracts Latin ligatures as letters (`ﬁ` → `fi`), like Poppler and pdf_oxide.
- Poppler without `poppler-data` returns nothing for the six non-embedded Japanese
  files, so they are compared by the `preview` field in the report. harumi and
  pdf_oxide extract all six; unpdf misses `noembed-eucjp.pdf` and the Japanese
  in `noembed-jis7.pdf`.

### Reading order, word spaces and line breaks

[`docs/fixtures/real-pdf-extract-truth.json`](fixtures/real-pdf-extract-truth.json)
holds the expected text of 15 pages: Latin pages from Poppler, and the pages
Poppler cannot decode (non-embedded Japanese, vertical writing) checked by hand
against their content streams. Each backend's page text is scored, after
removing bidi controls and line-end hyphenation on both sides, for reading
order (`1 - edit distance / length` over non-whitespace characters), word
spacing (F1 over whitespace-separated words) and line breaks (F1 over lines).

| Backend | Order | Words F1 | Lines F1 |
|---|---:|---:|---:|
| harumi | 1.000 | 0.998 | 0.991 |
| pdf_oxide 0.3.78 | 0.792 | 0.718 | 0.693 |
| unpdf 0.55.1 | 0.749 | 0.674 | 0.468 |

The competitors lose most on pages they decode differently (Arabic logical
order, non-embedded Japanese, the vertical sample) rather than on Latin
layout: on the two long Latin pages (`tracemonkey.pdf`, `TAMReview.pdf`) the
three are within 0.02 on order and words, and harumi leads on lines. The Latin
truth comes from Poppler, so it favours Poppler-like line handling.

Fixed while adding these metrics: simple-font `/Widths` given as an indirect
object (and widths or `/W` entries written as reals) were ignored, so every
glyph advanced 1 em and text positions drifted (all of `tracemonkey.pdf`); and
glyph names now resolve through the full Adobe Glyph List (`asteriskmath`,
suffixed names such as `one.oldstyle`).

Same host, same inputs; a small corpus, so treat it as a diagnostic.

## Open boundaries

- The built-in renderer reports unsupported features through `warnings` instead of
  failing: JPEG 2000 and JBIG2 need a caller-supplied decoder (otherwise a gray
  placeholder), and annotation appearances and non-embedded CJK fonts are limited.
  Check `warnings`, and use Pdfium or Poppler when exact output matters.
- Full Unicode line breaking, RTL, vertical writing, and HTML/CSS compatibility
  remain incomplete.
- Complex SVG paths, fill rules, group compositing, and text transforms need input-specific review.
- Pixel-level rendering parity, a pinned Pdfium golden image, and same-corpus
  competitor measurements remain open.
- Peak RSS and real-document CJK write-back quality need larger measurements.

## Next evidence

1. Measure extraction time, p95, and peak RSS on 100, 300, and 1,000-page inputs.
2. Check text, coordinates, fonts, original objects, and render differences together
   on representative real PDFs.
3. Add fixed-image coverage for SVG subpaths and transforms.
4. Publish axis-level results for the same input across extractors, layout engines,
   and renderers.

Detailed history remains in `CHANGELOG.md`, tests, fixtures, and their reports.
