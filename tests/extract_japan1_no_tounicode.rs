//! Adobe-Japan1 CID fonts without `/ToUnicode` (typically non-embedded
//! MS-Gothic or Ryumin) are decoded through the collection's CID table.

use harumi::Document;
use lopdf::{Dictionary, Object, Stream, StringFormat};

fn japan1_pdf(encoding: &str, content: &[u8]) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let mut info = Dictionary::new();
    info.set(
        "Registry",
        Object::String(b"Adobe".to_vec(), StringFormat::Literal),
    );
    info.set(
        "Ordering",
        Object::String(b"Japan1".to_vec(), StringFormat::Literal),
    );
    info.set("Supplement", Object::Integer(2));
    let mut cid_font = Dictionary::new();
    cid_font.set("Type", Object::Name(b"Font".to_vec()));
    cid_font.set("Subtype", Object::Name(b"CIDFontType0".to_vec()));
    cid_font.set("BaseFont", Object::Name(b"Ryumin-Light".to_vec()));
    cid_font.set("CIDSystemInfo", Object::Dictionary(info));
    cid_font.set("DW", Object::Integer(1000));
    let cid_font_id = doc.add_object(cid_font);
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type0".to_vec()));
    font.set("BaseFont", Object::Name(b"Ryumin-Light".to_vec()));
    font.set("Encoding", Object::Name(encoding.as_bytes().to_vec()));
    font.set(
        "DescendantFonts",
        Object::Array(vec![Object::Reference(cid_font_id)]),
    );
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

fn text(pdf: &[u8]) -> String {
    Document::from_bytes(pdf).unwrap().extract_text(1).unwrap()
}

#[test]
fn identity_h_uses_cid_table() {
    // CID 843 = あ, 1125 = 亜.
    let pdf = japan1_pdf("Identity-H", b"BT /F1 12 Tf 72 700 Td <0465034B> Tj ET");
    assert_eq!(text(&pdf).trim(), "亜あ");
}

#[test]
fn jis_h_cmap() {
    // JIS 0x3021 = 亜, 0x2422 = あ.
    let pdf = japan1_pdf("H", b"BT /F1 12 Tf 72 700 Td <30212422> Tj ET");
    assert_eq!(text(&pdf).trim(), "亜あ");
}

#[test]
fn shift_jis_rksj_cmap() {
    let pdf = japan1_pdf("90ms-RKSJ-H", b"BT /F1 12 Tf 72 700 Td <41889F82A0> Tj ET");
    assert_eq!(text(&pdf).trim(), "A亜あ");
}

#[test]
fn euc_cmap() {
    let pdf = japan1_pdf("EUC-H", b"BT /F1 12 Tf 72 700 Td <41B0A1A4A2> Tj ET");
    assert_eq!(text(&pdf).trim(), "A亜あ");
}

#[test]
fn mixed_codes_advance_per_code() {
    // Each code advances 1 em at 10 pt (DW 1000): "A" + 2 two-byte codes.
    let pdf = japan1_pdf(
        "90ms-RKSJ-H",
        b"BT /F1 10 Tf 100 700 Td <41889F82A0> Tj <41> Tj ET",
    );
    let runs = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let last = runs.iter().rfind(|f| f.text == "A").expect("trailing A");
    assert!((last.x - 130.0).abs() < 0.01, "x {}", last.x);
}

fn replace_preserve(pdf: &[u8], old: &str, new: &str) -> (usize, Vec<u8>) {
    let mut doc = Document::from_bytes(pdf).unwrap();
    let n = doc
        .page(1)
        .unwrap()
        .replace_text_preserve_font(old, new)
        .unwrap();
    (n, doc.save_to_bytes().unwrap())
}

#[test]
fn replace_in_rksj_font_keeps_mixed_codes() {
    // "A亜あ" in Shift_JIS: one-byte "A", then two-byte 亜 and あ.
    let pdf = japan1_pdf("90ms-RKSJ-H", b"BT /F1 12 Tf 72 700 Td <41889F82A0> Tj ET");
    let (n, out) = replace_preserve(&pdf, "亜あ", "あ亜A");
    assert_eq!(n, 1);
    assert_eq!(text(&out).trim(), "Aあ亜A");
}

#[test]
fn replace_in_euc_font_keeps_mixed_codes() {
    let pdf = japan1_pdf("EUC-H", b"BT /F1 12 Tf 72 700 Td <41B0A1A4A2> Tj ET");
    let (n, out) = replace_preserve(&pdf, "A亜", "あA");
    assert_eq!(n, 1);
    assert_eq!(text(&out).trim(), "あAあ");
}
