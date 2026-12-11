//! Object-level structure editing: raw lopdf access, save options,
//! incremental updates, annotation listing/removal/flattening and merging
//! pages that inherit attributes from their page tree.

use harumi::lopdf::{self, Dictionary, Object, Stream, dictionary};
use harumi::{Document, SaveOptions};

/// A PDF whose pages inherit `/Resources` (a Helvetica font) and `/MediaBox`
/// from an intermediate `/Pages` node, each page showing `label N`.
fn inherited_tree_pdf(label: &str, pages: usize, size: (i64, i64)) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.4");
    let root_id = doc.new_object_id();
    let mid_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let mut kids = Vec::new();
    for i in 1..=pages {
        let content = format!("BT /F1 18 Tf 72 400 Td ({label} {i}) Tj ET");
        let cid = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let pid = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => mid_id,
            "Contents" => cid,
        });
        kids.push(Object::Reference(pid));
    }
    doc.objects.insert(
        mid_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Parent" => root_id,
            "Kids" => kids,
            "Count" => pages as i64,
            "MediaBox" => vec![0.into(), 0.into(), size.0.into(), size.1.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        }),
    );
    doc.objects.insert(
        root_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![mid_id.into()],
            "Count" => pages as i64,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn texts(doc: &Document) -> Vec<String> {
    (1..=doc.page_count())
        .map(|p| doc.extract_text(p).unwrap().trim().to_string())
        .collect()
}

#[test]
fn raw_lopdf_access_round_trips() {
    let mut doc = Document::from_bytes(&inherited_tree_pdf("A", 2, (300, 400))).unwrap();
    assert!(doc.as_lopdf().catalog().unwrap().has(b"Pages"));
    doc.as_lopdf_mut()
        .catalog_mut()
        .unwrap()
        .set("PageMode", Object::Name(b"UseOutlines".to_vec()));
    let raw = doc.into_lopdf().unwrap();
    let mut doc = Document::from_lopdf(raw);
    let bytes = doc.save_to_bytes().unwrap();
    let reloaded = Document::from_bytes(&bytes).unwrap();
    assert_eq!(
        reloaded
            .as_lopdf()
            .catalog()
            .unwrap()
            .get(b"PageMode")
            .unwrap(),
        &Object::Name(b"UseOutlines".to_vec())
    );
    assert_eq!(texts(&reloaded), ["A 1", "A 2"]);
}

#[test]
fn compact_save_prunes_compresses_and_uses_object_streams() {
    let src = inherited_tree_pdf("P", 6, (300, 400));
    let mut plain = Document::from_bytes(&src).unwrap();
    let mut compact = Document::from_bytes(&src).unwrap();
    for doc in [&mut plain, &mut compact] {
        doc.remove_page(6).unwrap();
        doc.remove_page(5).unwrap();
        doc.merge_from(Document::from_bytes(&inherited_tree_pdf("Q", 1, (300, 400))).unwrap())
            .unwrap();
    }
    let plain = plain.save_to_bytes().unwrap();
    let compact = compact
        .save_to_bytes_with_options(SaveOptions::compact())
        .unwrap();
    assert!(
        compact.len() < plain.len(),
        "compact {} >= plain {}",
        compact.len(),
        plain.len()
    );
    assert!(compact.windows(7).any(|w| w == b"/ObjStm"));
    let a = Document::from_bytes(&plain).unwrap();
    let b = Document::from_bytes(&compact).unwrap();
    assert_eq!(texts(&a), texts(&b));
    assert_eq!(texts(&b), ["P 1", "P 2", "P 3", "P 4", "Q 1"]);
    // Removed pages and the merged document's old catalog are gone.
    let pages_in_file = b
        .as_lopdf()
        .objects
        .values()
        .filter(|o| o.type_name().ok() == Some(b"Page".as_slice()))
        .count();
    assert_eq!(pages_in_file, 5);
    let catalogs = b
        .as_lopdf()
        .objects
        .values()
        .filter(|o| o.type_name().ok() == Some(b"Catalog".as_slice()))
        .count();
    assert_eq!(catalogs, 1);
}

#[test]
fn save_options_individual_flags() {
    let src = inherited_tree_pdf("S", 2, (300, 400));
    let mut doc = Document::from_bytes(&src).unwrap();
    let raw = doc.as_lopdf_mut();
    let page = raw.get_pages()[&1];
    let art = "0 0 m 100 100 l S\n".repeat(200).into_bytes();
    let art = raw.add_object(Stream::new(dictionary! {}, art));
    raw.add_page_contents(page, vec![]).unwrap();
    let contents = raw
        .get_dictionary(page)
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .clone();
    let mut list = match contents {
        Object::Array(a) => a,
        other => vec![other],
    };
    list.push(art.into());
    raw.get_dictionary_mut(page).unwrap().set("Contents", list);
    let bytes = doc
        .save_to_bytes_with_options(SaveOptions::new().with_compress_streams(true))
        .unwrap();
    assert!(!bytes.windows(7).any(|w| w == b"/ObjStm"));
    assert!(bytes.windows(12).any(|w| w == b"/FlateDecode"));
    assert_eq!(
        texts(&Document::from_bytes(&bytes).unwrap()),
        ["S 1", "S 2"]
    );
}

#[test]
fn merge_keeps_attributes_inherited_from_the_other_page_tree() {
    let mut base = Document::from_bytes(&inherited_tree_pdf("Base", 1, (595, 842))).unwrap();
    let other = Document::from_bytes(&inherited_tree_pdf("Other", 2, (300, 200))).unwrap();
    base.merge_from(other).unwrap();
    let bytes = base.save_to_bytes().unwrap();
    let merged = Document::from_bytes(&bytes).unwrap();
    assert_eq!(merged.page_count(), 3);
    assert_eq!(merged.page_size(1).unwrap(), (595.0, 842.0));
    assert_eq!(merged.page_size(2).unwrap(), (300.0, 200.0));
    assert_eq!(texts(&merged), ["Base 1", "Other 1", "Other 2"]);
}

#[test]
fn insert_pages_from_places_pages_at_position() {
    let mut base = Document::from_bytes(&inherited_tree_pdf("B", 3, (595, 842))).unwrap();
    let other = Document::from_bytes(&inherited_tree_pdf("X", 2, (300, 200))).unwrap();
    base.insert_pages_from(1, other).unwrap();
    let merged = Document::from_bytes(&base.save_to_bytes().unwrap()).unwrap();
    assert_eq!(texts(&merged), ["B 1", "X 1", "X 2", "B 2", "B 3"]);
    assert_eq!(merged.page_size(4).unwrap(), (595.0, 842.0));

    let mut base = Document::from_bytes(&inherited_tree_pdf("B", 1, (595, 842))).unwrap();
    let other = Document::from_bytes(&inherited_tree_pdf("X", 1, (300, 200))).unwrap();
    assert!(base.insert_pages_from(2, other).is_err());
}

#[test]
fn merge_carries_form_fields() {
    let mut form = Document::new((595.0, 842.0)).unwrap();
    form.add_text_field(1, "name", [72.0, 700.0, 200.0, 20.0], &Default::default())
        .unwrap();
    let form = Document::from_bytes(&form.save_to_bytes().unwrap()).unwrap();
    let mut base = Document::from_bytes(&inherited_tree_pdf("B", 1, (595, 842))).unwrap();
    base.merge_from(form).unwrap();
    let merged = Document::from_bytes(&base.save_to_bytes().unwrap()).unwrap();
    let names: Vec<String> = merged
        .form_fields()
        .unwrap()
        .into_iter()
        .map(|f| f.name)
        .collect();
    assert_eq!(names, ["name"]);
}

/// A one-page form with a filled text field `name` = `Alice` whose widget
/// has an appearance stream. With `direct`, the catalog holds `/AcroForm`
/// as a direct dictionary instead of an indirect reference.
fn form_pdf(direct: bool) -> Vec<u8> {
    let mut form = Document::new((595.0, 842.0)).unwrap();
    form.add_text_field(1, "name", [72.0, 700.0, 200.0, 20.0], &Default::default())
        .unwrap();
    let form = Document::from_bytes(&form.save_to_bytes().unwrap()).unwrap();
    let mut doc = form.into_lopdf().unwrap();
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let af_id = doc
        .get_dictionary(root)
        .unwrap()
        .get(b"AcroForm")
        .unwrap()
        .as_reference()
        .unwrap();
    let field_id = doc
        .get_dictionary(af_id)
        .unwrap()
        .get(b"Fields")
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_reference()
        .unwrap();
    let ap = doc.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 200.into(), 20.into()] },
        b"BT /Helv 12 Tf 2 5 Td (Alice) Tj ET".to_vec(),
    ));
    let field = doc.get_object_mut(field_id).unwrap().as_dict_mut().unwrap();
    field.set("V", Object::string_literal("Alice"));
    field.set("AP", dictionary! { "N" => ap });
    if direct {
        let af = doc.objects.remove(&af_id).unwrap();
        doc.get_object_mut(root)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("AcroForm", af);
    }
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn field_values(doc: &Document) -> Vec<(String, String)> {
    doc.form_fields()
        .unwrap()
        .into_iter()
        .map(|f| (f.name, f.value))
        .collect()
}

