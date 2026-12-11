//! Non-embedded Chinese / Korean CID fonts without `/ToUnicode`: predefined
//! Unicode and legacy CMaps (issue #181) and the Adobe-GB1 / CNS1 / Korea1
//! CID tables (issue #182).

use harumi::Document;
use lopdf::{Dictionary, Object, Stream, StringFormat};

fn cid_pdf(ordering: &str, encoding: &str, content: &[u8]) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let mut info = Dictionary::new();
    info.set(
        "Registry",
        Object::String(b"Adobe".to_vec(), StringFormat::Literal),
    );
    info.set(
        "Ordering",
        Object::String(ordering.as_bytes().to_vec(), StringFormat::Literal),
    );
    info.set("Supplement", Object::Integer(2));
    let mut cid_font = Dictionary::new();
    cid_font.set("Type", Object::Name(b"Font".to_vec()));
    cid_font.set("Subtype", Object::Name(b"CIDFontType0".to_vec()));
    cid_font.set("BaseFont", Object::Name(b"STSong-Light".to_vec()));
    cid_font.set("CIDSystemInfo", Object::Dictionary(info));
    cid_font.set("DW", Object::Integer(1000));
    let cid_font_id = doc.add_object(cid_font);
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(b"Font".to_vec()));
    font.set("Subtype", Object::Name(b"Type0".to_vec()));
    font.set("BaseFont", Object::Name(b"STSong-Light".to_vec()));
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
        Object::Array(vec![0.into(), 0.into(), 400.into(), 400.into()]),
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

fn shown(hex: &str) -> Vec<u8> {
    format!("BT /F1 10 Tf 100 300 Td <{hex}> Tj ET").into_bytes()
}

fn text(ordering: &str, encoding: &str, hex: &str) -> String {
    let pdf = cid_pdf(ordering, encoding, &shown(hex));
    Document::from_bytes(&pdf)
        .unwrap()
        .extract_text(1)
        .unwrap()
        .trim()
        .to_owned()
}

#[test]
fn unicode_cmaps_are_decoded() {
    assert_eq!(text("GB1", "UniGB-UCS2-H", "4E2D6587"), "中文");
    assert_eq!(text("GB1", "UniGB-UTF16-H", "4E2DD842DFB7"), "中\u{20BB7}");
    assert_eq!(text("Japan1", "UniJIS-UCS2-V", "7E2666F8304D"), "縦書き");
    assert_eq!(text("Korea1", "UniKS-UCS2-H", "D55CAE00"), "한글");
    assert_eq!(text("CNS1", "UniCNS-UTF32-H", "00004E2D00006587"), "中文");
    assert_eq!(text("Japan1", "UniJIS-UTF8-H", "41E7B8A6"), "A縦");
}

#[test]
fn legacy_cmaps_are_decoded() {
    assert_eq!(text("GB1", "GBK-EUC-H", "41D6D0CEC4"), "A中文");
    assert_eq!(text("CNS1", "ETen-B5-H", "A4A4A4E5"), "中文");
    assert_eq!(text("Korea1", "KSCms-UHC-H", "C7D1B1DB"), "한글");
    assert_eq!(text("Korea1", "KSC-EUC-H", "C7D1"), "한");
}

#[test]
fn char_boxes_follow_code_splitting() {
    // "A" is one byte and 中 two: two characters, each advancing 1 em.
    let pdf = cid_pdf("GB1", "GBK-EUC-H", &shown("41D6D0"));
    let chars = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_chars(1)
        .unwrap();
    let texts: Vec<&str> = chars.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, ["A", "中"]);
    assert!(
        (chars[1].origin[0] - 110.0).abs() < 0.01,
        "{:?}",
        chars[1].origin
    );
    assert!(!chars[0].vertical);
}

#[test]
fn vertical_variants_are_vertical() {
    let pdf = cid_pdf("GB1", "UniGB-UCS2-V", &shown("4E2D6587"));
    let chars = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_chars(1)
        .unwrap();
    assert_eq!(chars.len(), 2);
    assert!(chars.iter().all(|c| c.vertical));
    assert!(chars[1].origin[1] < chars[0].origin[1], "{chars:?}");
}

#[test]
fn identity_cids_are_not_code_points() {
    // CIDs 0x1000.. used to come out as Myanmar letters.
    for ordering in ["GB1", "CNS1", "Korea1"] {
        let t = text(ordering, "Identity-H", "100010011002");
        assert!(!t.contains('က'), "{ordering}: {t:?}");
    }
}

#[cfg(feature = "cjk-gb1")]
#[test]
fn gb1_identity_uses_cid_table() {
    assert_eq!(text("GB1", "Identity-H", "11CF0ED3"), "中文");
}

