//! Simple-font metrics written as indirect objects or reals, and glyph names
//! outside the basic Latin set.

use harumi::Document;
use lopdf::{Dictionary, Object, Stream, dictionary};

fn pdf(widths: Object, encoding: Option<Object>, content: &[u8]) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let widths_id = doc.add_object(widths);
    let mut font = dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Times-Roman",
        "FirstChar" => 65,
        "LastChar" => 67,
        "Widths" => Object::Reference(widths_id),
    };
    if let Some(e) = encoding {
        font.set("Encoding", e);
    }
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

#[test]
fn indirect_real_widths_position_later_text() {
    // "AB" then "C": A = 500.4, B = 250 units at 10 pt -> C starts at 107.5.
    let widths = Object::Array(vec![Object::Real(500.4), 250.into(), 700.into()]);
    let pdf = pdf(widths, None, b"BT /F1 10 Tf 100 700 Td (AB) Tj (C) Tj ET");
    let runs = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let c = runs.iter().find(|f| f.text == "C").expect("C run");
    assert!((c.x - 107.5).abs() < 0.01, "x {}", c.x);
}

#[test]
fn full_glyph_list_names_decode() {
    let encoding = dictionary! {
        "Type" => "Encoding",
        "Differences" => vec![65.into(), Object::Name(b"asteriskmath".to_vec()), Object::Name(b"one.oldstyle".to_vec())],
    };
    let widths = Object::Array(vec![500.into(), 500.into(), 500.into()]);
    let pdf = pdf(
        widths,
        Some(Object::Dictionary(encoding)),
        b"BT /F1 10 Tf 100 700 Td (AB) Tj ET",
    );
    let text = Document::from_bytes(&pdf).unwrap().extract_text(1).unwrap();
    assert_eq!(text, "\u{2217}1");
}

#[test]
fn ordered_text_has_lines_and_word_spaces() {
    let widths = Object::Array(vec![500.into(), 500.into(), 500.into()]);
    let pdf = pdf(
        widths,
        None,
        b"BT /F1 10 Tf 100 700 Td (AB) Tj 15 0 Td (C) Tj ET BT /F1 10 Tf 100 720 Td (CBA) Tj ET",
    );
    let text = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_ordered(1)
        .unwrap();
    assert_eq!(text, "CBA\nAB C");
}