#[test]
fn form_fields_read_direct_acroform() {
    let doc = Document::from_bytes(&form_pdf(true)).unwrap();
    assert_eq!(field_values(&doc), [("name".into(), "Alice".into())]);
}

#[test]
fn merge_keeps_form_fields_direct_and_indirect_acroform() {
    for direct_other in [false, true] {
        for direct_base in [false, true] {
            let ctx = format!("other direct={direct_other}, base direct={direct_base}");
            let other = Document::from_bytes(&form_pdf(direct_other)).unwrap();
            let mut base = if direct_base {
                Document::from_bytes(&form_pdf(true)).unwrap()
            } else {
                Document::from_bytes(&inherited_tree_pdf("B", 1, (595, 842))).unwrap()
            };
            base.merge_from(other).unwrap();
            let bytes = base.save_to_bytes().unwrap();
            let mut merged = Document::from_bytes(&bytes).unwrap();
            let expected: Vec<(String, String)> = if direct_base {
                vec![("name".into(), "Alice".into()); 2]
            } else {
                vec![("name".into(), "Alice".into())]
            };
            assert_eq!(field_values(&merged), expected, "{ctx}");

            // The merged widget keeps its appearance stream and its page link.
            let last = merged.page_count();
            let annots = merged.annotations(last).unwrap();
            assert_eq!(annots.len(), 1, "{ctx}");
            let raw = merged.as_lopdf();
            let page_id = raw.get_pages()[&last];
            let widget = raw
                .get_dictionary(page_id)
                .unwrap()
                .get(b"Annots")
                .unwrap()
                .as_array()
                .unwrap()[0]
                .as_reference()
                .unwrap();
            let widget = raw.get_dictionary(widget).unwrap();
            assert!(widget.get(b"AP").is_ok(), "{ctx}: /AP lost");

            // Still fillable after the merge.
            assert!(merged.fill_form(&[("name", "Bob")]).unwrap() >= 1, "{ctx}");
            let refilled = Document::from_bytes(&merged.save_to_bytes().unwrap()).unwrap();
            assert_eq!(field_values(&refilled)[0].1, "Bob", "{ctx}");
        }
    }
}

