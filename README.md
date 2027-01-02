# harumi

**Pure-Rust PDF library: PDF to Markdown for LLM / RAG, CJK text write-back,
OCR search layers, redaction and form filling.**

harumi reads text and coordinates from an existing PDF, then writes translated,
replaced, or OCR-searchable Japanese, Chinese and Korean text back into the
document. It embeds CJK fonts, creates ToUnicode maps, and performs layout
checks without a C/C++ runtime. Guides: <https://kent-tokyo.github.io/harumi/>.

It is a write-back and document-automation library, not an OCR engine or a PDF
viewer. Complex, rotated, vertical, or image-backed pages still need visual review.

[![crates.io](https://img.shields.io/crates/v/harumi.svg)](https://crates.io/crates/harumi)
[![docs.rs](https://docs.rs/harumi/badge.svg)](https://docs.rs/harumi)
[![Codecov](https://codecov.io/gh/kent-tokyo/harumi/branch/main/graph/badge.svg)](https://codecov.io/gh/kent-tokyo/harumi)
[![Pure Rust](https://img.shields.io/badge/Pure%20Rust-no%20C%20or%20C%2B%2B-orange.svg)](#pure-rust)
[![License](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue.svg)](#license)

[日本語](README_ja.md) | [한국어](README_kr.md) | [中文](README_zh.md)

## Choose harumi when

- You need to edit an existing PDF while retaining its page content.
- CJK font embedding, text replacement, or OCR search layers are required.
- You need a Pure Rust library that can target WASM, Lambda, or Tauri.
- You need position-aware extraction before translation or replacement.

Use `pdfium-render` for viewer-grade rendering fidelity, `printpdf`/`genpdf` for a
new report model, `lopdf` for direct object surgery, and `unpdf`/`pdf_oxide` for
bulk extraction (both also render pages). harumi's optional `render` feature covers
Pure Rust previews. These are complementary roles. See the
[PDF ecosystem contract](docs/PDF_ECOSYSTEM.md) for the comparison boundary.

## Pure Rust

Pure Rust is the core idea of harumi. harumi, harumi-ai and harumi-mcp, with
any feature enabled, compile no C, C++ or assembly sources and call no external
program. Parsing, font subsetting, page rendering, JPEG / JPEG 2000 / JBIG2
decoding, encryption and digital signatures are all Rust crates.

- A Rust toolchain is enough to build: no C compiler, CMake or system library.
- The `harumi` library also builds for WASM.
- CI fails when a dependency brings in native code
  ([`check-pure-rust-deps.sh`](scripts/check-pure-rust-deps.sh)).

Only repository tools use native programs: the comparison benchmarks run Pdfium
and Poppler.

## Quick start

```toml
[dependencies]
harumi = "1"
```

Use a CJK font such as Noto Sans CJK. Both the TrueType (`.ttf`) and OpenType/CFF
(`.otf`, `.ttc`) builds are subset.

```rust
use harumi::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::from_file("input.pdf")?;
    let font = doc.embed_font(include_bytes!("NotoSansCJKjp-Regular.ttf"))?;

    doc.page(1)?.add_invisible_text(
        "検索可能な日本語テキスト",
        font,
        [72.0, 700.0],
        12.0,
    )?;

    doc.save("output.pdf")?;
    Ok(())
}
```

The same page API can add visible text, replace existing text, add annotations,
or manipulate pages. `save_to_bytes()` is available for in-memory workflows.

## Main capabilities

| Task | API or feature |
|---|---|
| Extract text and coordinates | `extract_text_runs`, `extract_text_chars`, `extract_text_chunks` |
| Find text and where it is | `find_text`, `find_text_all` |
| Markdown for LLM / RAG input | `extract_as_markdown` |
| Reading order and columns | `extract_text_ordered`, `detect_text_columns`, `extract_table_cells` |
| Replace existing text | `replace_text`, `replace_text_preserve_font`, `replace_text_resubset` |
| Keep the layout when replacing | `ReplaceOptions::fit_to_original_width`: later text on the line stays put |
| Add OCR/search text | `add_invisible_text`, `add_invisible_text_runs` |
| CJK fonts | TrueType/TTC embedding, subsetting, ToUnicode maps |
| Pages and structure | merge, split, rotate, reorder, bookmarks, forms, metadata |
| Fill forms (including Japanese) | `fill_form`, `fill_form_with_font` |
| Extract images | `extract_page_images` (`image` feature) |
| Remove content and hidden data | `redact_content`, `sanitize` |
| Shapes and images | `draw` and `image` features |
| New paginated documents | `flow` and `html` features |
| Bulk handoff | JSON/Markdown extraction and page-level warnings |
| Digital signatures | `digital-signature` feature |
| Page rasterization | `render` / `render-full` features: `Document::render_page` |
| Large or remote files | `LazyDocument` reads only the objects it needs |

See [FEATURES.md](docs/FEATURES.md) for the complete API list and
[EXAMPLES.md](docs/EXAMPLES.md) for focused code samples.

## Translation and scanned PDFs

[`harumi-ai`](harumi-ai/README.md) provides a translation layer for digital and
scanned PDFs. Scanned pages are recognized locally with
[mojifolia](https://github.com/kent-tokyo/mojifolia) (`ocr-backend` feature, models
downloaded separately) or read from OCR JSON. It can overlay translated regions or
replace text in place, then reports overflow and collision warnings. It does not
guarantee pixel-identical output.

```toml
[dependencies]
harumi-ai = "0.13"
```

## MCP server

[`harumi-mcp`](harumi-mcp/README.md) exposes extraction, replacement, OCR-layer,
HTML, merge, rotation, and page-info tools to MCP clients.

```bash
cargo install harumi-mcp
harumi-mcp
```

## Limits and support

- Full Unicode line breaking, RTL, vertical writing, and browser-level CSS are
  incomplete or best-effort.
- TrueType and OpenType/CFF fonts are subset; CFF2 (variable) fonts are not supported.
- The optional `render` feature rasterizes pages (Pure Rust, WASM-ready).
  `render-full` adds built-in JPEG 2000 / JBIG2 decoding and standard 14 font
  substitutes (the Foxit fonts Pdfium uses, BSD-3-Clause, see
  `fonts/standard/LICENSE`). Its agreement with Pdfium and Poppler is measured
  on 705 real PDFs by `scripts/check-real-pdf-render-compare.sh`
  ([report](docs/fixtures/real-pdf-render-compare.json)).
- Always inspect complex edited output with a renderer.

## Benchmarks

Speed and accuracy next to other PDF libraries, including where harumi is behind,
are in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

Current releases: **harumi v1.39.0**, **harumi-ai v0.13.0**.
See [ROADMAP.md](ROADMAP.md), [CHANGELOG.md](CHANGELOG.md), and the
[documentation index](docs/README.md) for priorities and history.

## Contributing

Issues and pull requests are welcome at
[github.com/kent-tokyo/harumi](https://github.com/kent-tokyo/harumi).

## License

[MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)
