//! E2E smoke test: mojifolia JSON fixture → harumi invisible text → searchable PDF.
//!
//! Proves that:
//!   1. High-confidence lines end up in extract_text_runs output.
//!   2. Low-confidence lines (< 0.50) are NOT embedded.
//!   3. Page count and MediaBox are unchanged after write-back.

use harumi::Document;
use serde::Deserialize;

const FONT_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/NotoSansJP-Regular.ttf"
);
const PDF_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/examples/fixtures/scanned_sample.pdf"
);
const JSON_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/examples/fixtures/mojifolia_sample.json"
);

const MIN_CONFIDENCE: f32 = 0.50;

/// The parts of mojifolia's page JSON that are needed here.
#[derive(Deserialize)]
struct OcrPage {
    width: f32,
    height: f32,
    lines: Vec<Line>,
}

#[derive(Deserialize)]
struct Line {
    text: String,
    /// Corners in pixels, clockwise from the top left.
    quad: [Point; 4],
    score: Option<Score>,
}

#[derive(Deserialize)]
struct Point {
    x: f32,
    y: f32,
}

#[derive(Deserialize)]
struct Score {
    value: f32,
}

fn apply_ocr(
    doc: &mut Document,
    font: harumi::FontHandle,
    ocr: &OcrPage,
) -> Result<usize, harumi::Error> {
    let (page_w, page_h) = doc.page(1)?.size()?;
    let (scale_x, scale_y) = (page_w / ocr.width, page_h / ocr.height);

    let mut placed = 0;
    for line in &ocr.lines {
        let score = line.score.as_ref().map_or(1.0, |s| s.value);
        if line.text.trim().is_empty() || score < MIN_CONFIDENCE {
            continue;
        }
        let [top_left, _, _, bottom_left] = &line.quad;
        let position = [bottom_left.x * scale_x, page_h - bottom_left.y * scale_y];
        let font_size = ((bottom_left.y - top_left.y) * scale_y).max(4.0);
        doc.page(1)?
            .add_invisible_text(&line.text, font, position, font_size)?;
        placed += 1;
    }
    Ok(placed)
}

// ── Test ─────────────────────────────────────────────────────────────────────

#[test]
fn mojifolia_fixture_becomes_searchable_without_rasterizing() {
    // ── Setup ────────────────────────────────────────────────────────────────

    let font_bytes = std::fs::read(FONT_PATH).expect("NotoSansJP-Regular.ttf missing");
    let pdf_bytes = std::fs::read(PDF_PATH).expect("scanned_sample.pdf missing");
    let json_bytes = std::fs::read(JSON_PATH).expect("mojifolia_sample.json missing");

    let ocr: OcrPage =
        serde_json::from_slice(&json_bytes).expect("failed to parse mojifolia_sample.json");

    // ── Build searchable PDF ─────────────────────────────────────────────────

    let mut doc = Document::from_bytes(&pdf_bytes).expect("from_bytes");
    let page_count_before = doc.page_count();
    let page_size_before = doc.page(1).unwrap().size().unwrap();

    let font = doc.embed_font(&font_bytes).expect("embed_font");
    let placed = apply_ocr(&mut doc, font, &ocr).expect("apply_ocr");
    assert!(
        placed > 0,
        "no lines were placed — fixture or threshold issue"
    );

    let out = doc.save_to_bytes().expect("save_to_bytes");
    assert!(!out.is_empty());

    // ── Reload and verify ────────────────────────────────────────────────────

    let mut doc2 = Document::from_bytes(&out).expect("reload");

    // 3. Page count unchanged.
    assert_eq!(doc2.page_count(), page_count_before, "page count changed");

    // 4. MediaBox unchanged (within rounding).
    let page_size_after = doc2.page(1).unwrap().size().unwrap();
    assert!(
        (page_size_after.0 - page_size_before.0).abs() < 1.0
            && (page_size_after.1 - page_size_before.1).abs() < 1.0,
        "MediaBox changed: before={page_size_before:?} after={page_size_after:?}"
    );

    let runs = doc2.extract_text_runs(1).expect("extract_text_runs");
    let text: String = runs
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join("");

    // 1. High-confidence words are present.
    assert!(
        text.contains("請求書"),
        "missing 請求書  (conf 0.97) in: {text:?}"
    );
    assert!(
        text.contains("株式会社サンプル"),
        "missing 株式会社サンプル (conf 0.93) in: {text:?}"
    );
    assert!(
        text.contains("品名"),
        "missing 品名  (conf 0.88) in: {text:?}"
    );
    assert!(
        text.contains("金額"),
        "missing 金額  (conf 0.91) in: {text:?}"
    );

    // 2. Low-confidence word is absent.
    assert!(
        !text.contains("低品質"),
        "低品質のサンプル (conf 0.35) should NOT be embedded, found in: {text:?}"
    );
}
