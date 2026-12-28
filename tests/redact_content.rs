//! `redact_content` must remove content from the file, not only cover it.

use harumi::Document;
use lopdf::{Object, Stream, dictionary};

fn font() -> lopdf::Dictionary {
    dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" }
}

fn image() -> Stream {
    let dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1,
        "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
    };
    Stream::new(dict, b"Z".to_vec())
}

/// A 300x200 page: text lines, a form XObject with text, an image and a link.
fn sample(content: &str) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font() } },
        },
        b"BT /F1 12 Tf 10 100 Td (FORMSECRET public) Tj ET".to_vec(),
    ));
    let image = doc.add_object(image());
    let link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text",
        "Rect" => vec![10.into(), 150.into(), 30.into(), 170.into()],
        "Contents" => Object::string_literal("NOTESECRET"),
    });
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        "Contents" => content_id,
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font() },
            "XObject" => dictionary! { "Fm" => form, "Im" => image },
        },
        "Annots" => vec![link.into()],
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

/// Every string and stream of the saved file, decompressed.
fn all_bytes(pdf: &[u8]) -> String {
    let doc = lopdf::Document::load_mem(pdf).unwrap();
    let mut all = String::new();
    for object in doc.objects.values() {
        match object {
            Object::Stream(s) => {
                let mut s = s.clone();
                let _ = s.decompress();
                all.push_str(&String::from_utf8_lossy(&s.content));
            }
            other => all.push_str(&format!("{other:?}")),
        }
    }
    all
}

const CONTENT: &str = "BT /F1 12 Tf 10 50 Td (Name: SECRET end) Tj 0 -20 Td (keep) Tj ET \
    q 20 0 0 20 200 40 cm /Im Do Q /Fm Do 40 150 5 5 re f";

#[test]
fn removes_text_images_paths_annotations_and_form_text() {
    let mut doc = Document::from_bytes(&sample(CONTENT)).unwrap();
    let before = doc.extract_text_chars(1).unwrap();
    let text: String = before.iter().map(|c| c.text.as_str()).collect();
    let at = text.find("SECRET").unwrap();
    let after_x = before[at + 7].origin[0];
    // "SECRET" on the first line, the form's first word, the image, the path
    // and the note.
    let [x, _] = before[at].origin;
    let secret_end = before[at + 5].origin[0] + before[at + 5].advance;
    let rects = [
        [x + 0.5, 50.0, secret_end - x - 1.0, 8.0],
        [11.0, 100.0, 80.0, 8.0],
        [190.0, 30.0, 40.0, 40.0],
        [5.0, 145.0, 50.0, 30.0],
    ];
    let report = doc.page(1).unwrap().redact_content(&rects).unwrap();
    assert!(report.glyphs_removed >= 16);
    assert_eq!(
        (
            report.images_removed,
            report.paths_removed,
            report.annotations_removed
        ),
        (1, 1, 1)
    );
    let saved = doc.save_to_bytes().unwrap();

    let out = Document::from_bytes(&saved).unwrap();
    let text = out.extract_text_ordered(1).unwrap();
    assert!(text.contains("keep") && text.contains("end") && text.contains("public"));
    let bytes = all_bytes(&saved);
    for secret in ["SECRET", "FORMSECRET", "NOTESECRET"] {
        assert!(!bytes.contains(secret), "{secret} is still in the file");
    }
    assert!(!bytes.contains("(Z)") && !bytes.contains("/Subtype /Image"));
    // Following text did not move.
    let chars = out.extract_text_chars(1).unwrap();
    let text: String = chars.iter().map(|c| c.text.as_str()).collect();
    let end = &chars[text.find("end").unwrap()];
    assert!(
        (end.origin[0] - after_x).abs() < 0.05,
        "{} {after_x}",
        end.origin[0]
    );
}

#[test]
fn refuses_what_it_cannot_measure_and_leaves_the_page() {
    let mut doc = Document::from_bytes(&sample("BT /Nope 12 Tf 10 50 Td (SECRET) Tj ET")).unwrap();
    assert!(
        doc.page(1)
            .unwrap()
            .redact_content(&[[0.0, 0.0, 300.0, 200.0]])
            .is_err()
    );
    let saved = doc.save_to_bytes().unwrap();
    assert!(all_bytes(&saved).contains("SECRET"));
}

#[test]
fn incremental_save_is_refused_after_redaction() {
    let original = sample(CONTENT);
    let mut doc = Document::from_bytes(&original).unwrap();
    doc.page(1)
        .unwrap()
        .redact_content(&[[0.0, 0.0, 300.0, 200.0]])
        .unwrap();
    assert!(doc.save_incremental(&original).is_err());
}

