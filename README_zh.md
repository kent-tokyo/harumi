# harumi

**用 Pure Rust 将带坐标的 CJK 文本写回现有 PDF。**

harumi 从现有 PDF 提取文本和坐标，再写回译文、替换文本或 OCR 搜索层。它会自动
处理 CJK 字体、ToUnicode CMap、字体子集和布局诊断。它不是 OCR 引擎，也不是 PDF 查看器。

当前版本为 **v1.38.0**。

[使用指南（PDF 转 Markdown、OCR 文本层、涂黑等）](https://kent-tokyo.github.io/harumi/)

[English](README.md) | [日本語](README_ja.md) | [한국어](README_kr.md)

## 适用场景

- 尽量保留原页面，同时翻译或替换 PDF 文本
- 嵌入中文、日文、韩文字体
- 为扫描 PDF 添加 OCR 搜索文本
- 在 WASM、Lambda、Tauri 中自动处理 PDF

屏幕渲染可使用 `pdfium-render`，新报告可使用 `printpdf`/`genpdf`，底层对象编辑可
使用 `lopdf`。各库的职责边界见 [PDF ecosystem contract](docs/PDF_ECOSYSTEM.md)。

## Pure Rust

Pure Rust 是 harumi 的核心理念。无论启用哪些 feature，harumi、harumi-ai 和 harumi-mcp
都不会编译 C、C++ 或汇编源码，也不会调用外部程序。PDF 解析、字体子集化、页面渲染、
JPEG / JPEG 2000 / JBIG2 解码、加密和数字签名全部由 Rust crate 完成。

- 构建只需要 Rust 工具链，不需要 C 编译器、CMake 或系统库。
- `harumi` 库也可以构建为 WASM。
- 如果依赖引入了原生代码，CI 会失败
  （[`check-pure-rust-deps.sh`](scripts/check-pure-rust-deps.sh)）。

只有仓库内的开发工具会使用原生程序，例如与 Pdfium 和 Poppler 对比的基准测试。

## 快速开始

```toml
[dependencies]
harumi = "1"
```

可使用 Noto Sans CJK 等字体，TrueType 版和 OpenType/CFF 版均支持子集化。

```rust
use harumi::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::from_file("input.pdf")?;
    let font = doc.embed_font(include_bytes!("NotoSansCJKsc-Regular.ttf"))?;
    doc.page(1)?.add_invisible_text(
        "可搜索的中文文本", font, [72.0, 700.0], 12.0,
    )?;
    doc.save("output.pdf")?;
    Ok(())
}
```

## 主要功能

| 用途 | API 或 feature |
|---|---|
| 提取文本和坐标 | `extract_text_runs`、`extract_text_chars`、`extract_text_chunks` |
| 搜索文本并定位 | `find_text`、`find_text_all` |
| 供 LLM / RAG 使用的 Markdown | `extract_as_markdown` |
| 阅读顺序与分栏 | `extract_text_ordered`、`detect_text_columns`、`extract_table_cells` |
| 替换现有文本 | `replace_text`、`replace_text_preserve_font`、`replace_text_resubset` |
| 保持版面的替换 | `ReplaceOptions::fit_to_original_width`（同一行后面的文本不移动） |
| OCR 搜索层 | `add_invisible_text`、`add_invisible_text_runs` |
| CJK 字体 | TrueType/TTC 嵌入、子集化、ToUnicode |
| 页面操作 | 合并、拆分、旋转、排序、书签、表单、元数据 |
| 填写表单（支持日文等） | `fill_form`、`fill_form_with_font` |
| 提取图像 | `extract_page_images`（`image` feature） |
| 删除内容与隐藏数据 | `redact_content`、`sanitize` |
| 图形与图像 | `draw`、`image` feature |
| 报告与 HTML | `flow`、`html` feature |
| 批量提取 | JSON/Markdown、按页警告 |
| 数字签名 | `digital-signature` feature |
| 页面光栅化 | `render` / `render-full` feature：`Document::render_page` |
| 大文件与远程文件 | `LazyDocument` 只读取需要的对象 |

详情请看[功能列表](docs/FEATURES.md)、[代码示例](docs/EXAMPLES.md)和
[API 概览](docs/API.md)。

## 翻译与扫描 PDF

[`harumi-ai`](harumi-ai/README.md) 可翻译数字 PDF 和 OCR JSON。它可以覆盖或替换翻译
区域，并报告溢出与重叠。它不保证像素级一致。

```toml
[dependencies]
harumi-ai = "0.12"
```

## MCP 服务器

[`harumi-mcp`](harumi-mcp/README.md) 向 MCP 客户端提供提取、替换、OCR 层、HTML、合并、
旋转和页面信息工具。

```bash
cargo install harumi-mcp
harumi-mcp
```

## 限制

- 完整 Unicode 换行、RTL、竖排和浏览器级 CSS 尚未完成或仅有限支持。
- 支持 TrueType 和 OpenType/CFF 字体子集化；不支持 CFF2（可变）字体。
- 可通过 `render` feature 将页面光栅化（纯 Rust，支持 WASM）。`render-full` 增加 JPEG 2000 / JBIG2 解码和标准 14 字体的替代字体。与 Pdfium/Poppler 的一致程度在 705 个真实 PDF 上测量（[报告](docs/fixtures/real-pdf-render-compare.json)）。需要完全一致的输出时请使用 Pdfium 或 Poppler。
- 复杂分栏、旋转、竖排或图像文字应在保存后检查。

## 基准测试

与其他 PDF 库的速度和准确度比较（包括 harumi 落后的项目）见
[docs/BENCHMARKS.md](docs/BENCHMARKS.md)（英文）。

## 文档与开发

- [文档索引](docs/README.md)
- [路线图](ROADMAP.md)
- [变更日志](CHANGELOG.md)

欢迎提交 Issue 和 PR。许可证为 [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)。
