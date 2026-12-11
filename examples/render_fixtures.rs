//! Write the vector-graphics fixtures used to compare `render_page` with
//! Poppler in CI.
//!
//! Usage: cargo run --example render_fixtures -- <output-dir> [<cjk-font.ttf>]
//!
//! With a font, also writes Japanese text fixtures (horizontal and vertical
//! with ruby) that embed it as a CIDFontType2 font, and a Type3 fixture.

use lopdf::{Dictionary, Document, Object, Stream, dictionary};

struct Fixture {
    name: &'static str,
    media_box: [f32; 4],
    crop_box: Option<[f32; 4]>,
    rotate: i64,
    content: &'static str,
}

const SHAPES: &str = "
0.9 g 20 20 260 160 re f
1 0 0 rg 40 40 80 60 re f
0 0 1 RG 6 w 1 J 1 j 150 40 m 260 100 l 150 120 l S
0 0.6 0 rg 0 0 0 RG 2 w
200 150 m 230 150 250 170 250 190 c 220 190 l 200 190 200 170 200 150 c b
0.5 G 3 w [9 4] 0 d 30 150 m 180 150 l S [] 0 d
0 1 1 0 k 40 110 40 25 re f
1 0 1 0 K 2 w 100 110 40 25 re S
0.2 0.2 0.2 rg 230 40 m 270 40 l 270 80 l 230 80 l h 240 50 m 260 50 l 260 70 l 240 70 l h f*
";

const CLIP_AND_ALPHA: &str = "
q 50 50 200 100 re W n
0 0 1 rg 0 0 300 200 re f
Q
q 1 0 0 rg /Half gs 100 20 120 120 re f Q
q 0 0.5 0 rg 1 0 0 1 150 100 cm 0.7071 0.7071 -0.7071 0.7071 0 0 cm -30 -30 60 60 re f Q
q 20 20 m 80 20 l 50 70 l h W n 1 1 0 rg 0 0 300 200 re f Q
";

const SHADINGS: &str = "
q 20 20 120 160 re W n /Axial sh Q
q /Pattern cs /RadialPat scn 160 20 120 160 re f Q
";

const FORMS: &str = "
q 1 0 0 1 20 20 cm /Box Do Q
q 2 0 0 2 120 20 cm /Box Do Q
q /Pattern cs /Checker scn 20 120 260 60 re f Q
";

const SEPARATION: &str = "
/Spot cs 1 sc 20 20 120 160 re f
/Spot cs 0.4 sc 160 20 120 160 re f
";

const ROTATED: &str = "
0.8 g 0 0 300 200 re f
1 0 0 rg 10 10 50 30 re f
0 0 1 rg 240 160 50 30 re f
";

const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "shapes",
        media_box: [0.0, 0.0, 300.0, 200.0],
        crop_box: None,
        rotate: 0,
        content: SHAPES,
    },
    Fixture {
        name: "clip_alpha",
        media_box: [0.0, 0.0, 300.0, 200.0],
        crop_box: None,
        rotate: 0,
        content: CLIP_AND_ALPHA,
    },
    Fixture {
        name: "shadings",
        media_box: [0.0, 0.0, 300.0, 200.0],
        crop_box: None,
        rotate: 0,
        content: SHADINGS,
    },
    Fixture {
        name: "forms_patterns",
        media_box: [0.0, 0.0, 300.0, 200.0],
        crop_box: None,
        rotate: 0,
        content: FORMS,
    },
    Fixture {
        name: "separation",
        media_box: [0.0, 0.0, 300.0, 200.0],
        crop_box: None,
        rotate: 0,
        content: SEPARATION,
    },
    Fixture {
        name: "rotate90_crop",
        media_box: [0.0, 0.0, 300.0, 200.0],
        crop_box: Some([0.0, 0.0, 300.0, 200.0]),
        rotate: 90,
        content: ROTATED,
    },
    Fixture {
        name: "rotate270",
        media_box: [0.0, 0.0, 300.0, 200.0],
        crop_box: None,
        rotate: 270,
        content: ROTATED,
    },
];

fn exp_fn(c0: Vec<f32>, c1: Vec<f32>) -> Object {
    Object::Dictionary(dictionary! {
        "FunctionType" => 2,
        "Domain" => vec![0.into(), 1.into()],
        "C0" => c0.into_iter().map(|v| Object::Real(v.into())).collect::<Vec<_>>(),
        "C1" => c1.into_iter().map(|v| Object::Real(v.into())).collect::<Vec<_>>(),
        "N" => 1,
    })
}

