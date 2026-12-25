//! Extracts the images of every page with each engine's public API.
//!
//! usage: harumi-image-extract-compare <harumi|pdf_oxide> <pdf> <out-dir>
//!
//! Writes `<out-dir>/<page>-<index>.png` (or `.jpg`), pages counted from 1.
//! `scripts/check-image-extract-compare.py` runs it once per file, so that a
//! crash costs one file only.

use std::{env, error::Error, fs, path::Path};

type Outcome = Result<(), Box<dyn Error + Send + Sync>>;

fn harumi(path: &Path, out: &Path) -> Outcome {
    let doc = harumi::Document::from_file(path)?;
    for page in 1..=doc.page_count() {
        // Pages without images are an error in this API.
        let Ok(images) = doc.extract_page_images(page) else {
            continue;
        };
        for (i, image) in images.iter().enumerate() {
            let ext = match image.format {
                harumi::PageImageFormat::Jpeg => "jpg",
                _ => "png",
            };
            fs::write(out.join(format!("{page}-{i}.{ext}")), &image.bytes)?;
        }
    }
    Ok(())
}

fn pdf_oxide(path: &Path, out: &Path) -> Outcome {
    let doc = pdf_oxide::PdfDocument::open(path)?;
    for page in 0..doc.page_count()? {
        let Ok(images) = doc.extract_images(page) else {
            continue;
        };
        for (i, image) in images.iter().enumerate() {
            if let Ok(png) = image.to_png_bytes() {
                fs::write(out.join(format!("{}-{i}.png", page + 1)), png)?;
            }
        }
    }
    Ok(())
}

fn main() -> Outcome {
    let args: Vec<String> = env::args().skip(1).collect();
    let [engine, pdf, out] = args.as_slice() else {
        return Err("usage: <harumi|pdf_oxide> <pdf> <out-dir>".into());
    };
    fs::create_dir_all(out)?;
    match engine.as_str() {
        "harumi" => harumi(Path::new(pdf), Path::new(out)),
        "pdf_oxide" => pdf_oxide(Path::new(pdf), Path::new(out)),
        _ => Err("unknown engine".into()),
    }
}
