//! `Q` restores the text state that `q` saved, so text after it may rely on a
//! font set before `q` (Microsoft Word writes table cells like this).

use harumi::Document;
use lopdf::{Object, Stream, dictionary};

/// F1 is a two-byte font in which <0041> is "あ"; F2 is a WinAnsi font.
fn pdf_with_content(content: &str) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
        1 beginbfchar <0041> <3042> endbfchar\n\
        endcmap CMapName currentdict /CMap defineresource pop end end\n";
    let cmap = doc.add_object(Stream::new(dictionary! {}, cmap.into()));
    let descendant = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "Wide", "DW" => 1000,
    });
    let wide = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Wide",
        "Encoding" => "Identity-H", "ToUnicode" => cmap,
        "DescendantFonts" => vec![descendant.into()],
    });
    let narrow = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "Narrow",
        "Encoding" => "WinAnsiEncoding", "FirstChar" => 0, "LastChar" => 255,
        "Widths" => vec![Object::Integer(500); 256],
    });
    let content = doc.add_object(Stream::new(dictionary! {}, content.into()));
    let pages = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => wide, "F2" => narrow } },
    });
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn text_after_a_restore_uses_the_font_set_before_the_save() {
    let pdf = pdf_with_content(
        "BT /F2 10 Tf 1 0 0 1 50 700 Tm (1) Tj ET\n\
         q BT /F1 20 Tf 1 0 0 1 50 650 Tm <0041> Tj ET Q\n\
         q BT 1 0 0 1 50 600 Tm (64-17-5) Tj ET Q",
    );
    let runs = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let texts: Vec<_> = runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(texts, ["1", "あ", "64-17-5"]);
    assert_eq!(
        (runs[2].font_name.as_str(), runs[2].font_size),
        ("F2", 10.0)
    );
}

#[test]
fn a_restore_brings_back_the_colour_spacing_and_render_mode() {
    let pdf = pdf_with_content(
        "/F2 10 Tf 1 0 0 rg q 0 0 1 rg 5 Tc 50 Tz 3 Tr BT 50 700 Td (ab) Tj ET Q\n\
         BT 50 600 Td (ab) Tj ET",
    );
    let runs = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    assert_eq!(runs[0].color, [0.0, 0.0, 1.0]);
    assert!(runs[0].invisible);
    assert_eq!(runs[1].color, [1.0, 0.0, 0.0]);
    assert!(!runs[1].invisible);
    assert!((runs[1].width - 10.0).abs() < 0.01, "{}", runs[1].width);
}
