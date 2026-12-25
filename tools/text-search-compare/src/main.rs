//! Runs the same text searches with each engine's public API.
//!
//! usage: harumi-text-search-compare <harumi|pdf_oxide> <pdf> <queries.json>
//!
//! `queries.json` is `[[page, "text"], ...]`, pages counted from 1; matching
//! ignores case. Prints `[[[[x0, y0, x1, y1], ...], ...], ...]`: for each
//! query its matches, for each match its boxes.
//! `scripts/check-text-search-compare.py` runs it once per file, so that a
//! crash costs one file only.

use std::{env, error::Error, fs};

type Boxes = Vec<[f32; 4]>;
type Outcome = Result<Vec<Vec<Boxes>>, Box<dyn Error + Send + Sync>>;

fn harumi(path: &str, queries: &[(u32, String)]) -> Outcome {
    let doc = harumi::Document::from_file(path)?;
    let options = harumi::SearchOptions::default();
    let mut out = Vec::new();
    let mut text = None;
    for (page, query) in queries {
        // Queries come grouped by page: read each page once.
        if text.as_ref().is_none_or(|&(p, _)| p != *page) {
            text = Some((*page, doc.text_page(*page).ok()));
        }
        let hits = match &text {
            Some((_, Some(text))) => text.find(query, &options),
            _ => Vec::new(),
        };
        out.push(
            hits.iter()
                .map(|hit| {
                    hit.rects
                        .iter()
                        .map(|&[x, y, w, h]| [x, y, x + w, y + h])
                        .collect()
                })
                .collect(),
        );
    }
    Ok(out)
}

fn pdf_oxide(path: &str, queries: &[(u32, String)]) -> Outcome {
    use pdf_oxide::search::{SearchOptions, TextSearcher};
    let doc = pdf_oxide::PdfDocument::open(path)?;
    let mut out = Vec::new();
    for (page, query) in queries {
        let page = *page as usize - 1;
        let options = SearchOptions::new()
            .with_case_insensitive(true)
            .with_literal(true)
            .with_page_range(page, page);
        let hits = TextSearcher::search(&doc, query, &options).unwrap_or_default();
        out.push(
            hits.iter()
                .map(|hit| {
                    let boxes = if hit.span_boxes.is_empty() {
                        std::slice::from_ref(&hit.bbox)
                    } else {
                        &hit.span_boxes
                    };
                    boxes
                        .iter()
                        .map(|r| [r.x, r.y, r.x + r.width, r.y + r.height])
                        .collect()
                })
                .collect(),
        );
    }
    Ok(out)
}

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [engine, pdf, queries] = args.as_slice() else {
        return Err("usage: <harumi|pdf_oxide> <pdf> <queries.json>".into());
    };
    let queries: Vec<(u32, String)> = serde_json::from_slice(&fs::read(queries)?)?;
    let hits = match engine.as_str() {
        "harumi" => harumi(pdf, &queries)?,
        "pdf_oxide" => pdf_oxide(pdf, &queries)?,
        _ => return Err("unknown engine".into()),
    };
    println!("{}", serde_json::to_string(&hits)?);
    Ok(())
}
