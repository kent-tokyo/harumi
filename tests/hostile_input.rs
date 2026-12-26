//! Crafted files that used to crash, hang or exhaust memory.

use harumi::Document;

/// A one-page PDF with `objects` added as `1 0 obj` and so on.
fn pdf(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict}/Length {}>>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Catalog, page tree, page, content and font, then `extra` as objects 6…
fn page(catalog: &str, resources: &str, content: &str, font: &str, extra: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objects = vec![
        format!("<</Type/Catalog/Pages 2 0 R{catalog}>>").into_bytes(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
        format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 300]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>{resources}>>>>").into_bytes(),
        stream("", content.as_bytes()),
        font.as_bytes().to_vec(),
    ];
    objects.extend(extra);
    pdf(&objects)
}

const HELVETICA: &str = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>";
const TEXT: &str = "BT /F1 12 Tf 10 100 Td (abc) Tj ET";

fn extract(bytes: &[u8]) -> usize {
    let doc = Document::from_bytes(bytes).expect("load");
    doc.extract_text_runs(1).expect("extract").len()
}

#[test]
fn huge_width_ranges_are_bounded() {
    let font = "<</Type/Font/Subtype/Type0/BaseFont/X/Encoding/Identity-H/DescendantFonts[6 0 R]>>";
    for widths in [
        "/W[0 9223372036854775807 500]",
        "/W[0 4000000000 500]",
        "/DW2[880 -1000]/W2[0 4000000000 1 1 1 1]",
    ] {
        let cid = format!("<</Type/Font/Subtype/CIDFontType2/BaseFont/X{widths}>>");
        extract(&page("", "", TEXT, font, vec![cid.into_bytes()]));
    }
}

#[test]
fn hostile_to_unicode_cmaps_are_bounded() {
    let font = "<</Type/Font/Subtype/Type1/BaseFont/X/ToUnicode 6 0 R>>";
    let non_ascii = "1 beginbfchar\n<41> <aaああ>\nendbfchar\n".to_string();
    let repeated = format!(
        "1 beginbfrange\n{}endbfrange\n",
        "<0000> <FFFF> <0041>\n".repeat(20_000)
    );
    for cmap in [non_ascii, repeated] {
        extract(&page("", "", TEXT, font, vec![stream("", cmap.as_bytes())]));
    }
}

#[test]
fn parent_cycle_ends() {
    let bytes = pdf(&[
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1/Parent 2 0 R>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/Contents 4 0 R>>".to_vec(),
        stream("", TEXT.as_bytes()),
    ]);
    extract(&bytes);
    let doc = Document::from_bytes(&bytes).expect("load");
    let _ = doc.structure_audit();
}

#[test]
fn cyclic_fields_and_outlines_end() {
    let field = b"<</T(a)/FT/Tx/Kids[6 0 R 6 0 R]/Parent 6 0 R>>".to_vec();
    let bytes = page(
        "/AcroForm<</Fields[6 0 R]>>",
        "",
        TEXT,
        HELVETICA,
        vec![field],
    );
    let mut doc = Document::from_bytes(&bytes).expect("load");
    let _ = doc.form_fields();
    let _ = doc.fill_form(&[("a", "b")]);

    let outlines = vec![
        b"<</First 7 0 R/Last 7 0 R/Count 1>>".to_vec(),
        b"<</Title(a)/First 7 0 R/Next 7 0 R/Parent 6 0 R>>".to_vec(),
    ];
    let bytes = page("/Outlines 6 0 R", "", TEXT, HELVETICA, outlines);
    let doc = Document::from_bytes(&bytes).expect("load");
    let _ = doc.structure_audit();
    let _ = doc.outline();
}

#[test]
fn form_fan_out_is_bounded() {
    // Eight levels of forms, each drawing ten more: 10^8 invocations.
    let calls = (0..10).map(|i| format!("/X{i} Do ")).collect::<String>();
    let names = |id: usize| {
        (0..10)
            .map(|i| format!("/X{i} {id} 0 R"))
            .collect::<String>()
    };
    let forms = (0..8)
        .map(|level| {
            let dict = format!(
                "/Type/XObject/Subtype/Form/BBox[0 0 9 9]/Resources<</XObject<<{}>>>>",
                if level == 7 {
                    String::new()
                } else {
                    names(7 + level)
                }
            );
            stream(&dict, if level == 7 { b"" } else { calls.as_bytes() })
        })
        .collect();
    let resources = format!("/XObject<<{}>>", names(6));
    extract(&page("", &resources, &calls, HELVETICA, forms));
}

#[test]
fn decompression_bomb_is_rejected() {
    // 300 MiB of spaces, past the 256 MiB limit.
    let bomb = miniz_oxide::deflate::compress_to_vec_zlib(&vec![b' '; 300 << 20], 1);
    let cmap = stream("/Filter/FlateDecode", &bomb);
    let font = "<</Type/Font/Subtype/Type1/BaseFont/X/ToUnicode 6 0 R>>";
    extract(&page("", "", TEXT, font, vec![cmap]));
}

