# harumi-ai

AI-powered PDF translation for digital and scanned PDFs, built on [harumi](https://crates.io/crates/harumi).
Pure Rust with every feature, including local OCR and TLS: no C, C++ or assembly
sources are compiled and no external program is called.

Current release: **v0.13.0**.

[![harumi-ai on crates.io](https://img.shields.io/crates/v/harumi-ai.svg)](https://crates.io/crates/harumi-ai)
[![docs.rs](https://docs.rs/harumi-ai/badge.svg)](https://docs.rs/harumi-ai)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue.svg)](../LICENSE-MIT)

## What it does

- **Digital PDFs** — extract positioned text, translate with any LLM, and write back into inferred regions (overlay or in-place replacement). Existing content is retained in overlay mode, but pixel-identical layout is not guaranteed.
- **Scanned PDFs** — recognize Japanese, Chinese and Korean pages locally with [mojifolia](https://github.com/kent-tokyo/mojifolia), or accept OCR JSON from mojifolia or any HierText-format tool; translate regions; mask original image text; overlay translated CJK/Unicode text without rasterizing the page.

## Quick start

```toml
[dependencies]
harumi-ai = "0.13"

# optional built-in providers
# harumi-ai = { version = "0.13", features = ["anthropic"] }
# harumi-ai = { version = "0.13", features = ["openai"] }

# optional local OCR for scanned PDFs (needs Rust 1.94)
# harumi-ai = { version = "0.13", features = ["ocr-backend"] }
```

```rust
use harumi_ai::{translate_pdf, TranslateOptions, providers::EchoTranslator};

#[tokio::main]
async fn main() {
    let font = std::fs::read("NotoSansCJKjp-Regular.ttf").unwrap();
    let pdf  = std::fs::read("source.pdf").unwrap();

    let opts   = TranslateOptions::new("en", EchoTranslator, font);
    let output = translate_pdf(&pdf, opts).await.unwrap();
    std::fs::write("translated.pdf", output.pdf_bytes).unwrap();
}
```

## Scanned PDF (local OCR)

With the `ocr-backend` feature, harumi-ai renders each page and recognizes it with
mojifolia. Nothing is sent over the network for this step. Download the model files
first, as described in the [mojifolia README](https://github.com/kent-tokyo/mojifolia#install).

```rust
use harumi_ai::{translate_pdf, InputTextSource, MojifoliaOcr, TranslateOptions};

let ocr = MojifoliaOcr::from_manifest("models/local-v6.toml")?.with_language("ja")?;
let mut opts = TranslateOptions::new("en", my_llm, font);
opts.input_source = InputTextSource::Ocr(ocr);
let output = translate_pdf(&scanned_pdf, opts).await?;
```

`MojifoliaOcr::recognize_pdf` returns the recognized lines and their positions without
translating. To add an invisible text layer and make a scan searchable:

```bash
cargo run --release -p harumi-ai --example ocr_searchable_pdf --features ocr-backend -- \
  scanned.pdf searchable.pdf models/local-v6.toml NotoSansJP-Regular.ttf ja
```

Printed text works best; see mojifolia's
[accuracy](https://github.com/kent-tokyo/mojifolia#accuracy) and
[known limits](https://github.com/kent-tokyo/mojifolia#known-limits). Translations of
vertical lines run down the column, turned by 90 degrees.

## Scanned PDF (OCR JSON input)

```rust
use harumi_ai::{translate_pdf, TranslateOptions, InputTextSource};

let ocr_json = std::fs::read("ocr.json").unwrap(); // mojifolia or HierText format
let mut opts = TranslateOptions::new("en", my_llm, font);
opts.input_source = InputTextSource::OcrJson(ocr_json);
let output = translate_pdf(&scanned_pdf, opts).await.unwrap();
```

OCR JSON can come from `mojifolia recognize page.png --format json`, or from any tool whose output is converted to the HierText format (text, bounding boxes and confidence).

## Built-in LLM providers

| Feature flag | Provider |
|---|---|
| `anthropic` | Claude (Anthropic API) |
| `openai` | OpenAI-compatible APIs |
| *(none)* | `EchoTranslator` (testing/dev) |

The providers encrypt their connections with
[rustls-rustcrypto](https://crates.io/crates/rustls-rustcrypto), so harumi-ai
builds without C or assembly. It is a pre-release that its authors advise
against using in production. To use another rustls `CryptoProvider`, install it
before creating the translator, for example with `rustls` and its `ring` feature:

```rust
rustls::crypto::ring::default_provider().install_default().unwrap();
```

Implement the `Translator` trait to use any other LLM.

### Plain machine-translation engines (DeepL, Google, Azure, …)

`Translator` receives the LLM JSON batch protocol. For an engine that only maps strings to
strings, implement `SegmentTranslator` and wrap it in `SegmentAdapter`:

```rust
use harumi_ai::providers::{SegmentAdapter, SegmentTranslator};

let opts = TranslateOptions::new("en", SegmentAdapter::new(MyMtEngine), font);
```

### Checking layout without an API key

```bash
cargo run -p harumi-ai --example translate_dict -- \
  input.pdf output.pdf NotoSansJP-Regular.ttf replacements.json overlay
```

`replacements.json` is `[{"old_text": "…", "new_text": "…"}]`; untranslated CJK strings are
replaced by a pseudo-translation of realistic English length to stress the layout.

## Quality gate

`TranslateOutput` includes per-page layout quality scores. `QualityResult::Pass` / `Warn` / `Fail` indicate whether the implemented geometry checks found overflow or collision issues. A pass is not a guarantee of visual identity; review complex, rotated, vertical, or image-backed pages.

## Getting CJK fonts

```bash
wget https://github.com/notofonts/cjk/releases/download/Sans-v2.004/NotoSansCJKjp-Regular.ttf
```

## License

MIT OR Apache-2.0
