//! Generates examples/fixtures/scanned_sample.pdf — a minimal A4 PDF that
//! simulates a scanned page, for use with the mojifolia_to_searchable_pdf example.
//!
//! Usage:
//!   cargo run --example gen_scanned_fixture

use harumi::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all("examples/fixtures")?;

    let mut doc = Document::new((595.28, 841.89))?; // A4 in points (1 page)

    doc.save("examples/fixtures/scanned_sample.pdf")?;
    println!("Written: examples/fixtures/scanned_sample.pdf");
    Ok(())
}
