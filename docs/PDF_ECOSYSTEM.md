# PDF ecosystem comparison contract

This document defines the comparison boundary for harumi. Rendering, extraction,
new-document layout, PDF object editing, and existing-PDF write-back are different
jobs and must not be reduced to one ranking.

## Current position

harumi **v1.35.0** extracts positioned text from existing PDFs and writes translated,
replaced, or OCR-searchable CJK text back using Pure Rust. The optional `render`
feature adds a Pure Rust page rasterizer (`Document::render_page`, tiles, shared
caches; WASM-ready). No build depends on a native PDF runtime.

| Primary job | Useful reference | harumi's boundary |
|---|---|---|
| Viewer display and raster rendering | `pdfium-render` | Built-in Pure Rust `render` feature for previews; Pdfium/Poppler remain the compatibility oracle |
| New reports and typesetting | `printpdf` / `genpdf` | Flow/HTML provide tables, templates, and pagination |
| Direct PDF object editing | `lopdf` | Built on lopdf with object-level access (`as_lopdf_mut`), plus page, merge, annotation/flatten, compact and incremental save APIs |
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
| Markdown extraction over 200 PDFs | [`scripts/check-markdown-bench.sh`](../scripts/check-markdown-bench.sh), [`docs/fixtures/markdown-bench.json`](fixtures/markdown-bench.json) |
| Extraction over 705 real PDFs | [`scripts/check-extract-corpus.py`](../scripts/check-extract-corpus.py), [`docs/fixtures/extract-corpus.json`](fixtures/extract-corpus.json) |
| Real-PDF round trip | [`scripts/check-real-pdf-roundtrip.sh`](../scripts/check-real-pdf-roundtrip.sh), [`docs/fixtures/real-pdf-corpus.json`](fixtures/real-pdf-corpus.json), [`docs/fixtures/real-pdf-roundtrip.json`](fixtures/real-pdf-roundtrip.json) |
| Same-corpus extraction | [`scripts/check-real-pdf-extract-compare.sh`](../scripts/check-real-pdf-extract-compare.sh), [`docs/fixtures/real-pdf-extract-compare.json`](fixtures/real-pdf-extract-compare.json) |
| Structure editing vs lopdf and pdf_oxide | [`scripts/check-structure-edit-compare.sh`](../scripts/check-structure-edit-compare.sh), [`docs/fixtures/structure-edit-compare.json`](fixtures/structure-edit-compare.json) |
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

## Markdown extraction

