//! Non-embedded standard 14 fonts without `/Widths` advance by Adobe's AFM
//! metrics (issue #166).

use harumi::Document;
use lopdf::{Dictionary, Object, Stream, dictionary};

fn pdf(font: Dictionary, content: &[u8]) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let font_id = doc.add_object(font);
    let content_id = doc.add_object(Stream::new(Dictionary::new(), content.to_vec()));
    let pages_id = doc.new_object_id();
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => Object::Reference(pages_id),
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => Object::Reference(font_id) } },
        "Contents" => Object::Reference(content_id),
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page_id)],
            "Count" => 1,
        }),
    );
    let catalog_id =
        doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => Object::Reference(pages_id) });
    doc.trailer.set("Root", Object::Reference(catalog_id));
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn advances(font: Dictionary, text: &[u8]) -> Vec<f32> {
    let mut content = b"BT /F1 10 Tf 100 700 Td (".to_vec();
    content.extend_from_slice(text);
    content.extend_from_slice(b") Tj ET");
    let chars = Document::from_bytes(&pdf(font, &content))
        .unwrap()
        .extract_text_chars(1)
        .unwrap();
    // Origins must follow the advances.
    for pair in chars.windows(2) {
        let expected = pair[0].origin[0] + pair[0].advance;
        assert!((pair[1].origin[0] - expected).abs() < 0.01, "{chars:?}");
    }
    // Round to 1/100 pt so the expectations read as AFM widths / 100.
    chars
        .iter()
        .map(|c| (c.advance * 100.0).round() / 100.0)
        .collect()
}

fn base14(name: &str) -> Dictionary {
    dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => name }
}

#[test]
fn helvetica_without_widths_uses_afm_advances() {
    assert_eq!(
        advances(base14("Helvetica"), b"Hello"),
        [7.22, 5.56, 2.22, 2.22, 5.56]
    );
}

#[test]
fn courier_is_monospaced() {
    assert_eq!(advances(base14("Courier-Bold"), b"iW."), [6.0, 6.0, 6.0]);
}

#[test]
fn arial_alias_maps_to_helvetica() {
    let mut font = base14("Arial,Bold");
    font.set("Subtype", "TrueType");
    font.set("Encoding", "WinAnsiEncoding");
    // Helvetica-Bold: A 722, e 556, quotedblleft (0x93 in WinAnsi) 500.
    assert_eq!(advances(font, b"Ae\x93"), [7.22, 5.56, 5.0]);
}

#[test]
fn differences_and_codes_outside_widths_use_afm() {
    let mut font = base14("Times-Roman");
    font.set(
        "Encoding",
        dictionary! {
            "Type" => "Encoding",
            "Differences" => vec![65.into(), Object::Name(b"emdash".to_vec())],
        },
    );
    font.set("FirstChar", 66);
    font.set("LastChar", 66);
    font.set("Widths", vec![300.into()]);
    // A -> emdash (1000), B from /Widths (300), C outside -> AFM C (667).
    assert_eq!(advances(font, b"ABC"), [10.0, 3.0, 6.67]);
}

#[test]
fn symbol_uses_its_builtin_encoding() {
    // 0x61 is alpha (631) in Symbol's built-in encoding.
    assert_eq!(advances(base14("Symbol"), b"a"), [6.31]);
}

#[test]
fn embedded_or_unknown_fonts_are_unchanged() {
    let font = base14("SomeUnknownFont");
    assert_eq!(advances(font, b"ab"), [10.0, 10.0]);
}
