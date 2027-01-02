# harumi

**Pure-Rust PDF library: text extraction and PDF-to-Markdown for LLM / RAG,
CJK (Japanese, Chinese, Korean) text writing, OCR search layers, text
replacement, redaction and form filling.** No C/C++ dependencies; builds for
WASM.

Current release: **v1.38.0**. See the
[documentation site](https://kent-tokyo.github.io/harumi/) for task-by-task
guides.

## What it does

| You want to | Use |
|---|---|
| Convert PDF to Markdown for LLM or RAG input | `extract_as_markdown`, `extract_all_as_markdown` |
| Extract text with positions, in reading order | `extract_text_runs`, `extract_text_chars`, `extract_text_ordered` |
| Find a phrase and get its boxes | `find_text`, `find_text_all` |
| Make a scanned PDF searchable (from your OCR output) | `add_invisible_text`, `add_invisible_text_runs` |
| Replace or translate text in an existing PDF | `replace_text`, `replace_text_preserve_font` |
| Embed and subset CJK TrueType, OpenType/CFF and TTC fonts | `embed_font` |
| Redact content and remove hidden data | `redact_content`, `sanitize` |
| Fill PDF forms, including Japanese values | `fill_form`, `fill_form_with_font` |
| Extract images, merge, split, rotate pages | `extract_page_images`, `merge_from`, `extract_pages`, `rotate_page` |
| Render pages to RGBA in pure Rust | `render_page` (`render` feature) |
| Turn HTML into PDF | `render_html_to_pdf` (`html` feature) |

harumi is not an OCR engine or a PDF viewer. Complex, rotated, vertical or
image-backed pages still need visual review.

### Choose harumi when

You already have a PDF and need to read, translate, replace, redact or add
searchable CJK text while preserving the existing page. harumi sits between
low-level object editing (`lopdf`) and new-document generators (`genpdf` /
`printpdf`).

For viewer-grade screen rendering, use `pdfium-render`. For bulk extraction,
also compare `unpdf` or `pdf_oxide`. Measured results, including where harumi
is behind, are in
[docs/BENCHMARKS.md](https://github.com/kent-tokyo/harumi/blob/main/docs/BENCHMARKS.md).

[![Crates.io](https://img.shields.io/crates/v/harumi.svg)](https://crates.io/crates/harumi)
[![docs.rs](https://docs.rs/harumi/badge.svg)](https://docs.rs/harumi)
[![Pure Rust](https://img.shields.io/badge/Pure%20Rust-no%20C%20or%20C%2B%2B-orange.svg)](https://github.com/kent-tokyo/harumi#pure-rust)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/kent-tokyo/harumi#license)

---

## Pure Rust

Pure Rust is the core idea of harumi. harumi, harumi-ai and harumi-mcp, with
any feature enabled, compile no C, C++ or assembly sources and call no external
program. Parsing, font subsetting, page rendering, JPEG / JPEG 2000 / JBIG2
decoding, encryption and digital signatures are all Rust crates.

- A Rust toolchain is enough to build: no C compiler, CMake or system library.
- The `harumi` library also builds for WASM.
- CI fails when a dependency brings in native code
  ([`check-pure-rust-deps.sh`](https://github.com/kent-tokyo/harumi/blob/main/scripts/check-pure-rust-deps.sh)).

## PDF to Markdown

```rust
use harumi::Document;

let doc = Document::from_file("report.pdf")?;
let markdown = doc.extract_all_as_markdown()?; // <!-- page: N --> markers
```

## Searchable CJK text layer

```rust
use harumi::Document;

let mut doc = Document::from_file("scanned.pdf")?;
let font = doc.embed_font(include_bytes!("NotoSansCJK-Regular.ttf"))?;

// Invisible layer for search/copy
doc.page(1)?
    .add_invisible_text("日本語テキスト", font, [72.0, 700.0], 12.0)?;

doc.save("searchable.pdf")?;
```

## Related crates

- [`harumi-ai`](https://crates.io/crates/harumi-ai): PDF translation with any LLM
- [`harumi-mcp`](https://crates.io/crates/harumi-mcp): MCP server, so AI agents
  can read and edit PDFs

## More Info

- **Guides** — [documentation site](https://kent-tokyo.github.io/harumi/)
- **API reference** — [docs.rs/harumi](https://docs.rs/harumi)
- **Benchmarks** — [comparison with other libraries](https://github.com/kent-tokyo/harumi/blob/main/docs/BENCHMARKS.md)
- **Live demo** — [Browser annotation editor](https://kent-tokyo.github.io/harumi/demo/) (WASM)
- **Source code** — [github.com/kent-tokyo/harumi](https://github.com/kent-tokyo/harumi)
- **License** — MIT OR Apache-2.0