#[cfg(feature = "cjk-cns1")]
#[test]
fn cns1_identity_uses_cid_table() {
    assert_eq!(text("CNS1", "Identity-H", "029502D6"), "中文");
}

#[cfg(feature = "cjk-korea1")]
#[test]
fn korea1_identity_uses_cid_table() {
    assert_eq!(text("Korea1", "Identity-V", "0CE004D6"), "한글");
}

#[cfg(not(feature = "cjk-gb1"))]
#[test]
fn missing_table_is_reported() {
    let pdf = cid_pdf("GB1", "Identity-H", &shown("11CF0ED3"));
    let (runs, warnings) = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs_verbose(1)
        .unwrap();
    assert!(runs.iter().all(|r| r.text.trim().is_empty()), "{runs:?}");
    assert!(
        warnings.iter().any(|w| w.message.contains("cjk-gb1")),
        "{warnings:?}"
    );
}

/// [`cid_pdf`] with `/W` (and `/W2`) on the CIDFont, as `(CID, width)` pairs.
fn cid_pdf_widths(
    ordering: &str,
    encoding: &str,
    content: &[u8],
    w: &[(i64, i64)],
    w2: &[(i64, i64)],
) -> Vec<u8> {
    let mut doc = lopdf::Document::load_mem(&cid_pdf(ordering, encoding, content)).unwrap();
    let id = doc
        .objects
        .iter()
        .find(|(_, o)| {
            o.as_dict().is_ok_and(|d| {
                d.get(b"Subtype").ok() == Some(&Object::Name(b"CIDFontType0".to_vec()))
            })
        })
        .map(|(id, _)| *id)
        .unwrap();
    let to_array = |pairs: &[(i64, i64)], vertical: bool| -> Object {
        Object::Array(
            pairs
                .iter()
                .flat_map(|&(cid, width)| {
                    let entry = if vertical {
                        vec![width.into(), 500.into(), 880.into()]
                    } else {
                        vec![width.into()]
                    };
                    [Object::Integer(cid), Object::Array(entry)]
                })
                .collect(),
        )
    };
    let font = doc.get_object_mut(id).unwrap().as_dict_mut().unwrap();
    font.set("W", to_array(w, false));
    if !w2.is_empty() {
        font.set("W2", to_array(w2, true));
    }
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn origins(pdf: &[u8]) -> Vec<[f32; 2]> {
    Document::from_bytes(pdf)
        .unwrap()
        .extract_text_chars(1)
        .unwrap()
        .iter()
        .map(|c| c.origin)
        .collect()
}

fn assert_close(got: f32, want: f32, ctx: &str) {
    assert!((got - want).abs() < 0.01, "{ctx}: got {got}, want {want}");
}

#[test]
fn legacy_cmap_widths_are_looked_up_by_cid() {
    // Codes go through the CMap to Adobe CIDs before /W: GBK "A" is CID
    // 846, 中 CID 4559; Big Five 中 (A4A4) CID 661; UHC "A" CID 34.
    // Size 10 at x = 100: a 250-unit glyph moves the next origin 2.5 pt.
    let gbk = cid_pdf_widths(
        "GB1",
        "GBK-EUC-H",
        &shown("41D6D0CEC4"),
        &[(846, 250), (4559, 500)],
        &[],
    );
    let o = origins(&gbk);
    assert_eq!(o.len(), 3);
    assert_close(o[1][0], 102.5, "GBK second origin");
    assert_close(o[2][0], 107.5, "GBK third origin");

    let b5 = cid_pdf_widths("CNS1", "ETen-B5-H", &shown("A4A4A4E5"), &[(661, 500)], &[]);
    assert_close(origins(&b5)[1][0], 105.0, "Big Five second origin");

    let uhc = cid_pdf_widths("Korea1", "KSCms-UHC-H", &shown("41C7D1"), &[(34, 300)], &[]);
    assert_close(origins(&uhc)[1][0], 103.0, "UHC second origin");

    // ISO-2022 codes (GB-H) share the EUC CIDs: 中 is 0x5650.
    let gb = cid_pdf_widths("GB1", "GB-H", &shown("56504E44"), &[(4559, 500)], &[]);
    assert_close(origins(&gb)[1][0], 105.0, "GB-H second origin");
}

#[test]
fn legacy_cmap_vertical_advance_uses_w2_by_cid() {
    // GBK-EUC-V: 中 (CID 4559) advances 800 units down, so the next glyph
    // is 8 pt below instead of the default 10 pt.
    let pdf = cid_pdf_widths("GB1", "GBK-EUC-V", &shown("D6D0CEC4"), &[], &[(4559, -800)]);
    let o = origins(&pdf);
    assert_eq!(o.len(), 2);
    assert_close(o[0][1] - o[1][1], 8.0, "vertical advance");
}