#[test]
fn incremental_save_appends_only_changes() {
    let original = inherited_tree_pdf("I", 3, (300, 400));
    let mut doc = Document::from_bytes(&original).unwrap();
    // No change: the original comes back unchanged.
    assert_eq!(doc.save_incremental(&original).unwrap(), original);

    let mut doc = Document::from_bytes(&original).unwrap();
    doc.page(2)
        .unwrap()
        .add_sticky_note([72.0, 300.0], "note")
        .unwrap();
    let updated = doc.save_incremental(&original).unwrap();
    assert!(updated.starts_with(&original));
    let tail = &updated[original.len()..];
    assert!(tail.windows(5).any(|w| w == b"/Prev"));
    assert!(!tail.starts_with(b"%PDF"));
    // Only the page and the new annotation are appended, not the other pages.
    let appended_objects = tail.windows(4).filter(|w| w == b" obj").count();
    assert!(appended_objects <= 3, "{appended_objects} objects appended");

    let reloaded = Document::from_bytes(&updated).unwrap();
    assert_eq!(texts(&reloaded), ["I 1", "I 2", "I 3"]);
    assert_eq!(reloaded.annotations(2).unwrap().len(), 1);
    assert!(reloaded.annotations(1).unwrap().is_empty());

    // A second update chains onto the first.
    let mut again = Document::from_bytes(&updated).unwrap();
    again.remove_annotations(2, |_| true).unwrap();
    let second = again.save_incremental(&updated).unwrap();
    assert!(second.starts_with(&updated));
    let reloaded = Document::from_bytes(&second).unwrap();
    assert!(reloaded.annotations(2).unwrap().is_empty());
}