fn resources(doc: &mut Document) -> Dictionary {
    let axial = doc.add_object(dictionary! {
        "ShadingType" => 2,
        "ColorSpace" => "DeviceRGB",
        "Coords" => vec![20.into(), 0.into(), 140.into(), 0.into()],
        "Function" => exp_fn(vec![1.0, 0.0, 0.0], vec![0.0, 0.0, 1.0]),
        "Extend" => vec![true.into(), true.into()],
    });
    let radial = doc.add_object(dictionary! {
        "ShadingType" => 3,
        "ColorSpace" => "DeviceRGB",
        "Coords" => vec![220.into(), 100.into(), 0.into(), 220.into(), 100.into(), 70.into()],
        "Function" => exp_fn(vec![1.0, 1.0, 0.0], vec![0.0, 0.5, 0.0]),
        "Extend" => vec![false.into(), true.into()],
    });
    let radial_pat = doc.add_object(dictionary! {
        "Type" => "Pattern",
        "PatternType" => 2,
        "Shading" => radial,
    });
    let box_form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 50.into(), 50.into()],
            "Resources" => Dictionary::new(),
        },
        b"0 0 1 rg 0 0 50 50 re f 1 1 0 rg 10 10 30 30 re f 1 0 0 RG 4 w 0 0 m 80 80 l S".to_vec(),
    ));
    let checker = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "Pattern",
            "PatternType" => 1,
            "PaintType" => 1,
            "TilingType" => 1,
            "BBox" => vec![0.into(), 0.into(), 20.into(), 20.into()],
            "XStep" => 20,
            "YStep" => 20,
            "Resources" => Dictionary::new(),
        },
        b"0 0 0 rg 0 0 10 10 re f 10 10 10 10 re f 0 0.6 0.9 rg 10 0 10 10 re f".to_vec(),
    ));
    let half = doc.add_object(dictionary! { "Type" => "ExtGState", "ca" => 0.5, "CA" => 0.5 });
    let spot = Object::Array(vec![
        "Separation".into(),
        "Orange".into(),
        "DeviceCMYK".into(),
        exp_fn(vec![0.0, 0.0, 0.0, 0.0], vec![0.0, 0.5, 1.0, 0.0]),
    ]);
    dictionary! {
        "Shading" => dictionary! { "Axial" => axial },
        "Pattern" => dictionary! { "RadialPat" => radial_pat, "Checker" => checker },
        "XObject" => dictionary! { "Box" => box_form },
        "ExtGState" => dictionary! { "Half" => half },
        "ColorSpace" => dictionary! { "Spot" => spot },
    }
}

fn build(f: &Fixture) -> Document {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let res = resources(&mut doc);
    let content = doc.add_object(Stream::new(
        Dictionary::new(),
        f.content.as_bytes().to_vec(),
    ));
    let mb = |b: [f32; 4]| {
        b.iter()
            .map(|&v| Object::Real(f64::from(v)))
            .collect::<Vec<_>>()
    };
    let mut page = dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => mb(f.media_box),
        "Contents" => content,
        "Resources" => res,
    };
    if let Some(cb) = f.crop_box {
        page.set("CropBox", mb(cb));
    }
    if f.rotate != 0 {
        page.set("Rotate", f.rotate);
    }
    let page_id = doc.add_object(page);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc
}

/// Page with a single content stream and resources built by `res`.
fn page_doc(
    media: [f32; 4],
    content: Vec<u8>,
    res: impl FnOnce(&mut Document) -> Dictionary,
) -> Document {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let resources = res(&mut doc);
    let content = doc.add_object(Stream::new(Dictionary::new(), content));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => media.iter().map(|&v| Object::Real(f64::from(v))).collect::<Vec<_>>(),
        "Contents" => content,
        "Resources" => resources,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc
}

/// A Type0 / CIDFontType2 font embedding `font` with Identity-H or -V.
fn cid_font(doc: &mut Document, font: &[u8], vertical: bool) -> lopdf::ObjectId {
    let file = doc.add_object(Stream::new(
        dictionary! { "Length1" => font.len() as i64 },
        font.to_vec(),
    ));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => "NotoSansJP-Regular",
        "Flags" => 4,
        "FontBBox" => vec![0.into(), (-120).into(), 1000.into(), 880.into()],
        "ItalicAngle" => 0,
        "Ascent" => 880,
        "Descent" => -120,
        "CapHeight" => 733,
        "StemV" => 80,
        "FontFile2" => file,
    });
    let cid = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "CIDFontType2",
        "BaseFont" => "NotoSansJP-Regular",
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"),
            "Supplement" => 0,
        },
        "FontDescriptor" => descriptor,
        "DW" => 1000,
        "CIDToGIDMap" => "Identity",
    });
    doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => "NotoSansJP-Regular",
        "Encoding" => if vertical { "Identity-V" } else { "Identity-H" },
        "DescendantFonts" => vec![cid.into()],
    })
}