`scripts/check-markdown-bench.sh` converts the 200 PDFs of
[opendataloader-bench](https://github.com/opendataloader-project/opendataloader-bench)
(pinned commit; mostly one-page English documents) and scores each engine with
the benchmark's own evaluator ([report](fixtures/markdown-bench.json)). Higher
is better; 1.0 is exact.

| Engine | Overall | Reading order | Tables | Headings | 200 files |
|---|---:|---:|---:|---:|---:|
| unpdf 0.59.0 | 0.905 | 0.930 | 0.878 | 0.844 | 1.9 s |
| **harumi** | **0.900** | **0.931** | **0.818** | **0.845** | **0.8 s** |
| pdf_oxide 0.3.79 | 0.773 | 0.917 | 0.534 | 0.461 | 1.4 s |

unpdf is ahead, mostly on tables. harumi's heuristics were first tuned on every other
document, later on five in eight; on the 25 never looked at it scores 0.881
overall (tables 0.703), and on the 50 kept unseen until the latest round 0.889
overall (tables 0.732), so expect less on unseen layouts than the figures above
suggest. Times are one run on a
4-core Linux VM.

## Structure editing comparison

`scripts/check-structure-edit-compare.sh` applies the same page-level edits with
harumi, `lopdf` 0.48.0 and `pdf_oxide` 0.3.78, each through its public API, to
every PDF of a pinned corpus (`CORPUS=render`: the 705 pdf.js reference PDFs;
the 20 that Poppler itself cannot read cleanly, e.g. decompression bombs, are
skipped). Poppler 24.02 (`pdfinfo`, `pdftotext`) checks every output: no syntax
errors, the expected page count and page-1 rotation, every page carrying the same
text as its source page (word multiset for the rotated page), and for incremental
saves the original bytes kept as the prefix.

| Operation | harumi | lopdf 0.48 | pdf_oxide 0.3.78 |
|---|---:|---:|---:|
| Save unchanged | 678/685 | 678/685 | 675/685 |
| Delete first page (multi-page files) | 32/33 | 31/33 | 32/33 |
| Reverse page order | 678/685 | no API | 674/685 |
| Append the document to itself | 675/685 | no API | 665/685 |
| Rotate page 1 | 666/685 | 666/685 | 661/685 |
| Compact save | 681/685 | 681/685 | 675/685 |
| Incremental save (rotate page 1) | 660/685 | 660/685 | 0/685 |
| **All (no API counts as a failure)** | **4,070/4,143** | 2,716/4,143 | 3,382/4,143 |

Reading the numbers:

- harumi passes at least as many files as each other engine on every operation.
  The files it still fails are the same ones lopdf fails: 7 files whose
  rewritten output Poppler reports errors in or reads differently, rotated pages whose words `pdftotext` splits
  differently (13; pdf_oxide too), and 2 files whose page tree cannot be read.
- lopdf has no API to reorder pages or merge documents (its README shows
  user code for merging).
- pdf_oxide only writes incremental updates to a file opened from disk, and on
  613 files the incremental save did not keep the page rotation; 5 encrypted
  files need a password it does not try.
- Before this comparison, `merge_from` lost the resources (fonts, images) and
  `/MediaBox` that merged pages inherit from their page tree, and lopdf 0.46
  rejected object streams containing comments (2 files); both are fixed.

Compact save (`SaveOptions::compact()`: drop unreachable objects, compress
streams, object streams) and incremental save (`save_incremental`) are new in
harumi 1.30, as are object-level access (`as_lopdf_mut`), annotation listing,
removal and flattening, and `sign_document_incremental`.

## Redaction

One region covering the whole first page was redacted with harumi's
`redact_content` and pdf_oxide 0.3.79's `apply_redactions_destructive` on the
705 pdf.js PDFs (689 that both open unencrypted and harumi reads; 2026-12-23).
Success means the saved file yields no extractable text.

| Backend | Redacted | Refused | Text left behind |
|---|---:|---:|---:|
| harumi | 658 | 31 | 0 |
| pdf_oxide 0.3.79 | 315 | 374 | 0 |

The libraries make different choices: pdf_oxide blanks covered image pixels and
clips paths where it can; harumi removes a touched image whole and keeps paths
that only partly overlap. A text-only check says nothing about those.

## Same-corpus extraction comparison

`scripts/check-real-pdf-extract-compare.sh` extracts every page of the same 16
PDFs with harumi, `pdf_oxide` 0.3.79 and `unpdf` 0.59.0 (5 in-process runs each,
median), and compares each output with Poppler `pdftotext` 24.02 as a multiset
of non-whitespace characters. harumi's text comes from
`Document::extract_text_ordered`.

| Backend | Char recall | Char precision | Errors | Total median time |
|---|---:|---:|---:|---:|
| harumi | 0.612 | 0.953 | 0 | 91 ms |
| pdf_oxide 0.3.79 | 0.602 | 0.953 | 0 | 235 ms |
| unpdf 0.59.0 | 0.610 | 0.977 | 0 | 230 ms |

Reading the numbers:

- All three miss the same ~49k characters in `TAMReview.pdf`, which Poppler
  decodes from glyph names; recall is otherwise close to Poppler for all three.
- harumi matches the most reference characters and is about 2.5x faster on
  this corpus. It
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
| pdf_oxide 0.3.79 | 0.956 | 0.874 | 0.858 |
| unpdf 0.59.0 | 0.783 | 0.696 | 0.471 |

The competitors lose most on pages they decode differently (Arabic logical
order, non-embedded Japanese) rather than on Latin
layout: on the two long Latin pages (`tracemonkey.pdf`, `TAMReview.pdf`) the
three are within 0.02 on order and words, and harumi leads on lines. The Latin
truth comes from Poppler, so it favours Poppler-like line handling.

### 705 real PDFs

The same three libraries over the 705 pdf.js reference PDFs, scored per file as
the F1 of their words and Poppler's (NFKC), for the 182 files where Poppler
reads at least 5 words (2026-12-23, same host):

| Backend | Mean word F1 | Files that fail to open |
|---|---:|---:|
| harumi | 0.874 | 1 |
| pdf_oxide 0.3.79 | 0.870 | 14 |
| unpdf 0.59.0 | 0.811 | 8 |

harumi and pdf_oxide are effectively level on the mean; neither wins every file.
`scripts/check-extract-corpus.py` keeps harumi's scores from regressing and
runs before every release. Poppler is one reader's opinion, not ground truth.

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

## Form filling

`scripts/check-form-fill-compare.py` fills every writable field of the forms in
the real-PDF corpus and checks the output with pypdf (stored value) and Pdfium
(text on the flattened page). Measured 2026-12-25 on 624 fields, against
pdf_oxide 0.3.81:

| Engine | Stored | Shown | Japanese shown (533 text fields) |
|---|---|---|---|
| harumi 1.35.0 | 613 | 613 | 512 (with `fill_form_with_font`) |
| harumi 1.33.4 | 452 | 38 | 0 |
| pdf_oxide 0.3.81 | 470 | 468 | 0 (no font option) |

Out of scope: XFA forms, form JavaScript and FDF/XFDF.

## Image extraction

`scripts/check-image-extract-compare.py` compares the images extracted from the
real-PDF corpus with the ones Pdfium decodes (same page, size and nearly the
same pixels). Measured 2026-12-25 on 499 images, against pdf_oxide 0.3.81:

| Engine | Recovered | Time, whole corpus |
|---|---|---|
| harumi (this release) | 487 | 2.0 s |
| pdf_oxide 0.3.81 | 482 | 5.9 s |
| harumi 1.34.0 | 74 | 0.8 s |

Known gaps: two-dimensional Group 3 fax data (`/K` > 0), and Lab palettes,
which harumi converts differently from Pdfium.

## Text search

`scripts/check-text-search-compare.py` picks words, two-word phrases (also
across line breaks) and CJK character pairs from the page text of up to five
pages of each real-PDF corpus file, and takes Pdfium's own search as the
reference ([report](fixtures/text-search-compare.json)). A match counts when
its boxes cover Pdfium's. Measured 2026-12-25 on 4,337 matches, against
pdf_oxide 0.3.81:

| Engine | Found | Extra matches | Time, whole corpus |
|---|---:|---:|---:|
| harumi (this release) | 3,973 | 85 | 0.6 s |
| pdf_oxide 0.3.81 | 3,696 | 215 | 1.3 s |

Most of what harumi misses is text it cannot decode (embedded custom CMaps,
some fonts without `/ToUnicode`), Form XObjects drawn repeatedly (read once)
and files built to stress one rendering feature.
