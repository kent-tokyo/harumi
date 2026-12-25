//! Prints the text of every page of a PDF as one backend extracts it.
//!
//! usage: text <harumi|pdf_oxide|unpdf> <pdf>

type AnyError = Box<dyn std::error::Error + Send + Sync>;

fn extract(backend: &str, path: &str) -> Result<String, AnyError> {
    let mut text = String::new();
    match backend {
        "harumi" => {
            let doc = harumi::Document::from_file(path)?;
            for page in 1..=doc.page_count() {
                text.push_str(&doc.extract_text_ordered(page)?);
                text.push('\n');
            }
        }
        "pdf_oxide" => {
            let doc = pdf_oxide::PdfDocument::open(path)?;
            for page in 0..doc.page_count()? {
                text.push_str(&doc.extract_text(page)?);
                text.push('\n');
            }
        }
        "unpdf" => text = unpdf::Unpdf::new().sequential().parse(path)?.plain_text(),
        _ => return Err(format!("unknown backend {backend}").into()),
    }
    Ok(text)
}

fn main() -> Result<(), AnyError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [backend, path] = args.as_slice() else {
        return Err("usage: text <backend> <pdf>".into());
    };
    print!("{}", extract(backend, path)?);
    Ok(())
}
