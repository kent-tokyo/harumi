#!/usr/bin/env python3
"""Builds the documentation site published to GitHub Pages.

    python3 scripts/build-site.py <output-dir>

Writes the English and Japanese guide pages, sitemap.xml and llms.txt. The WASM
demo is copied to <output-dir>/demo/ by .github/workflows/pages.yml.

Numbers quoted here come from docs/BENCHMARKS.md; update both together.
"""
import html
import json
import pathlib
import sys

BASE = "https://kent-tokyo.github.io/harumi/"
REPO = "https://github.com/kent-tokyo/harumi"
BENCH = REPO + "/blob/main/docs/BENCHMARKS.md"

UI = {
    "en": {
        "home": "Home", "guides": "Guides", "install": "Install", "example": "Example",
        "limits": "Limits", "measured": "Measured", "demo": "Browser demo",
        "api": "API reference", "bench": "Benchmarks", "other": "日本語",
    },
    "ja": {
        "home": "ホーム", "guides": "ガイド", "install": "インストール", "example": "コード例",
        "limits": "制限", "measured": "実測値", "demo": "ブラウザデモ",
        "api": "APIリファレンス", "bench": "ベンチマーク", "other": "English",
    },
}

CARGO = '[dependencies]\nharumi = "1"'

# Each page: slug, cargo snippet, code, and per-language text.
PAGES = [
    {
        "slug": "pdf-to-markdown",
        "cargo": CARGO,
        "code": '''use harumi::Document;

fn main() -> harumi::Result<()> {
    let doc = Document::from_file("report.pdf")?;
    // Every page, each starting with <!-- page: N -->
    let markdown = doc.extract_all_as_markdown()?;
    println!("{markdown}");
    Ok(())
}''',
        "en": {
            "title": "PDF to Markdown in Rust, for LLM and RAG pipelines",
            "answer": "harumi converts PDF pages to Markdown in pure Rust, with reading order, paragraphs, headings and tables. Use it to feed PDF documents to an LLM or a RAG index without a Python runtime or native PDF libraries.",
            "measured": "On the 200 PDFs of opendataloader-bench, harumi 1.36.3 scores 0.902 overall in 1.1 s. unpdf 0.64.1 scores 0.906 (ahead mostly on tables) and pdf_oxide 0.3.81 scores 0.773.",
            "limits": ["Complex or unruled tables can come out as plain text.", "It does not run OCR: a scanned page with no text layer yields no text."],
        },
        "ja": {
            "title": "RustでPDFをMarkdownに変換する（LLM・RAG向け）",
            "answer": "harumiは、PDFのページを読み順・段落・見出し・表つきのMarkdownに変換するPure Rustライブラリです。PythonやネイティブのPDFライブラリなしで、LLMやRAGにPDFを渡せます。",
            "measured": "opendataloader-benchの200件で、harumi 1.36.3の総合スコアは0.902（1.1秒）です。unpdf 0.64.1は0.906（主に表で上回る）、pdf_oxide 0.3.81は0.773です。",
            "limits": ["複雑な表や罫線のない表は、通常のテキストになることがあります。", "OCRは行いません。テキスト層のないスキャンページからは文字が取れません。"],
        },
    },
    {
        "slug": "searchable-pdf-ocr",
        "cargo": CARGO,
        "code": '''use harumi::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::from_file("scanned.pdf")?;
    let font = doc.embed_font(&std::fs::read("NotoSansJP-Regular.ttf")?)?;
    // Text and position come from your OCR engine (PDF points, origin bottom-left).
    doc.page(1)?.add_invisible_text("検索できる日本語", font, [72.0, 700.0], 12.0)?;
    doc.save("searchable.pdf")?;
    Ok(())
}''',
        "en": {
            "title": "Make a scanned PDF searchable with a Japanese, Chinese or Korean text layer",
            "answer": "harumi writes OCR results onto a scanned PDF as an invisible text layer, so the text can be searched, selected and copied. It embeds and subsets CJK TrueType and OpenType/CFF fonts and writes the ToUnicode maps for you.",
            "measured": "",
            "limits": ["harumi is not an OCR engine: get text and coordinates from Tesseract, PaddleOCR, ocrs-cjk or a cloud OCR.", "Use a TrueType or OpenType/CFF font (.ttf, .otf, .ttc). CFF2 variable fonts are not supported."],
        },
        "ja": {
            "title": "スキャンPDFに日本語の透明テキスト層を追加して検索できるようにする",
            "answer": "harumiは、OCRの結果をスキャンPDFに透明テキスト層として書き込み、検索・選択・コピーできるPDFにします。日本語・中国語・韓国語のTrueType・OpenType/CFFフォントの埋め込み、サブセット化、ToUnicodeの生成を自動で行います。",
            "measured": "",
            "limits": ["OCRエンジンではありません。文字と座標はTesseract、PaddleOCR、ocrs-cjk、クラウドOCRなどで用意してください。", "TrueTypeまたはOpenType/CFFのフォント（.ttf / .otf / .ttc）を使ってください。CFF2（バリアブル）フォントは非対応です。"],
        },
    },
    {
        "slug": "replace-translate-pdf-text",
        "cargo": CARGO,
        "code": '''use harumi::{Document, ReplaceOptions};

fn main() -> harumi::Result<()> {
    let mut doc = Document::from_file("form.pdf")?;
    let mut opts = ReplaceOptions::default();
    opts.fit_to_original_width = true; // later text on the line stays put
    let count = doc
        .page(1)?
        .replace_text_preserve_font_opts("Name", "Full legal name", opts)?;
    println!("replaced {count}");
    doc.save("edited.pdf")?;
    Ok(())
}''',
        "en": {
            "title": "Replace or translate text in an existing PDF with Rust",
            "answer": "harumi rewrites text inside an existing PDF, keeping the page's other content. It can reuse the original font or embed a new CJK font, and can fit a longer replacement into the original width so the rest of the line does not move. For LLM translation of whole documents, use the harumi-ai crate.",
            "measured": "Round trip on 23 pages of 16 PDFs: 31 of 31 targets replaced and re-extracted, and none of 3,523 untouched text fragments moved more than 0.05 pt.",
            "limits": ["Keeping the original font fails if it has no glyph for a new character.", "Pixel-identical layout is not guaranteed for complex, rotated, vertical or image-backed pages."],
        },
        "ja": {
            "title": "Rustで既存PDFの文字を置換・翻訳する",
            "answer": "harumiは、ページのほかの内容を保ったまま、既存PDFの文字を書き換えます。元のフォントの再利用も、日本語などのCJKフォントの埋め込みもできます。長くなった置換文を元の幅に収め、同じ行の後続文字を動かさないことも可能です。文書全体のLLM翻訳にはharumi-aiを使います。",
            "measured": "16件のPDFの23ページで置換して読み直すテストでは、対象31か所すべてが置換・再抽出でき、対象外の3,523個の文字列は0.05pt以上動きませんでした。",
            "limits": ["元のフォントに新しい文字の字形がない場合、フォント維持の置換は失敗します。", "複雑なレイアウト、回転、縦書き、画像上の文字では、見た目の完全な一致は保証しません。"],
        },
    },
    {
        "slug": "redact-pdf",
        "cargo": CARGO,
        "code": '''use harumi::Document;

fn main() -> harumi::Result<()> {
    let mut doc = Document::from_file("contract.pdf")?;
    // [x, y, width, height] in PDF points
    doc.page(1)?.redact_content(&[[72.0, 700.0, 200.0, 14.0]])?;
    doc.sanitize()?; // scripts, attachments, metadata, thumbnails
    doc.save("contract-redacted.pdf")?;
    Ok(())
}''',
        "en": {
            "title": "Redact a PDF in Rust: delete the content, not just cover it",
            "answer": "harumi's redact_content deletes glyphs, images, paths, annotations and form text inside the rectangles from the file, then paints them black. sanitize removes hidden data before you share the document. To find the rectangles from a phrase, use find_text.",
            "measured": "On the unencrypted files of a 705-PDF corpus, harumi 1.36.1 redacted 658 and left no text behind (38 refused). pdf_oxide 0.3.81 redacted 313 and left no text behind (383 refused).",
            "limits": ["Text inside tiling patterns is not removed.", "A page whose glyph positions cannot be computed is refused, not partly redacted.", "An image touched by a rectangle is removed whole."],
        },
        "ja": {
            "title": "RustでPDFを墨消しする（黒塗りではなく内容を削除）",
            "answer": "harumiのredact_contentは、矩形内の文字・画像・パス・注釈・フォームの文字をファイルから削除してから黒く塗ります。sanitizeは、共有前に隠れたデータを取り除きます。語句から矩形を求めるにはfind_textを使います。",
            "measured": "705件のうち暗号化されていないファイルで、harumi 1.36.1は658件を墨消しし、残った文字は0でした（38件は処理を拒否）。pdf_oxide 0.3.81は313件で残り0でした（383件は拒否）。",
            "limits": ["タイリングパターン内の文字は削除されません。", "文字位置を計算できないページは、一部だけ消すのではなく処理を拒否します。", "矩形がかかった画像は全体が削除されます。"],
        },
    },
    {
        "slug": "fill-pdf-form",
        "cargo": CARGO,
        "code": '''use harumi::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::from_file("form.pdf")?;
    let font = doc.embed_font(&std::fs::read("NotoSansJP-Regular.ttf")?)?;
    doc.fill_form_with_font(&[("Name", "山田 太郎")], font)?;
    doc.save("filled.pdf")?;
    Ok(())
}''',
        "en": {
            "title": "Fill PDF forms in Rust, including Japanese values",
            "answer": "harumi reads AcroForm fields, fills them and writes their appearances, so values show in viewers that do not regenerate them. fill_form_with_font embeds a font for Japanese, Chinese, Korean and other non-Latin values.",
            "measured": "In the form filling comparison, harumi 1.36.0 showed 613 of 624 values and pdf_oxide 0.3.81 showed 468.",
            "limits": ["XFA forms are not filled through their XML model."],
        },
        "ja": {
            "title": "RustでPDFフォームに日本語を入力する",
            "answer": "harumiはAcroFormのフィールドを読み取り、値を入力して見た目も書き込むため、見た目を再生成しないビューアでも値が表示されます。日本語などの値にはfill_form_with_fontでフォントを埋め込みます。",
            "measured": "フォーム入力の比較では、624個の値のうちharumi 1.36.0は613個、pdf_oxide 0.3.81は468個が表示されました。",
            "limits": ["XFAフォームはXMLモデル経由の入力には対応していません。"],
        },
    },
    {
        "slug": "wasm-pdf",
        "cargo": CARGO,
        "code": '''use harumi::Document;

// Bytes in, bytes out: works in the browser, edge workers and Lambda.
pub fn to_markdown(pdf: &[u8]) -> harumi::Result<String> {
    Document::from_bytes(pdf)?.extract_all_as_markdown()
}''',
        "en": {
            "title": "A Rust PDF library for WebAssembly, Tauri and serverless",
            "answer": "harumi is pure Rust with no C or C++ dependencies, so it compiles to wasm32-unknown-unknown. Extraction, editing and saving work on in-memory bytes in the browser, edge workers, Lambda and Tauri apps.",
            "measured": "",
            "limits": ["There is no published npm package: call harumi from your own Rust wrapper crate, as the demo does.", "The render-full feature needs Rust 1.92; the rest needs Rust 1.88."],
        },
        "ja": {
            "title": "WebAssembly・Tauri・サーバーレスで使えるRustのPDFライブラリ",
            "answer": "harumiはC/C++に依存しないPure Rust製で、wasm32-unknown-unknownにコンパイルできます。ブラウザ、エッジワーカー、Lambda、Tauriで、メモリ上のバイト列のまま抽出・編集・保存ができます。",
            "measured": "",
            "limits": ["npmパッケージは公開していません。デモと同じように、自分のRustラッパークレートから呼び出してください。", "render-fullはRust 1.92、それ以外はRust 1.88が必要です。"],
        },
    },
    {
        "slug": "pdf-mcp-server",
        "cargo": "cargo install harumi-mcp",
        "code": '''{
  "mcpServers": {
    "harumi": { "command": "harumi-mcp" }
  }
}''',
        "en": {
            "title": "PDF MCP server: let AI agents read and edit PDFs locally",
            "answer": "harumi-mcp is an MCP server that gives Claude Code, Cursor and other MCP clients PDF tools: convert to Markdown, extract positioned text, replace text, add an OCR layer, merge, rotate and turn HTML into PDF. It is a single Rust binary and processes files on your machine. To install it without Rust, download the .mcpb file from the harumi-mcp releases on GitHub and open it with Claude Desktop.",
            "measured": "",
            "limits": ["Paths are limited to the server's working directory.", "The server runs no OCR and no LLM."],
        },
        "ja": {
            "title": "PDF用MCPサーバー：AIエージェントがPDFをローカルで読み書き",
            "answer": "harumi-mcpは、Claude CodeやCursorなどのMCPクライアントにPDFツールを追加するMCPサーバーです。Markdown変換、座標つきの文字抽出、置換、OCR層の追加、結合、回転、HTMLからPDFの変換ができます。Rustの単一バイナリで、ファイルは手元で処理します。Rustなしで使う場合は、GitHubのharumi-mcpのリリースから.mcpbファイルを取得し、Claude Desktopで開きます。",
            "measured": "",
            "limits": ["扱えるパスはサーバーの作業ディレクトリ内に限られます。", "OCRもLLMも実行しません。"],
        },
    },
]

