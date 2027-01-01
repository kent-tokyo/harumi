//! Add an invisible text layer to a scanned PDF from mojifolia's JSON output.
//!
//! ```bash
//! # page.png is the image of the scanned page
//! mojifolia recognize page.png --models models/local-v6.toml --lang ja --format json > ocr.json
//! cargo run --example mojifolia_to_searchable_pdf -- \
//!   scanned.pdf ocr.json NotoSansJP-Regular.ttf searchable.pdf
//! ```
//!
//! Try it with the bundled fixture:
//! ```bash
//! cargo run --example mojifolia_to_searchable_pdf -- \
//!   examples/fixtures/scanned_sample.pdf \
//!   examples/fixtures/mojifolia_sample.json \
//!   tests/fixtures/NotoSansJP-Regular.ttf \
//!   searchable.pdf
//! ```
//!
//! The page is not rasterized: the text is appended and the scan stays as it is.
//! To recognize a PDF in one step, see the `ocr_searchable_pdf` example of harumi-ai.

use harumi::Document;
use serde::Deserialize;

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

/// Lines with a lower score are skipped.
const MIN_SCORE: f32 = 0.50;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input_pdf, ocr_json, font_file, output_pdf] = args.as_slice() else {
        return Err("usage: <input.pdf> <ocr.json> <font> <output.pdf>".into());
    };

    let ocr: OcrPage = serde_json::from_slice(&std::fs::read(ocr_json)?)?;
    let mut doc = Document::from_file(input_pdf)?;
    let font = doc.embed_font(&std::fs::read(font_file)?)?;

    // Pixels have their origin at the top left, PDF points at the bottom left.
    let (page_width, page_height) = doc.page(1)?.size()?;
    let scale_x = page_width / ocr.width;
    let scale_y = page_height / ocr.height;

    let mut placed = 0;
    for line in &ocr.lines {
        let score = line.score.as_ref().map_or(1.0, |s| s.value);
        if line.text.trim().is_empty() || score < MIN_SCORE {
            continue;
        }
        let [top_left, _, _, bottom_left] = &line.quad;
        let position = [
            bottom_left.x * scale_x,
            page_height - bottom_left.y * scale_y,
        ];
        let font_size = ((bottom_left.y - top_left.y) * scale_y).max(4.0);
        doc.page(1)?
            .add_invisible_text(&line.text, font, position, font_size)?;
        placed += 1;
    }

    doc.save(output_pdf)?;
    println!("Saved {output_pdf}: {placed} of {} lines", ocr.lines.len());
    Ok(())
}
