# Migrating from harumi 1.1.x to the current 1.x

harumi has stayed on 1.x since 1.0. For most code, upgrading from 1.1.x is
just a version bump. This guide lists every place where 1.1 code can stop
compiling or behave differently. The list was checked with
`cargo semver-checks --baseline-version 1.1.0` (with default features and with
all features) and with the changelog.

```toml
[dependencies]
harumi = { version = "1", features = ["draw"] }   # was "1.1.0"
```

## Who needs to change code

| You use | What to do |
|---|---|
| `Document`, `PageHandle`, `embed_font`, `add_text*`, `add_rect*`, `add_line`, `add_ellipse`, `add_polygon`, `add_path`, `save_to_bytes`, extraction, merge/split | Nothing. Bump the version. |
| `FlowOptions` / `HtmlRenderOptions` built with a full struct literal (`flow` / `html` features) | Add `..Default::default()` (see below). |
| `harumi::lopdf` types | Update for lopdf 0.40 → 0.48 (`Object::Real` holds an `f64` since 1.30). |
| `match` on `harumi::Error` that names hidden `_`-prefixed variants | Remove those arms. |
| The new `jpx`, `jbig2` or `render-full` features | Rust 1.92 or later. |

## Breaking changes

### `FlowOptions` and `HtmlRenderOptions` have new fields

These structs gained fields for layout control:

- `FlowOptions`: `baseline_offset`, `body_alignment`, `paragraph_min_lines`,
  `keep_headings_with_next`, `keep_figures_with_next`, `fallback_font_bytes`
- `HtmlRenderOptions`: the same fields plus `paragraph_spacing`

A struct literal that lists every field no longer compiles. Fill in the rest
from the defaults:

```rust
// 1.1
let opts = FlowOptions { page_size: (595.0, 842.0), body_font_size: 10.5, /* every field */ };

// current
let opts = FlowOptions {
    page_size: (595.0, 842.0),
    body_font_size: 10.5,
    ..Default::default()
};
```

Code that already starts from `FlowOptions::default()` or
`HtmlRenderOptions::default()` is unaffected. The new defaults are a
left-aligned body, no baseline offset, 6 pt paragraph spacing and
keep-with-next off. `paragraph_min_lines` defaults to 2 (widow and orphan
control), so a page break can fall one line earlier than in 1.1; set it to 1
for the old behaviour.

### `harumi::lopdf` is now lopdf 0.48

harumi re-exports `lopdf`. 1.1 used lopdf 0.40; harumi 1.30 uses 0.48 (1.2x to
1.29 used 0.46). If your code uses `harumi::lopdf::…` types directly, or
passes them to your own `lopdf` dependency, use lopdf 0.48 for both. Code that
only uses harumi's own API is unaffected.

In lopdf 0.48, `Object::Real` holds an `f64` (it was `f32`). Build reals with
`Object::from(value)` or `value.into()`, which accept both `f32` and `f64`,
and convert when matching: `Object::Real(r) => *r as f32`.

Since 1.30 the re-export is documented and `Document::as_lopdf` /
`as_lopdf_mut` / `into_lopdf` / `from_lopdf` give object-level access, so it
is part of harumi's public API; a future lopdf upgrade will be called out
here and in the changelog.

### Hidden `Error` placeholder variants were removed (1.23.9)

`Error` is `#[non_exhaustive]`. The `#[doc(hidden)]` variants `_ImageDecode`,
`_InvalidCertificate`, `_InvalidPrivateKey`, `_Pkcs12Parse` and
`_SignatureFailed` no longer exist. A `match` that names them must drop those
arms. A wildcard `_ => …` arm, which `#[non_exhaustive]` already requires,
covers the remaining feature-gated variants.

## Toolchain

- The MSRV is still Rust 1.88 (edition 2024), the same as 1.1.
- The optional `jpx`, `jbig2` and `render-full` features need Rust 1.92.

## WebAssembly (`wasm32-unknown-unknown`)

No extra setup is needed. Like 1.1, harumi enables getrandom's `wasm_js`
backend for `wasm32-unknown-unknown` itself, so you need no `RUSTFLAGS` or
`--cfg getrandom_backend`.

CI builds every release for `wasm32-unknown-unknown` with default features,
with `draw` alone (warnings are errors), with `draw,ocr,flow`, and with
`render`, and runs a Node.js smoke test. A feature that cannot run in the
browser is kept out of the WASM dependency graph by
`scripts/check-wasm-deps.sh`.

Fixes since 1.1 that matter in the browser:

- **CJK fonts embedded with `embed_font` are valid in strict viewers.** In
  1.1, the embedded TrueType subset could be unreadable (Poppler reported
  `Couldn't create a font`); it is also much smaller now. In a test with
  IPAGothic and a short Japanese text, the saved PDF went from 186 KB on 1.1.0
  to 8 KB.
- **Encryption no longer panics on wasm.** 1.1 built the trailer `/ID` from
  `SystemTime::now()` and `process::id()`, which panic on
  `wasm32-unknown-unknown`. It now uses `getrandom` (1.23.9).
- **Page rendering in WASM.** The optional `render` feature rasterises pages in
  pure Rust, which can replace a separate PDFium build for previews.

## Behaviour changes to be aware of

These changes do not break compilation but can change output:

- Text extraction is more accurate. Fragment order and spacing can differ
  from 1.1 on the same PDF.
- `replace_text_fragments` also edits text inside Form XObjects (1.5.17).
- `TextFragment` (`#[non_exhaustive]`) gained fields. Code that reads
  fields by name is unaffected.

See the [changelog](../CHANGELOG.md) for the full history.