HOME = {
    "en": {
        "title": "harumi: pure-Rust PDF library for LLM/RAG extraction and CJK editing",
        "answer": "harumi is an open-source Rust PDF library (MIT OR Apache-2.0). It converts PDFs to Markdown, extracts text with positions, writes Japanese, Chinese and Korean text into existing PDFs, redacts content and fills forms, with no C or C++ dependencies.",
    },
    "ja": {
        "title": "harumi：LLM/RAG向け抽出と日本語編集ができるPure RustのPDFライブラリ",
        "answer": "harumiはオープンソースのRust製PDFライブラリです（MIT OR Apache-2.0）。PDFのMarkdown変換、座標つきの文字抽出、既存PDFへの日本語・中国語・韓国語の書き込み、墨消し、フォーム入力を、C/C++に依存せず実行できます。",
    },
}

STYLE = (
    "body{font-family:system-ui,sans-serif;max-width:46rem;margin:0 auto;"
    "padding:1.5rem 1rem;line-height:1.65;color:#1f2328}"
    "nav{font-size:.9rem;display:flex;gap:1rem;flex-wrap:wrap}"
    "pre{background:#f6f8fa;padding:1rem;overflow-x:auto;border-radius:6px}"
    "a{color:#0969da}"
)


def rel_url(lang, slug):
    prefix = "" if lang == "en" else lang + "/"
    return prefix + (slug + "/" if slug else "")


