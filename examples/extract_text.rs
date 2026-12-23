//! Prints the text of every page in reading order.
//!
//! Usage: `cargo run --example extract_text -- input.pdf`

fn main() -> harumi::Result<()> {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: extract_text <input.pdf>");
        std::process::exit(2);
    };
    let doc = harumi::Document::from_file(path)?;
    for page in 1..=doc.page_count() {
        println!("{}", doc.extract_text_ordered(page)?);
    }
    Ok(())
}
