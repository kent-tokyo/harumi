//! Fonts without a usable `/ToUnicode` whose text follows from their encoding.

use lopdf::{Dictionary, Document as Pdf, Object, Stream, StringFormat, dictionary};

/// The text of a one-page PDF that shows `codes` in the font `add_font` makes.
fn shown(codes: &[u8], add_font: impl FnOnce(&mut Pdf) -> Dictionary) -> String {
    let mut pdf = Pdf::with_version("1.7");
    let pages = pdf.new_object_id();
    let font = add_font(&mut pdf);
    let font = pdf.add_object(font);
    let show = Object::String(codes.to_vec(), StringFormat::Hexadecimal);
    let content = lopdf::content::Content {
        operations: vec![
            lopdf::content::Operation::new("BT", vec![]),
            lopdf::content::Operation::new("Tf", vec!["F1".into(), 12.into()]),
            lopdf::content::Operation::new("Td", vec![20.into(), 100.into()]),
            lopdf::content::Operation::new("Tj", vec![show]),
            lopdf::content::Operation::new("ET", vec![]),
        ],
    };
    let content = pdf.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
    let page = pdf.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    });
    pdf.objects.insert(
        pages,
        Object::Dictionary(
            dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 },
        ),
    );
    let catalog = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();
    harumi::Document::from_bytes(&bytes)
        .unwrap()
        .extract_text(1)
        .unwrap()
}

fn type0(pdf: &mut Pdf, base: &str, encoding: Object) -> Dictionary {
    let cid = pdf.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => base,
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0,
        },
    });
    dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => base,
        "Encoding" => encoding, "DescendantFonts" => vec![cid.into()],
    }
}

#[test]
fn zapf_dingbats_and_symbol_use_their_built_in_encodings() {
    let simple = |base: &'static str| move |_: &mut Pdf| dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => base };
    assert_eq!(shown(b"!4", simple("ZapfDingbats")), "✁✔");
    assert_eq!(shown(b"abp", simple("Symbol")), "αβπ");
}

#[test]
fn chinese_named_truetype_strings_are_gbk() {
    // 宋体 and 目录, both in GBK bytes.
    let text = shown(b"\xC4\xBF\xC2\xBC", |_| {
        dictionary! {
            "Type" => "Font", "Subtype" => "TrueType",
            "BaseFont" => Object::Name(b"\xCB\xCE\xCC\xE5".to_vec()),
            "Encoding" => "WinAnsiEncoding",
        }
    });
    assert_eq!(text, "目录");
}

#[test]
fn non_embedded_arial_identity_glyphs_follow_the_windows_order() {
    // Arial glyph ids 36 and 37 are "A" and "B".
    let text = shown(&[0, 36, 0, 37], |pdf| {
        type0(pdf, "ArialMT", "Identity-H".into())
    });
    assert_eq!(text, "AB");
}

#[test]
fn an_embedded_utf8_cmap_reads_codes_of_several_lengths() {
    let text = shown("a中".as_bytes(), |pdf| {
        let cmap = pdf.add_object(Stream::new(
            dictionary! { "Type" => "CMap" },
            b"2 begincodespacerange <00> <7F> <E08080> <EFBFBF> endcodespacerange\n\
              2 begincidchar <61> 1 <E4B8AD> 2 endcidchar"
                .to_vec(),
        ));
        let to_unicode = pdf.add_object(Stream::new(
            dictionary! {},
            b"2 beginbfchar <61> <0061> <E4B8AD> <4E2D> endbfchar".to_vec(),
        ));
        let mut font = type0(pdf, "Custom", cmap.into());
        font.set("ToUnicode", to_unicode);
        font
    });
    assert_eq!(text, "a中");
}