def render(lang, slug, title, description, body, ld):
    other = "ja" if lang == "en" else "en"
    ui = UI[lang]
    url = BASE + rel_url(lang, slug)
    ld = {"@context": "https://schema.org", "url": url, "inLanguage": lang, **ld}
    return f"""<!DOCTYPE html>
<html lang="{lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{html.escape(title)}</title>
<meta name="description" content="{html.escape(description)}">
<link rel="canonical" href="{url}">
<link rel="alternate" hreflang="en" href="{BASE + rel_url('en', slug)}">
<link rel="alternate" hreflang="ja" href="{BASE + rel_url('ja', slug)}">
<meta property="og:title" content="{html.escape(title)}">
<meta property="og:description" content="{html.escape(description)}">
<meta property="og:url" content="{url}">
<script type="application/ld+json">{json.dumps(ld, ensure_ascii=False)}</script>
<style>{STYLE}</style>
</head>
<body>
<nav><a href="{BASE + rel_url(lang, '')}">{ui['home']}</a><a href="{REPO}">GitHub</a><a href="https://crates.io/crates/harumi">crates.io</a><a href="https://docs.rs/harumi">{ui['api']}</a><a href="{BENCH}">{ui['bench']}</a><a href="{BASE}demo/">{ui['demo']}</a><a href="{BASE + rel_url(other, slug)}">{ui['other']}</a></nav>
<main>
<h1>{html.escape(title)}</h1>
{body}
</main>
</body>
</html>
"""


