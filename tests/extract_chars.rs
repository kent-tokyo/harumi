//! Per-glyph boxes from `Document::extract_text_chars`.

use harumi::Document;
use harumi::lopdf::{Dictionary, Object, Stream, dictionary};

/// One-page PDF: `F1` is a WinAnsi Type1 font with explicit widths, `F2` an
/// Identity-V Type0 font mapping CID 1 → 日 and 2 → 本.
fn pdf(content: &str, page_extra: Dictionary) -> Vec<u8> {
    let mut doc = harumi::lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor", "FontName" => "Test",
        "Ascent" => 700, "Descent" => -300, "Flags" => 32,
        "FontBBox" => vec![0.into(), (-300).into(), 1000.into(), 700.into()],
    });
    // Widths from code 32: space 250, then A=500 B=600 C=700 D=800.
    let mut widths = vec![Object::Integer(250)];
    widths.extend((33..65).map(|_| Object::Integer(0)));
    widths.extend([500, 600, 700, 800].map(Object::Integer));
    let f1 = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Test",
        "Encoding" => "WinAnsiEncoding", "FirstChar" => 32, "LastChar" => 68,
        "Widths" => widths, "FontDescriptor" => descriptor,
    });
    let cjk_desc = doc.add_object(dictionary! {
        "Type" => "FontDescriptor", "FontName" => "TestCJK",
        "Ascent" => 880, "Descent" => -120, "Flags" => 4,
        "FontBBox" => vec![0.into(), (-120).into(), 1000.into(), 880.into()],
    });
    let cid = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "TestCJK",
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"), "Supplement" => 0,
        },
        "FontDescriptor" => cjk_desc, "DW" => 1000,
        "DW2" => vec![880.into(), (-1000).into()],
    });
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
        2 beginbfchar <0001> <65E5> <0002> <672C> endbfchar\n\
        endcmap CMapName currentdict /CMap defineresource pop end end";
    let to_unicode = doc.add_object(Stream::new(Dictionary::new(), cmap.to_vec()));
    let f2 = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "TestCJK",
        "Encoding" => "Identity-V", "DescendantFonts" => vec![cid.into()],
        "ToUnicode" => to_unicode,
    });
    let content = doc.add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
        "Contents" => content,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => f1, "F2" => f2 } },
    };
    for (k, v) in page_extra.into_iter() {
        page.set(k, v);
    }
    let page_id = doc.add_object(page);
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

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

