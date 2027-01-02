# harumi-mcp

PDF MCP server: lets AI agents convert PDFs to Markdown, extract and replace
text, add CJK OCR layers, merge and rotate pages, and turn HTML into PDF. It is
[Pure Rust](https://github.com/kent-tokyo/harumi#pure-rust), compiles no C or C++ and processes files locally. Use it
from Claude Code, Cursor, Continue, or another MCP client.

MCP Registry name: `mcp-name: io.github.kent-tokyo/harumi-mcp`

## Install and run

**Without Rust:** download the `.mcpb` file for your system (macOS, Windows x64
or Linux x64) from the
[harumi-mcp releases](https://github.com/kent-tokyo/harumi/releases?q=harumi-mcp)
and open it with an app that installs MCP Bundles, such as Claude Desktop. Setup
asks for one working folder; the server reads and writes only inside it. The
binaries are not code-signed.

**With Rust:**

```bash
cargo install harumi-mcp
harumi-mcp
```

Or build from this repository:

```bash
cargo build -p harumi-mcp --release
./target/release/harumi-mcp
```

The server communicates over stdio. Configure the command in your MCP client:

```json
{
  "mcpServers": {
    "harumi": { "command": "harumi-mcp" }
  }
}
```

## Tools

All paths are relative to the server's working directory, which
`harumi-mcp --root <dir>` sets. Absolute paths, `..`
and symbolic links that lead outside it are rejected. Page numbers are 1-based.

| Tool | Purpose | Main inputs |
|---|---|---|
| `pdf_to_markdown` | Convert the whole PDF to Markdown | `pdf_path` |
| `pdf_extract_text` | Extract positioned text from one page | `pdf_path`, `page` |
| `pdf_extract_all_pages` | Extract positioned text from the whole PDF | `pdf_path` |
| `pdf_extract_text_structured` | Return grouped text and layout information | `pdf_path`, `page` |
| `pdf_replace_text` | Replace text in an existing PDF | `pdf_path`, `output_path`, `old_text`, `new_text` |
| `pdf_rotate_page` | Rotate one page | `pdf_path`, `output_path`, `page`, `degrees` |
| `pdf_add_invisible_text` | Add an OCR/search layer | `pdf_path`, `output_path`, `page`, `text`, `x`, `y`, `font_path` |
| `pdf_html_to_pdf` | Convert supported HTML to PDF | `html`, `output_path`, `font_path` |
| `pdf_merge` | Merge PDFs in order | `input_paths`, `output_path` |
| `pdf_page_info` | Read page count and dimensions | `pdf_path` |

The exact schema is defined by the server implementation and may evolve with the
crate. Prefer the MCP client's tool schema over copied examples in this document.

## Response and errors

Each `tools/call` returns a standard MCP result: one `text` content block holding
a JSON payload, with `isError` set on failure. Successful payloads contain
`success: true` and a `result` object. Failures contain `success: false`, an
error `code`, and an `error` message. Protocol-level problems (malformed JSON,
unknown method or tool) are returned as JSON-RPC error objects instead, and
notifications receive no response. Common tool error codes are:

`INVALID_PARAMS`, `FILE_READ_ERROR`, `INVALID_PDF`, `NO_PAGES`,
`PAGE_OUT_OF_BOUNDS`, and `EXTRACTION_ERROR`.

The server does not run OCR or an LLM. Supply OCR text and coordinates from an
external tool, or use `harumi-ai` for translation workflows.

## Client configuration

For Claude Code, add the server to the MCP configuration with `harumi-mcp` as the
command. Cursor and Continue use the same command in their MCP server settings.
```bash
claude mcp add harumi -- harumi-mcp
```

## Limitations

- Complex, rotated, vertical, or image-backed pages need visual review.
- `pdf_replace_text` depends on the source PDF's encodings and font coverage.
- HTML support is intentionally smaller than a browser's CSS implementation.
- Input and output paths must be accessible to the server process.

## Development

```bash
cargo test -p harumi-mcp
cargo clippy -p harumi-mcp -- -D warnings
```

The minimum supported Rust version is Rust 1.88. See the root
[`README.md`](../README.md), [`docs/API.md`](../docs/API.md), and
[`docs/EXAMPLES.md`](../docs/EXAMPLES.md) for library details.

## License

MIT OR Apache-2.0