/// Hex string of glyph ids for `text` in `font`.
fn gids(font: &[u8], text: &str) -> String {
    use skrifa::MetadataProvider;
    let f = skrifa::FontRef::new(font).expect("font");
    let map = f.charmap();
    let mut s = String::from("<");
    for ch in text.chars() {
        let g = map.map(ch).map(|g| g.to_u32()).unwrap_or(0);
        s.push_str(&format!("{g:04X}"));
    }
    s.push('>');
    s
}

fn text_fixtures(dir: &str, font: &[u8]) {
    // Horizontal Japanese text with Latin, spacing and a stroked line.
    let content = format!(
        "BT /F1 24 Tf 20 150 Td {} Tj 0 -40 Td 2 Tc {} Tj ET \
         BT /F1 18 Tf 1 0 0 rg 20 60 Td 1 Tr 0.5 w {} Tj ET \
         BT /F1 14 Tf 20 25 Td [{} -500 {}] TJ ET",
        gids(font, "日本語のテキスト表示"),
        gids(font, "字間を広げた行"),
        gids(font, "Outline 縁取り"),
        gids(font, "カーニング"),
        gids(font, "調整")
    );
    let font_vec = font.to_vec();
    let mut doc = page_doc([0.0, 0.0, 300.0, 200.0], content.into_bytes(), |d| {
        let f = cid_font(d, &font_vec, false);
        dictionary! { "Font" => dictionary! { "F1" => f } }
    });
    doc.save(format!("{dir}/text_horizontal.pdf"))
        .expect("save");

    // Vertical Japanese with ruby set beside the base text.
    let content = format!(
        "BT /V1 24 Tf 250 260 Td {} Tj ET \
         BT /V1 10 Tf 272 236 Td {} Tj ET \
         BT /V1 24 Tf 200 260 Td {} Tj ET \
         BT /V1 24 Tf 150 260 Td 4 Tc {} Tj ET",
        gids(font, "縦書きの本文。"),
        gids(font, "ほんぶん"),
        gids(font, "「ルビ」付き、"),
        gids(font, "字間を空ける"),
    );
    let mut doc = page_doc([0.0, 0.0, 300.0, 300.0], content.into_bytes(), |d| {
        let f = cid_font(d, &font_vec, true);
        dictionary! { "Font" => dictionary! { "V1" => f } }
    });
    doc.save(format!("{dir}/text_vertical.pdf")).expect("save");
}

/// A Type3 font with two glyph procedures, shown with Tj.
fn type3_fixture(dir: &str) {
    let content =
        b"BT /T3 40 Tf 20 60 Td (abab) Tj ET BT /T3 20 Tf 0 0 1 rg 20 20 Td 3 Tc (ba) Tj ET"
            .to_vec();
    let mut doc = page_doc([0.0, 0.0, 300.0, 120.0], content, |d| {
        let square = d.add_object(Stream::new(
            Dictionary::new(),
            b"1000 0 0 0 800 800 d1 0 0 800 800 re f".to_vec(),
        ));
        let triangle = d.add_object(Stream::new(
            Dictionary::new(),
            b"1000 0 0 0 800 800 d1 0 0 m 800 0 l 400 800 l h f".to_vec(),
        ));
        let font = d.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type3",
            "FontBBox" => vec![0.into(), 0.into(), 800.into(), 800.into()],
            "FontMatrix" => vec![0.001.into(), 0.into(), 0.into(), 0.001.into(), 0.into(), 0.into()],
            "CharProcs" => dictionary! { "sq" => square, "tri" => triangle },
            "Encoding" => dictionary! {
                "Type" => "Encoding",
                "Differences" => vec![97.into(), "sq".into(), "tri".into()],
            },
            "FirstChar" => 97,
            "LastChar" => 98,
            "Widths" => vec![1000.into(), 1000.into()],
        });
        dictionary! { "Font" => dictionary! { "T3" => font } }
    });
    doc.save(format!("{dir}/type3.pdf")).expect("save");
}