#[test]
fn horizontal_glyphs_follow_widths_spacing_scaling_and_kerning() {
    // Tc 2, Tw 3, Tz 50; a TJ adjustment of -500 between "AB" and "C D".
    let bytes = pdf(
        "BT /F1 10 Tf 2 Tc 3 Tw 50 Tz 100 200 Td [(AB) -500 (C D)] TJ ET",
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let chars = doc.extract_text_chars(1).unwrap();
    let text: Vec<&str> = chars.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(text, ["A", "B", "C", " ", "D"]);
    // Origins: each glyph adds (w0 * 10 + Tc [+ Tw on space]) * 0.5.
    let xs: Vec<f32> = chars.iter().map(|c| c.origin[0]).collect();
    let expected = [100.0, 103.5, 110.0, 114.5, 118.25];
    for (x, e) in xs.iter().zip(expected) {
        assert!(close(*x, e), "{xs:?}");
    }
    assert!(chars.iter().all(|c| close(c.origin[1], 200.0)));
    // A: 5 pt glyph scaled to 2.5, em box from descent to ascent.
    let a = &chars[0];
    assert!(
        close(a.bbox[0], 100.0) && close(a.bbox[2], 2.5),
        "{:?}",
        a.bbox
    );
    assert!(
        close(a.bbox[1], 197.0) && close(a.bbox[3], 10.0),
        "{:?}",
        a.bbox
    );
    assert!(close(a.advance, 3.5));
    assert!(close(chars[3].advance, 3.75), "Tw applies to the space");
    assert_eq!(a.rotation_degrees, 0.0);
    assert!(!a.vertical);
    assert!(close(a.font_size, 10.0));
    // Glyphs point at their runs.
    let runs = doc.extract_text_runs(1).unwrap();
    assert_eq!(runs[chars[0].fragment].text, "AB");
    assert_eq!(runs[chars[4].fragment].text, "C D");
}

#[test]
fn rotated_text_matrix_rotates_the_quad() {
    // Text running straight up (Tm rotated 90° counter-clockwise).
    let bytes = pdf(
        "BT /F1 10 Tf 0 1 -1 0 300 100 Tm (AB) Tj ET",
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let chars = doc.extract_text_chars(1).unwrap();
    assert_eq!(chars.len(), 2);
    assert!(close(chars[1].origin[0], 300.0) && close(chars[1].origin[1], 105.0));
    assert!(close(chars[0].rotation_degrees, 90.0));
    // Box: x from 300 - ascent to 300 - descent, y over the advance.
    let b = chars[0].bbox;
    assert!(close(b[0], 293.0) && close(b[2], 10.0), "{b:?}");
    assert!(close(b[1], 100.0) && close(b[3], 5.0), "{b:?}");
}

#[test]
fn text_line_moves_follow_both_axes_of_tm() {
    let bytes = pdf(
        "BT /F1 10 Tf 0 2 -3 0 300 100 Tm (A) Tj \
         5 -2 Td (B) Tj 7 -4 TD (C) Tj T* (D) Tj ET",
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let chars = doc.extract_text_chars(1).unwrap();
    assert_eq!(chars.len(), 4);
    let runs = doc.extract_text_runs(1).unwrap();
    for (ch, [x, y]) in chars
        .iter()
        .zip([[300., 100.], [306., 110.], [318., 124.], [330., 124.]])
    {
        assert!(close(ch.origin[0], x) && close(ch.origin[1], y), "{ch:?}");
        let run = &runs[ch.fragment];
        assert_eq!([run.tm_lm_x, run.tm_lm_y], [Some(x), Some(y)]);
    }
}

#[test]
fn rotated_text_keeps_the_cursor_across_show_operators() {
    let bytes = pdf(
        "BT /F1 10 Tf 0 1 -1 0 300 100 Tm (A) Tj [(B) -500 (C)] TJ ET",
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let chars = doc.extract_text_chars(1).unwrap();
    let ys: Vec<_> = chars.iter().map(|c| c.origin[1]).collect();
    assert_eq!(ys, [100.0, 105.0, 116.0]);
    assert!(chars.iter().all(|c| close(c.origin[0], 300.0)));
}

#[test]
fn rotated_page_keeps_vertical_run_order() {
    // A clockwise page rotation makes the horizontal text advance downward.
    // TD continues the column after the first two glyphs.
    let bytes = pdf(
        "BT /F1 10 Tf 1 0 0 1 100 350 Tm (AB) Tj 11 0 TD (C) Tj ET",
        dictionary! { "Rotate" => 90 },
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(doc.extract_text_ordered(1).unwrap(), "ABC");
    let chars = doc.extract_text_chars(1).unwrap();
    let runs = doc.extract_text_runs(1).unwrap();
    assert_eq!(runs[0].rotation_degrees, chars[0].rotation_degrees);
}

#[test]
fn vertical_glyphs_advance_down_with_w2_and_tj() {
    let bytes = pdf(
        "BT /F2 20 Tf 300 500 Td <00010002> Tj ET BT /F2 20 Tf 200 500 Td [<0001> 500 <0002>] TJ ET",
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let chars = doc.extract_text_chars(1).unwrap();
    let text: String = chars.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(text, "日本日本");
    assert!(chars.iter().all(|c| c.vertical));
    assert!(close(chars[0].origin[1], 500.0) && close(chars[1].origin[1], 480.0));
    assert!(close(chars[1].origin[0], 300.0));
    // Box centred on the vertical origin: x ±10, y from origin - 1 em to it.
    let b = chars[0].bbox;
    assert!(close(b[0], 290.0) && close(b[2], 20.0), "{b:?}");
    assert!(close(b[1], 480.0) && close(b[3], 20.0), "{b:?}");
    assert!(close(chars[0].advance, 20.0));
    assert!(close(chars[0].rotation_degrees, 270.0));
    // TJ: +500 moves 10 pt further down in vertical mode.
    assert!(close(chars[2].origin[1], 500.0));
    assert!(close(chars[3].origin[1], 470.0), "{:?}", chars[3].origin);
    assert!(close(chars[3].origin[0], 200.0));
}

#[test]
fn page_rotation_and_cropbox_are_normalized() {
    let bytes = pdf(
        "BT /F1 10 Tf 100 200 Td (A) Tj ET",
        dictionary! {
            "CropBox" => vec![50.into(), 0.into(), 600.into(), 800.into()],
            "Rotate" => 90,
        },
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(doc.page_size(1).unwrap(), (800.0, 550.0));
    let c = &doc.extract_text_chars(1).unwrap()[0];
    // (x, y) → (y, 550 - (x - 50)).
    assert!(
        close(c.origin[0], 200.0) && close(c.origin[1], 500.0),
        "{:?}",
        c.origin
    );
    assert!(close(c.rotation_degrees, 270.0));
    let b = c.bbox;
    assert!(close(b[0], 197.0) && close(b[1], 495.0), "{b:?}");
    assert!(close(b[2], 10.0) && close(b[3], 5.0), "{b:?}");
    let tl = c.bbox_top_left(550.0);
    assert!(close(tl[1], 550.0 - 500.0), "{tl:?}");
}

#[cfg(feature = "render")]
#[test]
fn boxes_cover_the_rendered_glyphs() {
    use harumi::RenderOptions;
    let mut doc = Document::new((300.0, 200.0)).unwrap();
    let font = doc
        .embed_font(include_bytes!("fixtures/NotoSansJP-Regular.ttf"))
        .unwrap();
    doc.page(1)
        .unwrap()
        .add_text(
            "Typing 日本語 fi",
            font,
            [20.0, 100.0],
            24.0,
            [0.0, 0.0, 0.0],
        )
        .unwrap();
    let doc = Document::from_bytes(&doc.save_to_bytes().unwrap()).unwrap();
    let chars = doc.extract_text_chars(1).unwrap();
    let page = doc.render_page(1, &RenderOptions::new()).unwrap();
    let (_, h) = doc.page_size(1).unwrap();
    let boxes: Vec<[f32; 4]> = chars.iter().map(|c| c.bbox_top_left(h)).collect();
    for y in 0..page.height {
        for x in 0..page.width {
            let i = y as usize * page.stride + x as usize * 4;
            if page.data[i] > 128 {
                continue;
            }
            // Every inked pixel lies in some glyph box, within one pixel.
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            assert!(
                boxes.iter().any(|b| fx >= b[0] - 1.0
                    && fx <= b[0] + b[2] + 1.0
                    && fy >= b[1] - 1.0
                    && fy <= b[1] + b[3] + 1.0),
                "ink at ({x}, {y}) outside every box"
            );
        }
    }
    // And every non-space glyph box holds ink.
    for (c, b) in chars.iter().zip(&boxes) {
        if c.text.trim().is_empty() {
            continue;
        }
        let ink = (b[1] as u32..(b[1] + b[3]) as u32)
            .flat_map(|y| (b[0] as u32..(b[0] + b[2]) as u32).map(move |x| (x, y)))
            .filter(|&(x, y)| page.data[y as usize * page.stride + x as usize * 4] < 128)
            .count();
        assert!(ink > 0, "no ink in the box of {:?}", c.text);
    }
}
