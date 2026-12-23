//! Extraction from PDFs that write things in less common but valid ways.

use harumi::Document;
use lopdf::{Object, Stream, dictionary};

/// One 200x100 page with the given content, resources and annotations.
fn pdf(
    build: impl FnOnce(&mut lopdf::Document) -> (String, lopdf::Dictionary, Vec<Object>),
) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let (content, resources, annots) = build(&mut doc);
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        "Contents" => content_id,
        "Resources" => resources,
        "Annots" => annots,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn helvetica() -> lopdf::Dictionary {
    dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" }
}

/// Resources with an inline (not indirect) font dictionary named `F1`.
fn inline_font() -> lopdf::Dictionary {
    dictionary! { "Font" => dictionary! { "F1" => helvetica() } }
}

fn form(doc: &mut lopdf::Document, content: &str, resources: lopdf::Dictionary) -> Object {
    let dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "BBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        "Resources" => resources,
    };
    doc.add_object(Stream::new(dict, content.as_bytes().to_vec()))
        .into()
}

fn ordered(bytes: &[u8]) -> String {
    Document::from_bytes(bytes)
        .unwrap()
        .extract_text_ordered(1)
        .unwrap()
}

#[test]
fn inline_font_dictionary_and_tf_outside_text_object() {
    let bytes = pdf(|_| {
        let content = "/F1 12 Tf BT 10 50 Td (inline) Tj ET".to_owned();
        (content, inline_font(), Vec::new())
    });
    assert_eq!(ordered(&bytes), "inline");
}

#[test]
fn nested_form_xobjects() {
    let bytes = pdf(|doc| {
        let inner = form(doc, "BT /F1 12 Tf 10 50 Td (nested) Tj ET", inline_font());
        let resources = dictionary! { "XObject" => dictionary! { "In" => inner } };
        let outer = form(doc, "/In Do", resources);
        let resources = dictionary! { "XObject" => dictionary! { "Out" => outer } };
        ("/Out Do".to_owned(), resources, Vec::new())
    });
    assert_eq!(ordered(&bytes), "nested");
}

#[test]
fn annotation_appearance_text_is_in_ordered_text_only() {
    let bytes = pdf(|doc| {
        let appearance = form(doc, "BT /F1 12 Tf 2 4 Td (filled) Tj ET", inline_font());
        let annot = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "FreeText",
            "Rect" => vec![10.into(), 10.into(), 210.into(), 110.into()],
            "AP" => dictionary! { "N" => appearance },
        });
        (String::new(), dictionary! {}, vec![annot.into()])
    });
    assert_eq!(ordered(&bytes), "filled");
    let runs = Document::from_bytes(&bytes)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    assert!(runs.is_empty());
}

#[test]
fn text_drawn_twice_or_far_off_the_page_is_not_repeated() {
    let bytes = pdf(|_| {
        let content = "BT /F1 12 Tf 10 50 Td (bold) Tj 0.2 0 Td (bold) Tj ET \
                       BT /F1 12 Tf 10 900 Td (parked) Tj ET"
            .to_owned();
        (content, inline_font(), Vec::new())
    });
    assert_eq!(ordered(&bytes), "bold");
}

#[test]
fn type0_font_with_a_one_byte_cmap() {
    let bytes = pdf(|doc| {
        let cmap = b"1 begincodespacerange\n<00> <FF>\nendcodespacerange\n";
        let encoding = doc.add_object(Stream::new(dictionary! {}, cmap.to_vec()));
        let to_unicode = b"1 beginbfrange\n<41> <5A> <0041>\nendbfrange\n";
        let to_unicode = doc.add_object(Stream::new(dictionary! {}, to_unicode.to_vec()));
        let descendant = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "X",
        });
        let font = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type0",
            "BaseFont" => "X",
            "Encoding" => encoding,
            "ToUnicode" => to_unicode,
            "DescendantFonts" => vec![descendant.into()],
        });
        let resources = dictionary! { "Font" => dictionary! { "F1" => font } };
        let content = "BT /F1 12 Tf 10 50 Td (ABC) Tj ET".to_owned();
        (content, resources, Vec::new())
    });
    assert_eq!(ordered(&bytes), "ABC");
}