#[test]
fn incremental_save_over_xref_stream_original() {
    let mut doc = Document::from_bytes(&inherited_tree_pdf("X", 2, (300, 400))).unwrap();
    let original = doc
        .save_to_bytes_with_options(SaveOptions::compact())
        .unwrap();
    let mut doc = Document::from_bytes(&original).unwrap();
    doc.rotate_page(1, 90).unwrap();
    let updated = doc.save_incremental(&original).unwrap();
    assert!(updated.starts_with(&original));
    let reloaded = Document::from_bytes(&updated).unwrap();
    assert_eq!(texts(&reloaded), ["X 1", "X 2"]);
    let page = reloaded.as_lopdf().get_pages()[&1];
    let rotate = reloaded
        .as_lopdf()
        .get_dictionary(page)
        .unwrap()
        .get(b"Rotate")
        .unwrap()
        .as_i64()
        .unwrap();
    assert_eq!(rotate, 90);
}

#[test]
fn incremental_save_of_encrypted_original() {
    let mut doc = Document::from_bytes(&inherited_tree_pdf("E", 1, (300, 400))).unwrap();
    doc.set_encryption("user", "owner").unwrap();
    let original = doc.save_to_bytes().unwrap();

    let mut doc = Document::from_bytes_with_password(&original, "user").unwrap();
    doc.page(1)
        .unwrap()
        .add_sticky_note([72.0, 300.0], "secret note")
        .unwrap();
    assert!(doc.save_incremental(&original).is_err());
    let updated = doc
        .save_incremental_with_password(&original, "user")
        .unwrap();
    assert!(updated.starts_with(&original));
    // The appended annotation text is encrypted, not in the clear.
    assert!(
        !updated[original.len()..]
            .windows(11)
            .any(|w| w == b"secret note")
    );
    let reloaded = Document::from_bytes_with_password(&updated, "user").unwrap();
    let annots = reloaded.annotations(1).unwrap();
    assert_eq!(annots[0].contents.as_deref(), Some("secret note"));
    assert_eq!(texts(&reloaded), ["E 1"]);
}

#[test]
fn incremental_save_rejects_new_encryption() {
    let original = inherited_tree_pdf("N", 1, (300, 400));
    let mut doc = Document::from_bytes(&original).unwrap();
    doc.set_encryption("u", "o").unwrap();
    assert!(doc.save_incremental(&original).is_err());
}

#[test]
fn annotations_list_and_remove() {
    let mut doc = Document::new((595.0, 842.0)).unwrap();
    doc.page(1)
        .unwrap()
        .add_sticky_note([72.0, 700.0], "first")
        .unwrap();
    doc.page(1)
        .unwrap()
        .add_highlight([72.0, 600.0, 100.0, 12.0], [1.0, 1.0, 0.0])
        .unwrap();
    doc.page(1)
        .unwrap()
        .add_link_url([72.0, 500.0, 100.0, 12.0], "https://example.com")
        .unwrap();
    doc.add_text_field(1, "name", [72.0, 400.0, 200.0, 20.0], &Default::default())
        .unwrap();

    let annots = doc.annotations(1).unwrap();
    let kinds: Vec<&str> = annots.iter().map(|a| a.subtype.as_str()).collect();
    assert_eq!(kinds, ["Text", "Highlight", "Link", "Widget"]);
    assert_eq!(annots[0].contents.as_deref(), Some("first"));
    assert_eq!(annots[3].field_name.as_deref(), Some("name"));
    assert_eq!(annots[2].rect, [72.0, 500.0, 100.0, 12.0]);
    assert!(annots.iter().all(|a| a.object_id.is_some()));
    assert!(doc.annotations(2).is_err());

    let removed = doc
        .remove_annotations(1, |a| a.subtype == "Widget" || a.subtype == "Text")
        .unwrap();
    assert_eq!(removed, 2);
    assert!(doc.form_fields().unwrap().is_empty());
    let bytes = doc.save_to_bytes().unwrap();
    let reloaded = Document::from_bytes(&bytes).unwrap();
    let kinds: Vec<String> = reloaded
        .annotations(1)
        .unwrap()
        .into_iter()
        .map(|a| a.subtype)
        .collect();
    assert_eq!(kinds, ["Highlight", "Link"]);
}

