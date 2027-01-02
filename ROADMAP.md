# harumi roadmap

Current release: **v1.39.1**. This file is the short public roadmap; release
history lives in [`CHANGELOG.md`](CHANGELOG.md), and implementation contracts
live in the tests and fixture documents.

## Current position

harumi focuses on position-aware CJK text extraction and write-back for existing
PDFs, plus Pure Rust/WASM document automation. It does not provide a general
PDF viewer or pixel-identical rendering.

## Next priorities

1. **Markdown tables** — `unpdf` leads on tables in opendataloader-bench; also
   narrow-column and rotated tables.
2. **Text decoding** — fonts without usable `/ToUnicode` still account for most
   missed search matches.
3. **CJK write-back evidence** — test varied real PDFs for glyph coverage,
   replacement counts, resource preservation, extraction and rendered output.
4. **Unicode layout** — extend line breaking, vertical writing and bidi support
   only with explicit fixtures and bounded claims.
5. **Renderer compatibility** — keep the pinned Pdfium/Poppler comparison on the
   705-file corpus free of regressions and close the remaining outlier pages.

## Evidence policy

Performance, extraction accuracy, visual fidelity, and library fit are reported
separately. A small fixed corpus is a correctness signal, not a general
accuracy claim. Results are in [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md), the
comparison rules in [`docs/PDF_ECOSYSTEM.md`](docs/PDF_ECOSYSTEM.md).

## Completed foundations

- CJK TrueType/TTC embedding, ToUnicode maps, and font subsetting
- Existing-PDF extraction, overlay, replacement, page operations, and repairs
- Flow/HTML pagination, tables, templates, footnotes, and layout diagnostics
- Bulk extraction, JSON/Markdown handoff, structure audits, and WASM checks
- Reading-order extraction (`extract_text_ordered`), per-glyph boxes, links,
  outlines, and lazy loading of large or remote files (`LazyDocument`)
- Text search with positions, image extraction, form filling, redaction and
  sanitizing
- Layout-preserving text replacement (`ReplaceOptions::fit_to_original_width`)
- Pure Rust page rendering (`render`, `render-full`) measured against Pdfium and
  Poppler on real PDFs
