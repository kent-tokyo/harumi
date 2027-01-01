//! Recognize a scanned PDF with mojifolia and add an invisible text layer, so the
//! text can be searched and copied. The page images are not changed.
//!
//! ```sh
//! cargo run --release -p harumi-ai --example ocr_searchable_pdf --features ocr-backend -- \
//!     scanned.pdf searchable.pdf models/local-v6.toml NotoSansJP-Regular.ttf [ja]
//! ```
//!
//! See <https://github.com/kent-tokyo/mojifolia#install> for the model files.

use harumi::Document;
use harumi_ai::MojifoliaOcr;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, models, font, language @ ..] = args.as_slice() else {
        return Err(
            "usage: ocr_searchable_pdf <in.pdf> <out.pdf> <models.toml> <font> [language]".into(),
        );
    };
    let language = language.first().map_or("auto", String::as_str);

    let pdf = std::fs::read(input)?;
    let ocr = MojifoliaOcr::from_manifest(models)?.with_language(language)?;
    let pages = ocr.recognize_pdf(&pdf)?;

    let mut doc = Document::from_bytes(&pdf)?;
    let font = doc.embed_font(&std::fs::read(font)?)?;
    for (page, lines) in pages {
        println!("page {page}: {} lines", lines.len());
        for line in lines {
            let [x, y, width, height] = line.bbox;
            let count = line.text.chars().count() as f32;
            if count > 1.0 && height > width * 1.5 {
                // A vertical line: one character below the other.
                let step = height / count;
                for (i, c) in line.text.chars().enumerate() {
                    let top = y + height - i as f32 * step;
                    doc.page(page)?.add_invisible_text(
                        &c.to_string(),
                        font,
                        [x, top - step * 0.85],
                        step.min(width),
                    )?;
                }
                continue;
            }
            // Size the text to the line, so that selecting it highlights the scan.
            let natural = doc.measure_text(&line.text, font, 1.0)?;
            let size = (width / natural.max(0.01)).min(height).max(1.0);
            doc.page(page)?
                .add_invisible_text(&line.text, font, [x, y + size * 0.15], size)?;
        }
    }
    doc.save(output)?;
    Ok(())
}
