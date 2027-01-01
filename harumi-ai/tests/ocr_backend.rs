//! Runs real recognition, so it needs mojifolia's model files:
//!
//! ```sh
//! MOJIFOLIA_MANIFEST=/path/to/models/local-v6.toml \
//!     cargo test --release -p harumi-ai --features ocr-backend --test ocr_backend -- --ignored
//! ```
#![cfg(feature = "ocr-backend")]

use harumi::{Document, RenderOptions};
use harumi_ai::{
    InputTextSource, MojifoliaOcr, TranslateOptions, providers::EchoTranslator, translate_pdf,
};

const FONT: &[u8] = include_bytes!("../../tests/fixtures/NotoSansJP-Regular.ttf");
const SIZE: (f32, f32) = (400.0, 300.0);

fn png(image: &harumi::RenderedPage) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&image.data).unwrap();
    writer.finish().unwrap();
    out
}

/// A one-page PDF that holds only an image of `text`, like a scan.
fn scan(text: &str, position: [f32; 2], angle: f32) -> Vec<u8> {
    let mut source = Document::new(SIZE).unwrap();
    let font = source.embed_font(FONT).unwrap();
    source
        .page(1)
        .unwrap()
        .add_text_with_rotation(text, font, position, 24.0, [0.0, 0.0, 0.0], 1.0, angle)
        .unwrap();
    let source = Document::from_bytes(&source.save_to_bytes().unwrap()).unwrap();
    let image = source
        .render_page(1, &RenderOptions::new().with_scale(3.0))
        .unwrap();

    let mut doc = Document::new(SIZE).unwrap();
    doc.page(1)
        .unwrap()
        .add_image(&png(&image), [0.0, 0.0, SIZE.0, SIZE.1])
        .unwrap();
    doc.save_to_bytes().unwrap()
}

fn ocr() -> MojifoliaOcr {
    let manifest = std::env::var("MOJIFOLIA_MANIFEST").expect("MOJIFOLIA_MANIFEST is not set");
    MojifoliaOcr::from_manifest(manifest)
        .unwrap()
        .with_language("ja")
        .unwrap()
}

#[test]
#[ignore = "needs mojifolia model files"]
fn recognizes_an_upright_scan() {
    let pages = ocr()
        .recognize_pdf(&scan("東京都の請求書", [60.0, 200.0], 0.0))
        .unwrap();
    let (1, [line]) = (pages[0].0, pages[0].1.as_slice()) else {
        panic!("unexpected result: {pages:?}");
    };
    assert_eq!(line.text, "東京都の請求書");
    let [x, y, w, h] = line.bbox;
    assert!(
        (x - 60.0).abs() < 8.0 && (w - 168.0).abs() < 16.0,
        "{line:?}"
    );
    assert!(y > 185.0 && y + h < 235.0, "{line:?}");
}

/// A page stored sideways and shown upright by `/Rotate 90`.
#[tokio::test]
#[ignore = "needs mojifolia model files"]
async fn translates_a_page_with_rotate() {
    let scan = scan("東京都の請求書", [200.0, 60.0], 90.0);
    let mut doc = Document::from_bytes(&scan).unwrap();
    doc.rotate_page(1, 90).unwrap();
    let pdf = doc.save_to_bytes().unwrap();

    let mut opts = TranslateOptions::new("ja", EchoTranslator, FONT.to_vec());
    opts.input_source = InputTextSource::Ocr(ocr());
    let output = translate_pdf(&pdf, opts).await.unwrap();
    assert!(output.quality.pages[0].issues.is_empty());

    // The new text reads upright when it is recognized again.
    let pages = ocr().recognize_pdf(&output.pdf_bytes).unwrap();
    assert_eq!(pages[0].1.len(), 1, "{pages:?}");
    assert_eq!(pages[0].1[0].text, "東京都の請求書");
    let [x, y, w, h] = pages[0].1[0].bbox;
    assert!(x > 165.0 && x + w < 215.0, "{pages:?}");
    assert!((y - 60.0).abs() < 12.0 && h > 140.0, "{pages:?}");
}