/// A page with one annotation whose `/AP /N` draws a filled square, with a
/// BBox and Matrix that differ from its Rect.
fn annotated_with_appearance(flags: i64) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let ap = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
            "Matrix" => vec![2.into(), 0.into(), 0.into(), 2.into(), 0.into(), 0.into()],
        },
        b"0 0 1 rg 0 0 10 10 re f".to_vec(),
    ));
    let annot = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Square",
        "Rect" => vec![100.into(), 100.into(), 140.into(), 120.into()],
        "F" => flags,
        "AP" => dictionary! { "N" => ap },
    });
    let content = doc.add_object(Stream::new(dictionary! {}, b"1 0 0 1 50 50 cm".to_vec()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 300.into()],
        "Contents" => content,
        "Annots" => vec![annot.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn flatten_draws_appearance_into_page_content() {
    let mut doc = Document::from_bytes(&annotated_with_appearance(4)).unwrap();
    let report = doc.flatten_annotations(None).unwrap();
    assert_eq!(report.flattened, 1);
    assert!(doc.annotations(1).unwrap().is_empty());
    let bytes = doc.save_to_bytes().unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let raw = doc.as_lopdf();
    let page = raw.get_pages()[&1];
    let content = String::from_utf8_lossy(&raw.get_page_content(page)).into_owned();
    // BBox 0..10 scaled by Matrix 2 = 0..20; Rect is 40x20 at (100,100):
    // x scale 2, y scale 1. The original page's unbalanced cm is isolated.
    assert!(
        content.contains("q 2 0 0 1 100 100 cm /HrmFlat1 Do Q"),
        "{content}"
    );
    assert!(content.starts_with("q\n"), "{content}");
}

#[test]
fn flatten_removes_hidden_annotations_without_drawing() {
    let mut doc = Document::from_bytes(&annotated_with_appearance(2)).unwrap();
    let report = doc.flatten_annotations(Some(1)).unwrap();
    assert_eq!(report.removed_hidden, 1);
    assert_eq!(report.flattened, 0);
    assert!(doc.annotations(1).unwrap().is_empty());
    let raw = doc.as_lopdf();
    let content = raw.get_page_content(raw.get_pages()[&1]);
    assert!(!String::from_utf8_lossy(&content).contains("Do"));
}

#[cfg(feature = "render")]
#[test]
fn flatten_form_builds_appearances_for_filled_fields() {
    let mut doc = Document::new((595.0, 842.0)).unwrap();
    doc.add_text_field(1, "name", [72.0, 700.0, 200.0, 20.0], &Default::default())
        .unwrap();
    doc.page(1)
        .unwrap()
        .add_sticky_note([72.0, 600.0], "keep me")
        .unwrap();
    doc.fill_form(&[("name", "Alice Example")]).unwrap();
    let report = doc.flatten_form().unwrap();
    assert_eq!(report.flattened, 1);
    assert_eq!(report.skipped_no_appearance, 0);
    // Only the widget is flattened; the note stays.
    let kinds: Vec<String> = doc
        .annotations(1)
        .unwrap()
        .into_iter()
        .map(|a| a.subtype)
        .collect();
    assert_eq!(kinds, ["Text"]);
    assert!(doc.as_lopdf().catalog().unwrap().get(b"AcroForm").is_err());
    let bytes = doc.save_to_bytes().unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    assert!(doc.form_fields().unwrap().is_empty());
    assert!(doc.extract_text(1).unwrap().contains("Alice Example"));
}

#[test]
fn compact_save_after_flatten_is_valid() {
    let mut doc = Document::from_bytes(&annotated_with_appearance(4)).unwrap();
    doc.flatten_annotations(None).unwrap();
    let bytes = doc
        .save_to_bytes_with_options(SaveOptions::compact())
        .unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(doc.page_count(), 1);
    // The appearance stream survived pruning because the page now uses it.
    let raw = doc.as_lopdf();
    let res = raw.get_page_resources(raw.get_pages()[&1]).unwrap();
    let res: &Dictionary = res.0.unwrap();
    assert!(res.get(b"XObject").is_ok());
}
