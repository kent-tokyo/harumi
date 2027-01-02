# PDF ecosystem

Which library fits which job, and the rules harumi follows when it compares
itself with others. Measured results are in [BENCHMARKS.md](BENCHMARKS.md).

Rendering, extraction, new-document layout, PDF object editing and existing-PDF
write-back are different jobs and are not reduced to one ranking.

## Which library to use

harumi extracts positioned text from existing PDFs and writes translated,
replaced or OCR-searchable CJK text back, in pure Rust. No build depends on a
native PDF runtime.

| Primary job | Useful reference | harumi's side |
|---|---|---|
| Viewer display and raster rendering | `pdfium-render` | Optional pure Rust `render` feature; Pdfium and Poppler remain the compatibility reference |
| New reports and typesetting | `printpdf` / `genpdf` | Flow/HTML with tables, templates and pagination |
| Direct PDF object editing | `lopdf` | Built on lopdf, with object access (`as_lopdf_mut`), page, merge, annotation and save APIs |
| Bulk extraction (both also render) | `unpdf` / `pdf_oxide` | Position-aware extraction, search, JSON and Markdown |
| Low-level PDF writing | `pdf-writer` | CJK fonts, ToUnicode maps and existing-PDF editing |

## Comparison rules

Record these axes separately:

- **Preservation:** whether the original objects and page content survive
- **Extraction:** text, order, coordinates, CJK and table recovery
- **Write-back:** replacement count, glyph coverage, coordinates and diagnostics
- **Layout:** pagination, tables, fonts and templates
- **Rendering:** output against a pinned renderer
- **Dependencies:** native runtimes, external tools and WASM support
- **Throughput:** time and memory on the same input, host and repetitions

A fixed corpus is a contract signal, not a general accuracy or speed claim.
Raster differences are diagnostic, not pixel parity across renderers. When you
update a result, record the input, versions, host, build profile, repetitions,
renderer and whether memory was measured. The fixture and runner are the
primary source; prose must not claim more than they show.

## Runners and data

| Area | Runner and data |
|---|---|
| No C, C++ or assembly dependencies | [`check-pure-rust-deps.sh`](../scripts/check-pure-rust-deps.sh) |
| WASM dependencies | [`check-wasm-deps.sh`](../scripts/check-wasm-deps.sh) |
| PDF specification | [`pdf-spec-coverage.json`](fixtures/pdf-spec-coverage.json) |
| Bulk extraction contract | [`bulk-extraction.json`](fixtures/bulk-extraction.json) |
| Report generation contract | [`report-generation.json`](fixtures/report-generation.json) |
| Domain comparison contract | [`competitive-domains.json`](fixtures/competitive-domains.json) |
| Poppler rendering | [`check-poppler-render-fixture.sh`](../scripts/check-poppler-render-fixture.sh), [`render-compatibility.json`](fixtures/render-compatibility.json) |
| Pdfium probe | [`check-pdfium-render-fixture.sh`](../scripts/check-pdfium-render-fixture.sh), [`pdfium-render.json`](fixtures/pdfium-render.json) |
| Real-PDF rendering | [`check-real-pdf-render-compare.sh`](../scripts/check-real-pdf-render-compare.sh), [corpus](fixtures/real-pdf-render-corpus.json), [report](fixtures/real-pdf-render-compare.json) |
| 705-PDF extraction | [`check-extract-corpus.py`](../scripts/check-extract-corpus.py), [report](fixtures/extract-corpus.json), [comparison](fixtures/extract-corpus-compare.json) |
| 16-PDF extraction | [`check-real-pdf-extract-compare.sh`](../scripts/check-real-pdf-extract-compare.sh), [report](fixtures/real-pdf-extract-compare.json) |
| Markdown | [`check-markdown-bench.sh`](../scripts/check-markdown-bench.sh), [report](fixtures/markdown-bench.json) |
| Text search | [`check-text-search-compare.py`](../scripts/check-text-search-compare.py), [report](fixtures/text-search-compare.json) |
| Image extraction | [`check-image-extract-compare.py`](../scripts/check-image-extract-compare.py), [report](fixtures/image-extract-compare.json) |
| Form filling | [`check-form-fill-compare.py`](../scripts/check-form-fill-compare.py), [report](fixtures/form-fill-compare.json) |
| Redaction | [`check-redaction-compare.py`](../scripts/check-redaction-compare.py), [report](fixtures/redaction-compare.json) |
| Structure editing | [`check-structure-edit-compare.sh`](../scripts/check-structure-edit-compare.sh), [report](fixtures/structure-edit-compare.json) |
| Write-back round trip | [`check-real-pdf-roundtrip.sh`](../scripts/check-real-pdf-roundtrip.sh), [corpus](fixtures/real-pdf-corpus.json), [report](fixtures/real-pdf-roundtrip.json) |
| Flow benchmark | [`check-flow-benchmark.sh`](../scripts/check-flow-benchmark.sh), [report](fixtures/flow-benchmark.json) |

## Open boundaries

- The renderer reports unsupported features through `warnings` instead of
  failing. JPEG 2000 and JBIG2 need the `jpx` / `jbig2` features or a
  caller-supplied decoder. Use Pdfium or Poppler when exact output matters.
- Full Unicode line breaking, RTL, vertical writing and HTML/CSS compatibility
  remain incomplete.
- Complex SVG paths, fill rules, group compositing and text transforms need
  input-specific review.
- Peak memory on large documents and write-back quality on real CJK documents
  still need larger measurements.
