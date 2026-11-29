//! Glyphs without a Unicode mapping are still drawn, so they must advance the
//! text cursor during extraction.

use harumi::Document;
use lopdf::{Dictionary, Object, Stream};

/// Simple font: codes 65 ('A') and 66 ('B') map via ToUnicode, code 2 does
/// not. Widths: A = B = 600, code 2 = 500 (1/1000 em).
fn pdf_with_content(content: &[u8]) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange <00> <FF> endcodespacerange\n\
        2 beginbfchar <41> <0041> <42> <0042> endbfchar\n\
        endcmap CMapName currentdict /CMap defineresource pop end end\n"
        .to_vec();
    let cmap_id = doc.add_object(Stream::new(Dictionary::new(), cmap));
    let mut widths = vec![Object::Integer(0); 256];
    widths[2] = Object::Integer(500);
    widths[65] = Object::Integer(600);
    widths[66] = Object::Integer(600);
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", Object::Name(b"TestUnmapped".to_vec()));
    font.set("FirstChar", Object::Integer(0));
    font.set("LastChar", Object::Integer(255));
    font.set("Widths", Object::Array(widths));
    font.set("ToUnicode", Object::Reference(cmap_id));
    let font_id = doc.add_object(font);
    let mut fonts = Dictionary::new();
    fonts.set("F1", Object::Reference(font_id));
    let mut resources = Dictionary::new();
    resources.set("Font", Object::Dictionary(fonts));
    let content_id = doc.add_object(Stream::new(Dictionary::new(), content.to_vec()));
    let pages_id = doc.new_object_id();
    let mut page = Dictionary::new();
    page.set("Type", Object::Name(b"Page".to_vec()));
    page.set("Parent", Object::Reference(pages_id));
    page.set(
        "MediaBox",
        Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]),
    );
    page.set("Resources", Object::Dictionary(resources));
    page.set("Contents", Object::Reference(content_id));
    let page_id = doc.add_object(page);
    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    pages.set("Count", Object::Integer(1));
    doc.objects.insert(pages_id, Object::Dictionary(pages));
    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    let catalog_id = doc.add_object(catalog);
    doc.trailer.set("Root", Object::Reference(catalog_id));
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn unmapped_glyph_inside_string_counts_toward_width() {
    let pdf = pdf_with_content(b"BT /F1 10 Tf 100 700 Td (A\x02B) Tj (A) Tj ET");
    let runs = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let first = runs.iter().find(|f| f.text == "AB").expect("AB fragment");
    // 600 + 500 + 600 = 1.7 em at 10 pt.
    assert!((first.width - 17.0).abs() < 0.01, "width {}", first.width);
    let second = runs.iter().rfind(|f| f.text == "A").expect("trailing A");
    assert!((second.x - 117.0).abs() < 0.01, "x {}", second.x);
}

#[test]
fn unmapped_only_strings_advance_the_cursor() {
    let pdf = pdf_with_content(b"BT /F1 10 Tf 100 700 Td [(A) (\x02) (B)] TJ (\x02) Tj (A) Tj ET");
    let runs = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let b = runs.iter().find(|f| f.text == "B").expect("B fragment");
    // A (6 pt) + unmapped (5 pt).
    assert!((b.x - 111.0).abs() < 0.01, "B x {}", b.x);
    let last = runs.iter().rfind(|f| f.text == "A").expect("trailing A");
    // B ends at 117, then an unmapped Tj (5 pt).
    assert!((last.x - 122.0).abs() < 0.01, "last A x {}", last.x);
}