def page_body(lang, page):
    ui, text = UI[lang], page[lang]
    parts = [f"<p>{html.escape(text['answer'])}</p>",
             f"<h2>{ui['install']}</h2><pre><code>{html.escape(page['cargo'])}</code></pre>",
             f"<h2>{ui['example']}</h2><pre><code>{html.escape(page['code'])}</code></pre>"]
    if text["measured"]:
        parts.append(f"<h2>{ui['measured']}</h2><p>{html.escape(text['measured'])} "
                     f"<a href=\"{BENCH}\">{ui['bench']}</a></p>")
    if page["slug"] == "pdf-mcp-server":
        parts.append(f"<p><a href=\"{REPO}/releases?q=harumi-mcp\">harumi-mcp releases (.mcpb)</a></p>")
    items = "".join(f"<li>{html.escape(x)}</li>" for x in text["limits"])
    parts.append(f"<h2>{ui['limits']}</h2><ul>{items}</ul>")
    return "\n".join(parts)


def home_body(lang):
    ui = UI[lang]
    items = "".join(
        f"<li><a href=\"{BASE + rel_url(lang, p['slug'])}\">{html.escape(p[lang]['title'])}</a></li>"
        for p in PAGES)
    return "\n".join([
        f"<p>{html.escape(HOME[lang]['answer'])}</p>",
        f"<h2>{ui['guides']}</h2><ul>{items}</ul>",
        f"<h2>{ui['install']}</h2><pre><code>{html.escape(CARGO)}</code></pre>",
    ])


