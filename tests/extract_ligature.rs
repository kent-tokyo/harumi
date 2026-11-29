//! Latin ligature glyphs (U+FB01 and friends) extract as plain letters so the
//! text is searchable and replaceable as typed.

use harumi::Document;
use lopdf::{Dictionary, Object, Stream};

/// Simple font: code 2 maps to U+FB01 (fi), plus `l`, `e` and `A`.
fn pdf_with_content(content: &[u8]) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange <00> <FF> endcodespacerange\n\
        4 beginbfchar\n<02> <FB01>\n<6C> <006C>\n<65> <0065>\n<41> <0041>\nendbfchar\n\
        endcmap CMapName currentdict /CMap defineresource pop end end\n"
        .to_vec();
    let cmap_id = doc.add_object(Stream::new(Dictionary::new(), cmap));
    let mut widths = vec![Object::Integer(0); 256];
    widths[2] = Object::Integer(500);
    widths[65] = Object::Integer(600);
    widths[0x6C] = Object::Integer(300);
    widths[0x65] = Object::Integer(500);
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type1".to_vec()));
    font.set("BaseFont", Object::Name(b"TestLigature".to_vec()));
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
fn fi_ligature_extracts_as_two_letters() {
    let pdf = pdf_with_content(b"BT /F1 10 Tf 100 700 Td (\x02le) Tj ET");
    let doc = Document::from_bytes(&pdf).unwrap();
    assert_eq!(doc.extract_text(1).unwrap(), "file");
    let run = &doc.extract_text_runs(1).unwrap()[0];
    // Width still follows the drawn glyphs: 500 + 300 + 500 = 1.3 em.
    assert!((run.width - 13.0).abs() < 0.01, "width {}", run.width);
}

#[test]
fn ligature_text_matches_plain_letters_for_replacement() {
    let pdf = pdf_with_content(b"BT /F1 10 Tf 100 700 Td (A\x02le) Tj ET");
    let mut doc = Document::from_bytes(&pdf).unwrap();
    let n = doc
        .page(1)
        .unwrap()
        .replace_text_preserve_font("file", "le")
        .unwrap();
    assert_eq!(n, 1);
    let bytes = doc.save_to_bytes().unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(doc.extract_text(1).unwrap(), "Ale");
}