#[test]
fn sanitize_removes_scripts_attachments_and_metadata() {
    let mut doc = Document::from_bytes(&sample(CONTENT)).unwrap();
    doc.attach_file("secret.txt", b"ATTACHSECRET", "text/plain")
        .unwrap();
    doc.set_metadata(&harumi::PdfMetadata {
        title: Some("METASECRET".into()),
        ..Default::default()
    })
    .unwrap();
    let lo = doc.as_lopdf_mut();
    let script = lo.add_object(dictionary! {
        "S" => "JavaScript", "JS" => Object::string_literal("SCRIPTSECRET"),
    });
    let root = lo.trailer.get(b"Root").unwrap().as_reference().unwrap();
    lo.get_object_mut(root)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("OpenAction", script);
    let report = doc.sanitize().unwrap();
    assert!(report.actions >= 1 && report.attachments == 1 && report.metadata >= 1);
    let bytes = all_bytes(&doc.save_to_bytes().unwrap());
    for secret in ["ATTACHSECRET", "METASECRET", "SCRIPTSECRET"] {
        assert!(!bytes.contains(secret), "{secret} is still in the file");
    }
    assert!(bytes.contains("SECRET end"), "page content is kept");
}

#[test]
fn attachments_can_be_removed_by_name() {
    let mut doc = Document::new((200.0, 100.0)).unwrap();
    doc.attach_file("a.txt", b"AAASECRET", "text/plain")
        .unwrap();
    doc.attach_file("b.txt", b"BBB", "text/plain").unwrap();
    assert_eq!(doc.remove_attachment("a.txt").unwrap(), 1);
    assert_eq!(doc.remove_attachment("a.txt").unwrap(), 0);
    let bytes = doc.save_to_bytes().unwrap();
    let out = Document::from_bytes(&bytes).unwrap();
    let names: Vec<_> = out
        .list_attachments()
        .unwrap()
        .into_iter()
        .map(|a| a.filename)
        .collect();
    assert_eq!(names, ["b.txt"]);
    assert!(!all_bytes(&bytes).contains("AAASECRET"));
}

#[test]
fn page_labels_round_trip() {
    use harumi::{PageLabel, PageLabelStyle};
    let mut doc = Document::new((200.0, 100.0)).unwrap();
    doc.insert_blank_page(1, (200.0, 100.0)).unwrap();
    doc.insert_blank_page(2, (200.0, 100.0)).unwrap();
    let labels = [PageLabel {
        first_page: 2,
        style: PageLabelStyle::LowerRoman,
        prefix: "付録-".into(),
        start: 3,
    }];
    doc.set_page_labels(&labels).unwrap();
    let out = Document::from_bytes(&doc.save_to_bytes().unwrap()).unwrap();
    let read = out.page_labels().unwrap();
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].first_page, 1);
    assert_eq!(read[1], labels[0]);
    let mut bad = labels[0].clone();
    bad.first_page = 9;
    assert!(doc.set_page_labels(&[bad]).is_err());
}

/// A page whose text is only inside the group of a soft mask.
fn soft_mask_sample(content: &str) -> Vec<u8> {
    let mut doc = lopdf::Document::load_mem(&sample(content)).unwrap();
    let group = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
            "Group" => dictionary! { "S" => "Transparency", "CS" => "DeviceGray" },
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font() } },
        },
        b"BT /F1 12 Tf 10 100 Td (MASKSECRET) Tj 0 -80 Td (outside) Tj ET".to_vec(),
    ));
    let state = doc.add_object(dictionary! {
        "Type" => "ExtGState",
        "SMask" => dictionary! { "S" => "Luminosity", "G" => group },
    });
    let page = doc.get_pages()[&1];
    doc.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("ExtGState", dictionary! { "G0" => state });
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn removes_text_inside_soft_mask_groups() {
    // Set twice, and once under a matrix that moves the group off the area.
    let content = "q /G0 gs 0 0 300 200 re f Q q /G0 gs 0 0 5 5 re f Q";
    let mut doc = Document::from_bytes(&soft_mask_sample(content)).unwrap();
    let report = doc
        .page(1)
        .unwrap()
        .redact_content(&[[0.0, 90.0, 300.0, 40.0]])
        .unwrap();
    assert_eq!(report.glyphs_removed, "MASKSECRET".len());
    let bytes = all_bytes(&doc.save_to_bytes().unwrap());
    assert!(!bytes.contains("MASKSECRET"), "{bytes}");
    assert!(bytes.contains("outside"));
}

