//! OpenType/CFF fonts are subset and embedded as CID-keyed CFF.

#![cfg(all(feature = "html", feature = "render"))]

use harumi::{Document, HtmlRenderOptions, render_html_to_pdf};

/// A few glyphs of Noto Sans CJK JP (SIL OFL 1.1), CID-keyed with subroutines.
const CFF: &[u8] = include_bytes!("fixtures/cid-cff.otf");

/// The same face wrapped in a one-face collection.
fn collection() -> Vec<u8> {
    const HEADER: u32 = 16;
    let mut out = b"ttcf\x00\x01\x00\x00\x00\x00\x00\x01".to_vec();
    out.extend_from_slice(&HEADER.to_be_bytes());
    let mut face = CFF.to_vec();
    let tables = u16::from_be_bytes([face[4], face[5]]) as usize;
    for i in 0..tables {
        let at = 12 + i * 16 + 8;
        let offset = u32::from_be_bytes(face[at..at + 4].try_into().unwrap()) + HEADER;
        face[at..at + 4].copy_from_slice(&offset.to_be_bytes());
    }
    out.extend_from_slice(&face);
    out
}

fn check(font: Vec<u8>) {
    let options = HtmlRenderOptions {
        font_bytes: font,
        ..HtmlRenderOptions::default()
    };
    let bytes = render_html_to_pdf("<p>日本語 ABC xyz 019 あい</p>", options).unwrap();
    assert!(bytes.windows(13).any(|w| w == b"CIDFontType0C"));
    assert!(bytes.len() < CFF.len(), "the font was not subset");
    let doc = Document::from_bytes(&bytes).unwrap();
    let text: String = doc
        .extract_text_runs(1)
        .unwrap()
        .into_iter()
        .map(|run| run.text)
        .collect();
    assert_eq!(text.replace(' ', ""), "日本語ABCxyz019あい");
    let page = doc.render_page(1, &Default::default()).unwrap();
    assert!(page.warnings.is_empty(), "{:?}", page.warnings);
    let dark = page.data.chunks(4).filter(|p| p[0] < 128).count();
    assert!(dark > 100, "no glyphs were drawn ({dark} dark pixels)");
}

#[test]
fn otf_cff_font_is_subset_and_drawn() {
    check(CFF.to_vec());
}

#[test]
fn cff_collection_is_subset_and_drawn() {
    check(collection());
}

#[test]
fn damaged_cff_table_is_an_error_not_a_panic() {
    let tables = u16::from_be_bytes([CFF[4], CFF[5]]) as usize;
    let record = (0..tables)
        .map(|i| 12 + i * 16)
        .find(|&at| &CFF[at..at + 4] == b"CFF ")
        .unwrap();
    let start = u32::from_be_bytes(CFF[record + 8..record + 12].try_into().unwrap()) as usize;
    let len = u32::from_be_bytes(CFF[record + 12..record + 16].try_into().unwrap()) as usize;
    for step in 0..400 {
        let mut font = CFF.to_vec();
        let at = start + step * 37 % len;
        font[at] ^= 0xff;
        let options = HtmlRenderOptions {
            font_bytes: font,
            ..HtmlRenderOptions::default()
        };
        // Either result is fine; it only has to return.
        let _ = render_html_to_pdf("<p>日本語 ABC</p>", options);
    }
}
