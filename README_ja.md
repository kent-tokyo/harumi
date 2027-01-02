# harumi

**既存PDFへ座標付きのCJKテキストを書き戻す、Pure RustのPDFライブラリ。**

harumiは既存PDFから文字と座標を抽出し、翻訳文・置換文・OCR検索レイヤーを
書き戻します。CJKフォント、ToUnicode CMap、サブセット化、レイアウト診断を
自動処理します。OCRエンジンやPDFビューアではありません。

現在のリリースは **v1.39.1** です。

[PDF→Markdown・日本語OCR層・墨消しなどのガイド](https://kent-tokyo.github.io/harumi/ja/)

[![crates.io](https://img.shields.io/crates/v/harumi.svg)](https://crates.io/crates/harumi)
[![docs.rs](https://docs.rs/harumi/badge.svg)](https://docs.rs/harumi)
[![Pure Rust](https://img.shields.io/badge/Pure%20Rust-no%20C%20or%20C%2B%2B-orange.svg)](#pure-rust)
[![ライセンス](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)

[English](README.md) | [한국어](README_kr.md) | [中文](README_zh.md)

## 向いている用途

- 既存PDFのページ内容を保ちながら本文を置換・翻訳する
- 日本語・中国語・韓国語のフォントを埋め込む
- スキャンPDFにOCR検索テキストを追加する
- WASM、Lambda、TauriでPDF自動処理を行う

画面表示には `pdfium-render`、新規帳票には `printpdf`/`genpdf`、低レベルの
オブジェクト編集には `lopdf` が適しています。役割の比較は
[PDF ecosystem contract](docs/PDF_ECOSYSTEM.md) を参照してください。

## Pure Rust

Pure Rust であることが harumi の中心となる考え方です。harumi・harumi-ai・harumi-mcp は、
どの feature を有効にしても C・C++・アセンブリのソースをコンパイルせず、外部プログラムも
呼び出しません。PDF の解析、フォントのサブセット化、ページ描画、JPEG / JPEG 2000 / JBIG2 の
デコード、暗号化、電子署名はすべて Rust のクレートで動きます。

- ビルドに必要なのは Rust だけです。C コンパイラ、CMake、システムライブラリは不要です。
- `harumi` ライブラリは WASM 向けにもビルドできます。
- ネイティブコードを含む依存が入ると CI が失敗します
  （[`check-pure-rust-deps.sh`](scripts/check-pure-rust-deps.sh)）。

ネイティブプログラムを使うのは、Pdfium や Poppler と比較するベンチマークなど、
リポジトリ内の開発用ツールだけです。

## クイックスタート

```toml
[dependencies]
harumi = "1"
```

日本語・中国語・韓国語には、Noto Sans CJKなどを使います。TrueType版と
OpenType/CFF版のどちらもサブセット化できます。

```rust
use harumi::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::from_file("input.pdf")?;
    let font = doc.embed_font(include_bytes!("NotoSansCJKjp-Regular.ttf"))?;
    doc.page(1)?.add_invisible_text(
        "検索可能な日本語テキスト", font, [72.0, 700.0], 12.0,
    )?;
    doc.save("output.pdf")?;
    Ok(())
}
```

## 主な機能

| 用途 | API・feature |
|---|---|
| 文字と座標の抽出 | `extract_text_runs`, `extract_text_chars`, `extract_text_chunks` |
| 文字列の検索と位置 | `find_text`, `find_text_all` |
| LLM / RAG 向け Markdown | `extract_as_markdown` |
| 読み順・段組み | `extract_text_ordered`, `detect_text_columns`, `extract_table_cells` |
| 既存文字の置換 | `replace_text`, `replace_text_preserve_font`, `replace_text_resubset` |
| レイアウトを保った置換 | `ReplaceOptions::fit_to_original_width`（同じ行の後続テキストは動かない） |
| OCR検索レイヤー | `add_invisible_text`, `add_invisible_text_runs` |
| CJKフォント | TrueType/TTC の埋め込み、サブセット化、ToUnicode |
| ページ操作 | 結合、分割、回転、並べ替え、しおり、フォーム、メタデータ |
| フォーム入力（日本語対応） | `fill_form`, `fill_form_with_font` |
| 画像の取り出し | `extract_page_images`（`image` feature） |
| 墨消し・隠れたデータの削除 | `redact_content`, `sanitize` |
| 図形・画像 | `draw`、`image` feature |
| 帳票・HTML | `flow`、`html` feature |
| 一括抽出 | JSON/Markdown、ページ単位の警告 |
| 電子署名 | `digital-signature` feature |
| ページのラスター化 | `render` / `render-full` feature: `Document::render_page` |
| 大きなファイル・リモートファイル | `LazyDocument` は必要なオブジェクトだけを読む |

詳細は[機能一覧](docs/FEATURES.md)、[コード例](docs/EXAMPLES.md)、
[API概要](docs/API.md)を参照してください。

## 翻訳・スキャンPDF

[`harumi-ai`](harumi-ai/README.md) はデジタルPDFとOCR JSONを翻訳するための
追加ライブラリです。翻訳後の領域をオーバーレイまたは置換し、はみ出しや衝突を
警告します。画素単位の一致は保証しません。

```toml
[dependencies]
harumi-ai = "0.13"
```

## MCPサーバー

[`harumi-mcp`](harumi-mcp/README.md) は抽出、置換、OCRレイヤー、HTML変換、結合、
回転、ページ情報をMCPクライアントへ提供します。

```bash
cargo install harumi-mcp
harumi-mcp
```

## 制約

- 完全なUnicode改行、RTL、縦書き、ブラウザ相当のCSSは未完了または限定対応です。
- TrueTypeとOpenType/CFFのフォントをサブセット化します。CFF2（バリアブル）フォントには対応していません。
- `render` feature でページをラスター化できます（Pure Rust・WASM 対応）。`render-full` は JPEG 2000 / JBIG2 のデコードと標準14フォントの代替フォントを追加します。Pdfium・Poppler との一致度は実PDF 705件で測定しています（[レポート](docs/fixtures/real-pdf-render-compare.json)）。完全に同一の出力が必要な場合は Pdfium や Poppler を使ってください。
- 複雑な段組み、回転、縦書き、画像上の文字は保存後に目視確認してください。

## ベンチマーク

他の PDF ライブラリと比べた速度と精度は、harumi が劣る項目も含めて
[docs/BENCHMARKS.md](docs/BENCHMARKS.md)（英語）にまとめています。

## ドキュメントと開発

- [ドキュメント一覧](docs/README.md)
- [ロードマップ](ROADMAP.md)
- [変更履歴](CHANGELOG.md)

IssueとPRを歓迎します。ライセンスは[MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)です。