#[test]
fn removes_soft_masks_the_page_never_sets() {
    let mut doc = Document::from_bytes(&soft_mask_sample("0 0 5 5 re f")).unwrap();
    doc.page(1)
        .unwrap()
        .redact_content(&[[0.0, 0.0, 300.0, 200.0]])
        .unwrap();
    assert!(!all_bytes(&doc.save_to_bytes().unwrap()).contains("MASKSECRET"));
}

/// Two pages sharing the resources of `/Pages`: a form (object 8) with
/// `secret` that only page 1 draws, plus `catalog` entries.
fn shared(content: &str, resources: &str) -> Vec<u8> {
    let stream = |dict: &str, data: &str| {
        format!(
            "<<{dict}/Length {}>>\nstream\n{data}\nendstream",
            data.len()
        )
    };
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!(
            "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2/MediaBox[0 0 200 200]\
             /Resources<</Font<</F 7 0 R>>{resources}>>>>"
        ),
        "<</Type/Page/Parent 2 0 R/Contents 5 0 R>>".to_string(),
        "<</Type/Page/Parent 2 0 R/Contents 6 0 R>>".to_string(),
        stream("", content),
        stream("", "BT /F 10 Tf 10 10 Td (other) Tj ET"),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
        stream(
            "/Type/XObject/Subtype/Form/BBox[0 0 200 200]/Resources<</Font<</F 7 0 R>>>>",
            "BT /F 10 Tf 10 100 Td (SECRET) Tj ET",
        ),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in &offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

const AREA: [f32; 4] = [0.0, 90.0, 200.0, 30.0];

#[test]
fn shared_resources_do_not_keep_redacted_forms() {
    let mut doc = Document::from_bytes(&shared("/X Do", "/XObject<</X 8 0 R>>")).unwrap();
    doc.page(1).unwrap().redact_content(&[AREA]).unwrap();
    assert!(!all_bytes(&doc.save_to_bytes().unwrap()).contains("SECRET"));
}

#[test]
fn redacted_text_does_not_survive_extract_or_merge() {
    let secret = "BT /F 10 Tf 10 100 Td (SECRET) Tj ET";
    let redacted = || {
        let mut doc = Document::from_bytes(&shared(secret, "")).unwrap();
        doc.page(1).unwrap().redact_content(&[AREA]).unwrap();
        doc
    };
    for page in [1, 2] {
        let mut part = redacted().extract_pages(&[page]).unwrap();
        assert!(!all_bytes(&part.save_to_bytes().unwrap()).contains("SECRET"));
    }
    let mut merged = Document::new((100.0, 100.0)).unwrap();
    merged.merge_from(redacted()).unwrap();
    assert!(!all_bytes(&merged.save_to_bytes().unwrap()).contains("SECRET"));
}

#[test]
fn replacement_text_in_shared_property_lists_is_erased() {
    let content = "/Span /P BDC BT /F 10 Tf 10 100 Td (word) Tj ET EMC";
    let mut doc =
        Document::from_bytes(&shared(content, "/Properties<</P<</ActualText(SECRET)>>>>")).unwrap();
    doc.page(1).unwrap().redact_content(&[AREA]).unwrap();
    assert!(!all_bytes(&doc.save_to_bytes().unwrap()).contains("SECRET"));
}

/// A page that paints a tiling pattern whose tile shows text.
fn tiled(content: &str) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let tile = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1, "TilingType" => 1,
            "BBox" => vec![0.into(), 0.into(), 100.into(), 20.into()],
            "XStep" => 100, "YStep" => 20,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font() } },
        },
        b"BT /F1 12 Tf 5 5 Td (TILESECRET) Tj ET".to_vec(),
    ));
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        "Resources" => dictionary! { "Pattern" => dictionary! { "P1" => tile } },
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

fn redacted_tiles(content: &str) -> String {
    let mut doc = Document::from_bytes(&tiled(content)).unwrap();
    doc.page(1).unwrap().redact_content(&[AREA]).unwrap();
    all_bytes(&doc.save_to_bytes().unwrap())
}

#[test]
fn removes_text_drawn_by_tiling_patterns() {
    // Filled and clipped paints that reach the area.
    for content in [
        "/Pattern cs /P1 scn 0 80 200 60 re f",
        "q 0 80 200 60 re W n /Pattern cs /P1 scn 0 0 300 200 re f Q",
    ] {
        assert!(!redacted_tiles(content).contains("TILESECRET"), "{content}");
    }
}

#[test]
fn keeps_tiling_patterns_painted_elsewhere() {
    let kept = redacted_tiles("/Pattern cs /P1 scn 0 0 200 40 re f");
    assert!(kept.contains("TILESECRET"));
}