/// Raw (unfiltered) images: RGB gradient, 16-bit grey, CMYK with /Decode,
/// indexed 2-bit, an RGB image with a soft mask, a stencil mask, an
/// upscaled 4x4 image without /Interpolate and an inline image.
fn image_fixture(dir: &str) {
    fn img(dict: Dictionary, data: Vec<u8>) -> Stream {
        let mut d = dictionary! { "Type" => "XObject", "Subtype" => "Image" };
        for (k, v) in dict.into_iter() {
            d.set(k, v);
        }
        Stream::new(d, data)
    }
    let n = 64u32;
    let mut rgb = Vec::new();
    let mut grey16 = Vec::new();
    let mut cmyk = Vec::new();
    let mut alpha = Vec::new();
    let mut stencil = Vec::new();
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x * 255 / (n - 1), y * 255 / (n - 1));
            rgb.extend_from_slice(&[fx as u8, fy as u8, 160]);
            let g = (x * 65535 / (n - 1)) as u16;
            grey16.extend_from_slice(&g.to_be_bytes());
            cmyk.extend_from_slice(&[fx as u8, 0, fy as u8, 0]);
            let (dx, dy) = (x as i32 - 32, y as i32 - 32);
            alpha.push(255u8.saturating_sub(((dx * dx + dy * dy) * 255 / 1024).min(255) as u8));
        }
        let mut row = vec![0u8; (n / 8) as usize];
        for x in 0..n {
            if (x / 8 + y / 8) % 2 == 0 {
                row[(x / 8) as usize] |= 0x80 >> (x % 8);
            }
        }
        stencil.extend_from_slice(&row);
    }
    let mut indexed = Vec::new();
    for y in 0..16u32 {
        for x in 0..4u32 {
            let _ = y;
            indexed.push(
                ((x % 4) << 6 | ((x + 1) % 4) << 4 | ((x + 2) % 4) << 2 | ((x + 3) % 4)) as u8,
            );
        }
    }
    let small = vec![
        255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 0, 255, 255, 255, 0,
        255, 128, 128, 128, 255, 128, 0, 0, 128, 128, 128, 0, 128, 64, 64, 64, 200, 200, 200, 30,
        90, 150, 150, 90, 30,
    ];
    let content = b"0.85 g 0 0 400 300 re f
q 80 0 0 80 10 210 cm /Rgb Do Q
q 80 0 0 80 110 210 cm /Grey16 Do Q
q 80 0 0 80 210 210 cm /Cmyk Do Q
q 80 0 0 80 310 210 cm /Indexed Do Q
q 80 0 0 80 10 110 cm /Soft Do Q
q 0.8 0 0.1 rg 80 0 0 80 110 110 cm /Stencil Do Q
q 80 0 0 80 210 110 cm /Small Do Q
q 80 0 0 80 310 110 cm BI /W 2 /H 2 /CS /RGB /BPC 8 ID \xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\xff EI Q
"
    .to_vec();
    let mut doc = page_doc([0.0, 0.0, 400.0, 300.0], content, |doc| {
        let wh = |w: u32, h: u32, cs: Object, bpc: i64| {
            dictionary! { "Width" => w as i64, "Height" => h as i64, "ColorSpace" => cs, "BitsPerComponent" => bpc }
        };
        let soft_mask = doc.add_object(img(wh(n, n, "DeviceGray".into(), 8), alpha));
        let mut soft = img(wh(n, n, "DeviceRGB".into(), 8), rgb.clone());
        soft.dict.set("SMask", soft_mask);
        let mut cmyk_img = img(wh(n, n, "DeviceCMYK".into(), 8), cmyk);
        cmyk_img.dict.set(
            "Decode",
            vec![
                0.into(),
                1.into(),
                0.into(),
                1.into(),
                1.into(),
                0.into(),
                0.into(),
                1.into(),
            ],
        );
        let palette =
            Object::string_literal(vec![20u8, 40, 120, 220, 60, 60, 250, 210, 40, 40, 160, 90]);
        let indexed_cs = Object::Array(vec![
            "Indexed".into(),
            "DeviceRGB".into(),
            3.into(),
            palette,
        ]);
        let stencil_img = img(
            dictionary! { "Width" => n as i64, "Height" => n as i64, "ImageMask" => true },
            stencil,
        );
        let xobjects = dictionary! {
            "Rgb" => doc.add_object(img(wh(n, n, "DeviceRGB".into(), 8), rgb)),
            "Grey16" => doc.add_object(img(wh(n, n, "DeviceGray".into(), 16), grey16)),
            "Cmyk" => doc.add_object(cmyk_img),
            "Indexed" => doc.add_object(img(wh(16, 16, indexed_cs, 2), indexed)),
            "Soft" => doc.add_object(soft),
            "Stencil" => doc.add_object(stencil_img),
            "Small" => doc.add_object(img(wh(4, 4, "DeviceRGB".into(), 8), small)),
        };
        dictionary! { "XObject" => xobjects }
    });
    let path = format!("{dir}/images.pdf");
    doc.save(&path).expect("save fixture");
    println!("{path}");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args
        .next()
        .unwrap_or_else(|| "/tmp/harumi-render-fixtures".into());
    std::fs::create_dir_all(&dir).expect("create output dir");
    for f in FIXTURES {
        let mut doc = build(f);
        let path = format!("{dir}/{}.pdf", f.name);
        doc.save(&path).expect("save fixture");
        println!("{path}");
    }
    type3_fixture(&dir);
    image_fixture(&dir);
    if let Some(font_path) = args.next() {
        let font = std::fs::read(&font_path).expect("read font");
        text_fixtures(&dir, &font);
    }
}