#[cfg(feature = "flow")]
#[test]
fn deeply_nested_html_and_huge_spans_do_not_crash() {
    use harumi::flow::html::{HtmlRenderOptions, render_html_to_pdf};
    let options = || HtmlRenderOptions {
        font_bytes: include_bytes!("fixtures/NotoSansJP-Regular.ttf").to_vec(),
        ..Default::default()
    };
    let deep = format!("{}x{}", "<div>".repeat(200_000), "</div>".repeat(200_000));
    render_html_to_pdf(&deep, options()).expect("deep HTML");
    let inline = format!(
        "<p>{}x{}</p>",
        "<b>".repeat(200_000),
        "</b>".repeat(200_000)
    );
    render_html_to_pdf(&inline, options()).expect("deep inline HTML");
    let span = "<table><tr><td colspan=\"4000000000\">a</td></tr></table>";
    render_html_to_pdf(span, options()).expect("huge colspan");
}

#[cfg(feature = "svg")]
#[test]
fn deeply_nested_svg_is_rejected() {
    let svg = format!(
        "<svg width=\"9\" height=\"9\">{}{}</svg>",
        "<g>".repeat(100_000),
        "</g>".repeat(100_000)
    );
    assert!(harumi::svg_to_pdf(svg.as_bytes(), &[]).is_err());
}

#[cfg(feature = "image")]
#[test]
fn impossible_image_size_is_an_error() {
    let image = stream(
        "/Type/XObject/Subtype/Image/Width -1/Height -1/ColorSpace/DeviceRGB/BitsPerComponent 8",
        b"x",
    );
    let resources = "/XObject<</I 6 0 R>>";
    let bytes = page("", resources, "q /I Do Q", HELVETICA, vec![image]);
    let doc = Document::from_bytes(&bytes).expect("load");
    assert!(doc.extract_page_image(1).is_err());
}

/// A page drawing the image object `dict` with `data`.
fn image_page(dict: &str, data: &[u8]) -> Vec<u8> {
    page(
        "",
        "/XObject<</X 6 0 R>>",
        "1 0 0 1 10 10 cm /X Do",
        HELVETICA,
        vec![stream(&format!("/Type/XObject/Subtype/Image{dict}"), data)],
    )
}

#[cfg(feature = "image")]
#[test]
fn huge_ccitt_columns_are_refused() {
    for columns in ["4294967295", "9223372036854775807", "-1", "4000000"] {
        let dict = format!(
            "/Width 8192/Height 8192/BitsPerComponent 1/ColorSpace/DeviceGray\
             /Filter/CCITTFaxDecode/DecodeParms<</K -1/Columns {columns}>>"
        );
        let doc = Document::from_bytes(&image_page(&dict, b"abcdefgh")).unwrap();
        assert!(doc.extract_page_images(1).is_err(), "{columns}");
    }
}

#[cfg(all(feature = "image", feature = "jbig2"))]
#[test]
fn jbig2_pages_far_larger_than_their_image_are_refused() {
    // Page information segment: 16384 x 16383.
    let mut data = vec![0, 0, 0, 0, 0x30, 0, 1, 0, 0, 0, 19];
    data.extend(16384u32.to_be_bytes());
    data.extend(16383u32.to_be_bytes());
    data.extend([0; 11]);
    let dict = "/Width 1/Height 1/BitsPerComponent 1/ColorSpace/DeviceGray/Filter/JBIG2Decode";
    let doc = Document::from_bytes(&image_page(dict, &data)).unwrap();
    assert!(doc.extract_page_images(1).is_err());
}

#[test]
fn sanitize_follows_long_action_chains_and_direct_dictionaries() {
    let mut extra = Vec::new();
    for i in 0..70 {
        extra.push(format!("<</S/GoTo/D[3 0 R/Fit]/Next {} 0 R>>", i + 7).into_bytes());
    }
    extra.push(b"<</S/JavaScript/JS(CHAINED)>>".to_vec());
    let catalog = "/OpenAction 6 0 R/Outlines<</First<</Title(x)/A<</S/JavaScript/JS(NESTED)>>>>>>";
    let mut doc = Document::from_bytes(&page(catalog, "", "", HELVETICA, extra)).unwrap();
    doc.sanitize().unwrap();
    let out = doc.save_to_bytes().unwrap();
    let text = String::from_utf8_lossy(&out);
    assert!(!text.contains("CHAINED") && !text.contains("NESTED"));
    assert!(!text.contains("/OpenAction"));
}

#[cfg(feature = "render")]
#[test]
fn extreme_image_reduction_does_not_overflow() {
    let mut data = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut data, &vec![255u8; 8192 * 4096]).unwrap();
    let dict =
        "/Width 8192/Height 4096/BitsPerComponent 8/ColorSpace/DeviceGray/Filter/FlateDecode";
    let doc = Document::from_bytes(&image_page(dict, &data.finish().unwrap())).unwrap();
    doc.render_page(1, &harumi::RenderOptions::default())
        .unwrap();
}
