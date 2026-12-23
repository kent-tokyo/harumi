//! Writes each backend's Markdown for a directory of PDFs, in the layout
//! opendataloader-bench scores: `<out>/<backend>/markdown/<name>.md`, plus
//! `<out>/<backend>/summary.json` with the total conversion time.
//!
//! usage: markdown <pdf-dir> <out-dir> [backend...]

use std::{env, fs, path::Path, time::Instant};

type AnyError = Box<dyn std::error::Error + Send + Sync>;

fn to_markdown(backend: &str, path: &Path) -> Result<String, AnyError> {
    match backend {
        "harumi" => {
            let doc = harumi::Document::from_file(path)?;
            let pages: Result<Vec<_>, _> = (1..=doc.page_count())
                .map(|page| doc.extract_as_markdown(page))
                .collect();
            Ok(pages?.join("\n\n"))
        }
        "pdf_oxide" => {
            let doc = pdf_oxide::PdfDocument::open(path)?;
            let options = pdf_oxide::converters::ConversionOptions {
                extract_tables: true,
                include_images: false,
                ..Default::default()
            };
            Ok(doc.to_markdown_all(&options)?)
        }
        "unpdf" => Ok(unpdf::Unpdf::new().sequential().parse(path)?.to_markdown()?),
        _ => Err(format!("unknown backend {backend}").into()),
    }
}

fn main() -> Result<(), AnyError> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [pdf_dir, out_dir, backends @ ..] = args.as_slice() else {
        return Err("usage: markdown <pdf-dir> <out-dir> [backend...]".into());
    };
    let mut pdfs: Vec<_> = fs::read_dir(pdf_dir)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    pdfs.retain(|path| path.extension().is_some_and(|ext| ext == "pdf"));
    pdfs.sort();
    let all = ["harumi", "pdf_oxide", "unpdf"].map(String::from);
    for backend in if backends.is_empty() { &all[..] } else { backends } {
        let dir = Path::new(out_dir).join(backend);
        fs::create_dir_all(dir.join("markdown"))?;
        let (mut errors, mut seconds) = (0, 0.0);
        for pdf in &pdfs {
            let start = Instant::now();
            let result = std::panic::catch_unwind(|| to_markdown(backend, pdf))
                .unwrap_or_else(|_| Err("panicked".into()));
            seconds += start.elapsed().as_secs_f64();
            let text = result.unwrap_or_else(|error| {
                errors += 1;
                eprintln!("{backend}: {}: {error}", pdf.display());
                String::new()
            });
            let name = pdf.file_stem().unwrap().to_string_lossy();
            fs::write(dir.join("markdown").join(format!("{name}.md")), text)?;
        }
        let summary = serde_json::json!({
            "engine_name": backend, "document_count": pdfs.len(),
            "errors": errors, "total_elapsed": seconds,
        });
        fs::write(dir.join("summary.json"), summary.to_string())?;
        println!("{backend}: {} files, {errors} errors, {seconds:.3} s", pdfs.len());
    }
    Ok(())
}
