//! Redacts the whole first page of a PDF with one engine and saves the result.
//!
//! usage: harumi-redaction-compare <harumi|pdf_oxide> <in.pdf> <out.pdf>
//!
//! Exit code 0: saved. 2: the input could not be opened (or is encrypted).
//! 3: the engine refused to redact or to save.

use std::process::exit;

/// Larger than any page, so that page origin and rotation do not matter.
const RECT: [f32; 4] = [-20000.0, -20000.0, 40000.0, 40000.0];

fn harumi_redact(input: &str, output: &str) -> i32 {
    let Ok(mut doc) = harumi::Document::from_file(input) else {
        return 2;
    };
    if doc.is_encrypted() {
        return 2;
    }
    let redacted = doc
        .page(1)
        .and_then(|mut page| page.redact_content(&[RECT]));
    if redacted.is_err() || doc.save(output).is_err() {
        return 3;
    }
    0
}

fn oxide_redact(input: &str, output: &str) -> i32 {
    let Ok(mut editor) = pdf_oxide::editor::DocumentEditor::open(input) else {
        return 2;
    };
    let region = [RECT[0], RECT[1], RECT[0] + RECT[2], RECT[1] + RECT[3]];
    let redacted = editor
        .add_redaction(0, region, Some([0.0; 3]))
        .and_then(|()| {
            editor.apply_redactions_destructive(pdf_oxide::redaction::RedactionOptions::default())
        });
    if redacted.is_err() || editor.save(output).is_err() {
        return 3;
    }
    0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [engine, input, output] = args.as_slice() else {
        eprintln!("usage: harumi-redaction-compare <engine> <in.pdf> <out.pdf>");
        exit(64);
    };
    exit(match engine.as_str() {
        "harumi" => harumi_redact(input, output),
        "pdf_oxide" => oxide_redact(input, output),
        _ => 64,
    });
}
