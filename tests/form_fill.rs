//! `fill_form` states and appearance streams.

use harumi::{Document, FieldType, TextFieldOptions};
use lopdf::dictionary;

fn reload(doc: &mut Document) -> (Document, lopdf::Document) {
    let bytes = doc.save_to_bytes().unwrap();
    (
        Document::from_bytes(&bytes).unwrap(),
        lopdf::Document::load_mem(&bytes).unwrap(),
    )
}

/// The dictionaries of all widget annotations, in object order.
fn widgets(pdf: &lopdf::Document) -> Vec<&lopdf::Dictionary> {
    pdf.objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| {
            d.get(b"Subtype")
                .and_then(|o| o.as_name())
                .is_ok_and(|n| n == b"Widget")
        })
        .collect()
}

fn appearance(pdf: &lopdf::Document, widget: &lopdf::Dictionary) -> String {
    let ap = widget.get(b"AP").unwrap().as_dict().unwrap();
    let id = ap.get(b"N").unwrap().as_reference().unwrap();
    let stream = pdf.get_object(id).unwrap().as_stream().unwrap();
    let bytes = stream
        .decompressed_content()
        .unwrap_or_else(|_| stream.content.clone());
    String::from_utf8_lossy(&bytes).into_owned()
}

fn text_form() -> Vec<u8> {
    let mut doc = Document::new((300.0, 300.0)).unwrap();
    doc.add_text_field(
        1,
        "name",
        [10.0, 200.0, 200.0, 20.0],
        &TextFieldOptions::default(),
    )
    .unwrap();
    doc.save_to_bytes().unwrap()
}

#[test]
fn text_field_gets_an_appearance() {
    let mut doc = Document::from_bytes(&text_form()).unwrap();
    assert_eq!(doc.fill_form(&[("name", "Alice")]).unwrap(), 1);
    let (_, pdf) = reload(&mut doc);
    let ap = appearance(&pdf, widgets(&pdf)[0]);
    // "Alice" in WinAnsi.
    assert!(ap.contains("<416C696365> Tj"), "{ap}");
}

#[test]
fn radio_group_selects_one_button_by_name() {
    let mut doc = Document::new((200.0, 200.0)).unwrap();
    doc.add_radio_group(
        1,
        "color",
        &[
            ("red", [10.0, 150.0, 20.0, 20.0]),
            ("green", [40.0, 150.0, 20.0, 20.0]),
        ],
        Some("green"),
    )
    .unwrap();
    let mut doc = Document::from_bytes(&doc.save_to_bytes().unwrap()).unwrap();
    assert_eq!(doc.fill_form(&[("color", "red")]).unwrap(), 1);
    let (reloaded, pdf) = reload(&mut doc);
    let fields = reloaded.form_fields().unwrap();
    assert!(
        fields
            .iter()
            .all(|f| f.field_type == FieldType::Radio && f.value == "red")
    );
    let states: Vec<&[u8]> = widgets(&pdf)
        .iter()
        .map(|w| w.get(b"AS").unwrap().as_name().unwrap())
        .collect();
    assert_eq!(states, [b"red".as_slice(), b"Off"]);
    for w in widgets(&pdf) {
        assert!(w.get(b"AP").is_ok());
    }
}

#[test]
fn checkbox_accepts_truthy_strings_and_state_names() {
    let mut doc = Document::new((200.0, 200.0)).unwrap();
    doc.add_checkbox(1, "agree", [10.0, 100.0, 12.0, 12.0], false)
        .unwrap();
    let bytes = doc.save_to_bytes().unwrap();
    for (value, state) in [("true", "Yes"), ("Yes", "Yes"), ("no", "Off")] {
        let mut doc = Document::from_bytes(&bytes).unwrap();
        doc.fill_form(&[("agree", value)]).unwrap();
        let (reloaded, _) = reload(&mut doc);
        assert_eq!(reloaded.form_fields().unwrap()[0].value, state, "{value}");
    }
}

#[test]
fn text_the_font_cannot_show_asks_the_viewer() {
    let mut doc = Document::from_bytes(&text_form()).unwrap();
    doc.fill_form(&[("name", "山田")]).unwrap();
    let (_, pdf) = reload(&mut doc);
    assert!(widgets(&pdf)[0].get(b"AP").is_err());
    let form = pdf.catalog().unwrap().get(b"AcroForm").unwrap();
    let form = pdf.get_object(form.as_reference().unwrap()).unwrap();
    let need = form.as_dict().unwrap().get(b"NeedAppearances").unwrap();
    assert!(need.as_bool().unwrap());
}

#[test]
fn embedded_font_shows_japanese() {
    let ttf = std::fs::read("tests/fixtures/NotoSansJP-Regular.ttf").unwrap();
    let mut doc = Document::from_bytes(&text_form()).unwrap();
    let font = doc.embed_font(&ttf).unwrap();
    assert_eq!(
        doc.fill_form_with_font(&[("name", "山田 太郎")], font)
            .unwrap(),
        1
    );
    let (mut reloaded, pdf) = reload(&mut doc);
    assert!(widgets(&pdf)[0].get(b"AP").is_ok());
    // Flattening draws the appearance onto the page.
    reloaded.flatten_form().unwrap();
    let text = reloaded.extract_text(1).unwrap();
    assert!(text.contains("山田") && text.contains("太郎"), "{text}");
}

#[test]
fn widget_missing_from_fields_is_found() {
    let mut pdf = lopdf::Document::load_mem(&text_form()).unwrap();
    let form = pdf.catalog().unwrap().get(b"AcroForm").unwrap();
    let form = form.as_reference().unwrap();
    pdf.get_object_mut(form)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Fields", lopdf::Object::Array(Vec::new()));
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();
    let mut doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(doc.fill_form(&[("name", "Bob")]).unwrap(), 1);
}

/// A one-page form whose single field is `field`, plus any `extra` objects.
fn raw_form(
    mut field: lopdf::Dictionary,
    build: impl FnOnce(&mut lopdf::Document, &mut lopdf::Dictionary),
) -> Vec<u8> {
    let mut pdf = lopdf::Document::load_mem(&text_form()).unwrap();
    build(&mut pdf, &mut field);
    let id = pdf.add_object(field);
    let form = pdf.catalog().unwrap().get(b"AcroForm").unwrap();
    let form = form.as_reference().unwrap();
    pdf.get_object_mut(form)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Fields", vec![id.into()]);
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();
    bytes
}

#[test]
fn hostile_repeated_options_and_long_names_are_bounded() {
    let choice = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Ch",
        "T" => lopdf::Object::string_literal("pick"),
        "Rect" => vec![0.into(), 0.into(), 100.into(), 50.into()],
    };
    let bytes = raw_form(choice, |pdf, field| {
        let big = pdf.add_object(lopdf::Object::string_literal("x".repeat(100_000)));
        field.set("Opt", vec![lopdf::Object::Reference(big); 10_000]);
    });
    let mut doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(doc.fill_form(&[("pick", "y")]).unwrap(), 1);
    assert!(doc.save_to_bytes().unwrap().len() < 2_000_000);

    let named = dictionary! { "T" => lopdf::Object::string_literal("n".repeat(100_000)) };
    let bytes = raw_form(named, |_, _| {});
    let doc = Document::from_bytes(&bytes).unwrap();
    assert!(
        doc.form_fields()
            .unwrap()
            .iter()
            .all(|f| f.name.len() <= 4096)
    );
}