def llms_txt():
    lines = ["# harumi", "", "> " + HOME["en"]["answer"], "", "## Guides", ""]
    for p in PAGES:
        lines.append(f"- [{p['en']['title']}]({BASE + rel_url('en', p['slug'])}): {p['en']['answer']}")
    raw = "https://raw.githubusercontent.com/kent-tokyo/harumi/main/"
    lines += ["", "## Reference", "",
              f"- [README]({raw}README.md)",
              f"- [Features]({raw}docs/FEATURES.md)",
              f"- [Code examples]({raw}docs/EXAMPLES.md)",
              f"- [Benchmarks]({raw}docs/BENCHMARKS.md)",
              "- [API reference](https://docs.rs/harumi)", ""]
    return "\n".join(lines)


def main(out):
    urls = []
    for lang in ("en", "ja"):
        entries = [("", HOME[lang]["title"], HOME[lang]["answer"], home_body(lang), {
            "@type": "SoftwareSourceCode", "name": "harumi",
            "description": HOME[lang]["answer"], "codeRepository": REPO,
            "programmingLanguage": "Rust",
            "license": ["https://opensource.org/license/mit",
                        "https://www.apache.org/licenses/LICENSE-2.0"]})]
        entries += [(p["slug"], p[lang]["title"], p[lang]["answer"], page_body(lang, p), {
            "@type": "TechArticle", "headline": p[lang]["title"],
            "description": p[lang]["answer"]}) for p in PAGES]
        for slug, title, description, body, ld in entries:
            path = out / rel_url(lang, slug) / "index.html"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(render(lang, slug, title, description, body, ld), encoding="utf-8")
            urls.append(BASE + rel_url(lang, slug))
    urls.append(BASE + "demo/")
    locs = "".join(f"<url><loc>{u}</loc></url>\n" for u in urls)
    (out / "sitemap.xml").write_text(
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'
        f"{locs}</urlset>\n", encoding="utf-8")
    (out / "llms.txt").write_text(llms_txt(), encoding="utf-8")
    print(f"wrote {len(urls) - 1} pages to {out}")


if __name__ == "__main__":
    main(pathlib.Path(sys.argv[1]))
