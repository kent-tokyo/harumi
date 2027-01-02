# harumi

**기존 PDF에 좌표 기반 CJK 텍스트를 다시 쓰는 Pure Rust PDF 라이브러리.**

harumi는 기존 PDF에서 텍스트와 좌표를 추출하고, 번역문·대체문·OCR 검색 레이어를
기존 문서에 기록합니다. CJK 글꼴, ToUnicode CMap, 서브셋, 레이아웃 진단을 자동으로
처리합니다. OCR 엔진이나 PDF 뷰어는 아닙니다.

현재 릴리스는 **v1.38.0**입니다.

[사용 가이드 (PDF→Markdown, OCR 레이어, 리댁션 등)](https://kent-tokyo.github.io/harumi/)

[English](README.md) | [日本語](README_ja.md) | [中文](README_zh.md)

## 적합한 작업

- 기존 페이지를 유지하면서 PDF 텍스트를 번역하거나 교체하기
- 중국어·일본어·한국어 글꼴을 임베드하기
- 스캔 PDF에 OCR 검색 텍스트를 추가하기
- WASM, Lambda, Tauri에서 PDF 자동화하기

화면 렌더링은 `pdfium-render`, 새 보고서는 `printpdf`/`genpdf`, 저수준 객체 편집은
`lopdf`가 적합합니다. 역할별 범위는 [PDF ecosystem contract](docs/PDF_ECOSYSTEM.md)를
참조하세요.

## Pure Rust

Pure Rust는 harumi의 핵심 개념입니다. harumi, harumi-ai, harumi-mcp는 어떤 feature를
켜도 C, C++, 어셈블리 소스를 컴파일하지 않으며 외부 프로그램도 호출하지 않습니다.
PDF 파싱, 글꼴 서브셋, 페이지 렌더링, JPEG / JPEG 2000 / JBIG2 디코딩, 암호화,
전자 서명은 모두 Rust 크레이트로 처리합니다.

- 빌드에는 Rust 툴체인만 있으면 됩니다. C 컴파일러, CMake, 시스템 라이브러리는 필요 없습니다.
- `harumi` 라이브러리는 WASM으로도 빌드할 수 있습니다.
- 네이티브 코드를 포함한 의존성이 들어오면 CI가 실패합니다
  ([`check-pure-rust-deps.sh`](scripts/check-pure-rust-deps.sh)).

네이티브 프로그램은 Pdfium, Poppler와 비교하는 벤치마크 같은 저장소 내 개발 도구에서만
사용합니다.

## 빠른 시작

```toml
[dependencies]
harumi = "1"
```

Noto Sans CJK 같은 글꼴을 사용하세요. TrueType과 OpenType/CFF 형식 모두 서브셋됩니다.

```rust
use harumi::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = Document::from_file("input.pdf")?;
    let font = doc.embed_font(include_bytes!("NotoSansCJKkr-Regular.ttf"))?;
    doc.page(1)?.add_invisible_text(
        "검색 가능한 한국어 텍스트", font, [72.0, 700.0], 12.0,
    )?;
    doc.save("output.pdf")?;
    Ok(())
}
```

## 주요 기능

| 작업 | API 또는 feature |
|---|---|
| 텍스트와 좌표 추출 | `extract_text_runs`, `extract_text_chars`, `extract_text_chunks` |
| 텍스트 검색과 위치 | `find_text`, `find_text_all` |
| LLM / RAG용 Markdown | `extract_as_markdown` |
| 읽기 순서와 다단 | `extract_text_ordered`, `detect_text_columns`, `extract_table_cells` |
| 기존 텍스트 교체 | `replace_text`, `replace_text_preserve_font`, `replace_text_resubset` |
| 레이아웃을 유지한 교체 | `ReplaceOptions::fit_to_original_width`(같은 줄의 뒤 텍스트는 움직이지 않음) |
| OCR 검색 레이어 | `add_invisible_text`, `add_invisible_text_runs` |
| CJK 글꼴 | TrueType/TTC 임베드, 서브셋, ToUnicode |
| 페이지 조작 | 병합, 분할, 회전, 순서 변경, 북마크, 폼, 메타데이터 |
| 폼 입력(일본어 등 지원) | `fill_form`, `fill_form_with_font` |
| 이미지 추출 | `extract_page_images`(`image` feature) |
| 내용과 숨은 데이터 삭제 | `redact_content`, `sanitize` |
| 도형·이미지 | `draw`, `image` feature |
| 보고서·HTML | `flow`, `html` feature |
| 일괄 추출 | JSON/Markdown, 페이지별 경고 |
| 전자 서명 | `digital-signature` feature |
| 페이지 래스터화 | `render` / `render-full` feature: `Document::render_page` |
| 대용량·원격 파일 | `LazyDocument`는 필요한 객체만 읽음 |

자세한 내용은 [기능 목록](docs/FEATURES.md), [예제](docs/EXAMPLES.md),
[API 개요](docs/API.md)를 참조하세요.

## 번역과 스캔 PDF

[`harumi-ai`](harumi-ai/README.md)는 디지털 PDF와 OCR JSON을 번역합니다. 번역 영역을
오버레이하거나 교체하고, 넘침과 겹침을 경고합니다. 픽셀 단위 일치는 보장하지 않습니다.

```toml
[dependencies]
harumi-ai = "0.12"
```

## MCP 서버

[`harumi-mcp`](harumi-mcp/README.md)는 MCP 클라이언트에 추출, 교체, OCR 레이어, HTML,
병합, 회전, 페이지 정보 도구를 제공합니다.

```bash
cargo install harumi-mcp
harumi-mcp
```

## 제한 사항

- 완전한 Unicode 줄바꿈, RTL, 세로쓰기, 브라우저 수준 CSS는 미완성 또는 제한적입니다.
- TrueType 및 OpenType/CFF 글꼴을 서브셋합니다. CFF2(가변) 글꼴은 지원하지 않습니다.
- `render` feature로 페이지를 래스터화할 수 있습니다(Pure Rust, WASM 지원). `render-full`은 JPEG 2000 / JBIG2 디코딩과 표준 14 글꼴 대체 글꼴을 추가합니다. Pdfium/Poppler와의 일치도는 실제 PDF 705개로 측정합니다([보고서](docs/fixtures/real-pdf-render-compare.json)). 완전히 같은 출력이 필요하면 Pdfium이나 Poppler를 사용하세요.
- 복잡한 다단, 회전, 세로쓰기, 이미지 기반 문서는 저장 후 확인하세요.

## 벤치마크

다른 PDF 라이브러리와 비교한 속도와 정확도는 harumi가 뒤지는 항목까지
[docs/BENCHMARKS.md](docs/BENCHMARKS.md)(영어)에 정리했습니다.

## 문서와 개발

- [문서 목록](docs/README.md)
- [로드맵](ROADMAP.md)
- [변경 내역](CHANGELOG.md)

Issue와 PR을 환영합니다. 라이선스는 [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)입니다.
