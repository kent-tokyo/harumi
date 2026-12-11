//! Page rasterisation (`render` feature).
#![cfg(feature = "render")]

use harumi::{Document, RenderOptions, RenderRegion};
use lopdf::{Dictionary, Object, Stream, dictionary};

/// One-page PDF with `content`, a 200×100 pt MediaBox and `extra` page keys.
fn pdf(content: &str, resources: Dictionary, extra: Dictionary) -> Vec<u8> {
    pdf_with(content, |_| resources, extra)
}

/// Like [`pdf`], but builds the resources with access to the document so
/// streams can be added as indirect objects.
fn pdf_with(
    content: &str,
    resources: impl FnOnce(&mut lopdf::Document) -> Dictionary,
    extra: Dictionary,
) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let resources = resources(&mut doc);
    let pages_id = doc.new_object_id();
    let content = doc.add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));
    let mut page = dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        "Contents" => content,
        "Resources" => resources,
    };
    for (k, v) in extra.into_iter() {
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

fn px(page: &harumi::RenderedPage, x: u32, y: u32) -> [u8; 4] {
    let i = y as usize * page.stride + x as usize * 4;
    page.data[i..i + 4].try_into().unwrap()
}

#[test]
fn renders_filled_rectangles_in_device_orientation() {
    // Red box at the bottom-left, blue at the top-right of a 200x100 page.
    let bytes = pdf(
        "1 0 0 rg 0 0 50 50 re f 0 0 1 rg 150 50 50 50 re f",
        Dictionary::new(),
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!((out.width, out.height, out.stride), (200, 100, 800));
    assert_eq!(px(&out, 10, 90), [255, 0, 0, 255]);
    assert_eq!(px(&out, 190, 10), [0, 0, 255, 255]);
    assert_eq!(px(&out, 100, 50), [255, 255, 255, 255]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn scale_and_fit_change_raster_size() {
    let bytes = pdf("0 g 0 0 10 10 re f", Dictionary::new(), Dictionary::new());
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc
        .render_page(1, &RenderOptions::new().with_scale(2.0))
        .unwrap();
    assert_eq!((out.width, out.height), (400, 200));
    assert_eq!(px(&out, 5, 195), [0, 0, 0, 255]);
    let fit = RenderOptions::new().with_fit(100, 100);
    assert_eq!(doc.render_size(1, &fit).unwrap(), (100, 50));
}

#[test]
fn region_matches_the_same_pixels_of_a_full_render() {
    let bytes = pdf(
        "0 0.5 0 rg 20 20 m 180 30 l 100 90 l h f 1 0 0 RG 3 w 0 0 m 200 100 l S",
        Dictionary::new(),
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let full = doc.render_page(1, &RenderOptions::new()).unwrap();
    let tile = doc
        .render_page(
            1,
            &RenderOptions::new().with_region(RenderRegion::new(60, 30, 80, 40)),
        )
        .unwrap();
    assert_eq!((tile.width, tile.height), (80, 40));
    assert_eq!((tile.page_width, tile.page_height), (200, 100));
    for y in 0..40 {
        for x in 0..80 {
            assert_eq!(px(&tile, x, y), px(&full, x + 60, y + 30), "at {x},{y}");
        }
    }
    let outside = RenderOptions::new().with_region(RenderRegion::new(150, 0, 80, 10));
    assert!(doc.render_page(1, &outside).is_err());
}

#[test]
fn rotate_and_cropbox_are_honoured() {
    let extra = dictionary! {
        "Rotate" => 90,
        "CropBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
    };
    // Red square at the crop box's bottom-left corner.
    let bytes = pdf("1 0 0 rg 0 0 20 20 re f", Dictionary::new(), extra);
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!((out.width, out.height), (100, 100));
    // Rotated 90° clockwise, the bottom-left corner ends up top-left.
    assert_eq!(px(&out, 5, 5), [255, 0, 0, 255]);
    assert_eq!(px(&out, 95, 95), [255, 255, 255, 255]);
}

#[test]
fn clip_and_transparency() {
    let half = dictionary! { "Type" => "ExtGState", "ca" => 0.5 };
    let resources = dictionary! { "ExtGState" => dictionary! { "H" => half } };
    let bytes = pdf(
        "q 0 0 100 100 re W n 0 0 1 rg 0 0 200 100 re f Q q /H gs 1 0 0 rg 100 0 100 100 re f Q",
        resources,
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 50, 50), [0, 0, 255, 255]);
    let p = px(&out, 150, 50);
    assert_eq!(p[0], 255);
    assert!((120..=136).contains(&p[1]), "{p:?}");
}

#[test]
fn transparent_background_is_straight_alpha() {
    let half = dictionary! { "Type" => "ExtGState", "ca" => 0.5 };
    let resources = dictionary! { "ExtGState" => dictionary! { "H" => half } };
    let bytes = pdf(
        "/H gs 1 0 0 rg 0 0 200 100 re f",
        resources,
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc
        .render_page(1, &RenderOptions::new().with_background(None))
        .unwrap();
    let p = px(&out, 10, 10);
    assert_eq!(p[0], 255);
    assert!((126..=130).contains(&p[3]), "{p:?}");
}

#[test]
fn form_xobject_and_unknown_operator_warning() {
    let form = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
        },
        b"0 1 0 rg 0 0 100 100 re f".to_vec(),
    );
    let bytes = pdf_with(
        "q 2 0 0 2 0 0 cm /F Do Q 1 2 3 bogus",
        |doc| {
            let id = doc.add_object(form);
            dictionary! { "XObject" => dictionary! { "F" => id } }
        },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    // The form is clipped to its 10x10 BBox, scaled 2x.
    assert_eq!(px(&out, 5, 95), [0, 255, 0, 255]);
    assert_eq!(px(&out, 30, 95), [255, 255, 255, 255]);
    assert!(
        out.warnings
            .iter()
            .any(|w| w.operator.as_deref() == Some("bogus"))
    );
}

#[test]
fn bad_inputs_are_errors() {
    let bytes = pdf("", Dictionary::new(), Dictionary::new());
    let doc = Document::from_bytes(&bytes).unwrap();
    assert!(doc.render_page(2, &RenderOptions::new()).is_err());
    assert!(
        doc.render_page(1, &RenderOptions::new().with_scale(0.0))
            .is_err()
    );
    assert!(
        doc.render_page(1, &RenderOptions::new().with_scale(1000.0))
            .is_err()
    );
}

#[test]
fn hidden_optional_content_is_not_drawn() {
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let ocg =
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("L") });
    let content = doc.add_object(Stream::new(
        Dictionary::new(),
        b"/OC /L1 BDC 1 0 0 rg 0 0 200 100 re f EMC".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        "Contents" => content,
        "Resources" => dictionary! { "Properties" => dictionary! { "L1" => ocg } },
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(
            dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 },
        ),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages_id,
        "OCProperties" => dictionary! {
            "OCGs" => vec![ocg.into()],
            "D" => dictionary! { "OFF" => vec![ocg.into()] },
        },
    });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 100, 50), [255, 255, 255, 255]);
}

const NOTO: &[u8] = include_bytes!("fixtures/NotoSansJP-Regular.ttf");

/// Count pixels in `rect` (x0, y0, x1, y1) darker than mid grey.
fn dark_pixels(page: &harumi::RenderedPage, rect: [u32; 4]) -> usize {
    let mut n = 0;
    for y in rect[1]..rect[3] {
        for x in rect[0]..rect[2] {
            if px(page, x, y)[0] < 128 {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn embedded_cjk_text_is_drawn() {
    let mut doc = Document::new((200.0, 100.0)).unwrap();
    let font = doc.embed_font(NOTO).unwrap();
    doc.page(1)
        .unwrap()
        .add_text("日本語テキスト", font, [10.0, 50.0], 20.0, [0.0, 0.0, 0.0])
        .unwrap();
    let bytes = doc.save_to_bytes().unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    // Glyphs sit between the baseline (y = 50 pt → row 50) and the cap height.
    let ink = dark_pixels(&out, [10, 30, 150, 52]);
    assert!(ink > 100, "only {ink} dark pixels");
    assert_eq!(dark_pixels(&out, [0, 60, 200, 100]), 0);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn invisible_ocr_text_is_not_drawn() {
    let mut doc = Document::new((200.0, 100.0)).unwrap();
    let font = doc.embed_font(NOTO).unwrap();
    doc.page(1)
        .unwrap()
        .add_invisible_text("見えない", font, [10.0, 50.0], 20.0)
        .unwrap();
    let bytes = doc.save_to_bytes().unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(dark_pixels(&out, [0, 0, 200, 100]), 0);
}

#[test]
fn non_embedded_font_uses_the_fallback() {
    let font = dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    };
    let bytes = pdf(
        "BT /F1 30 Tf 10 40 Td (Hello) Tj ET",
        dictionary! { "Font" => dictionary! { "F1" => font } },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let bare = doc.render_page(1, &RenderOptions::new()).unwrap();
    if cfg!(feature = "standard-fonts") {
        // The built-in Helvetica substitute draws it.
        assert!(dark_pixels(&bare, [10, 35, 120, 62]) > 200);
    } else {
        // Without fallback fonts the text is skipped and reported.
        assert_eq!(dark_pixels(&bare, [0, 0, 200, 100]), 0);
        assert!(
            bare.warnings
                .iter()
                .any(|w| w.message.contains("not embedded"))
        );
    }
    let fonts = harumi::FontFallbacks::new().with(harumi::FallbackFamily::SansSerif, NOTO.to_vec());
    let out = doc
        .render_page(1, &RenderOptions::new().with_fallback_fonts(fonts))
        .unwrap();
    assert!(dark_pixels(&out, [10, 35, 120, 62]) > 200);
}

#[test]
fn text_clip_mode_restricts_later_painting() {
    let mut doc = Document::new((200.0, 100.0)).unwrap();
    let font = doc.embed_font(NOTO).unwrap();
    doc.page(1)
        .unwrap()
        .add_text("■", font, [10.0, 20.0], 60.0, [1.0, 1.0, 1.0])
        .unwrap();
    let mut bytes = doc.save_to_bytes().unwrap();
    // Switch the white text to clip mode and paint black over the page.
    let mut lo = lopdf::Document::load_mem(&bytes).unwrap();
    let page_id = lo.get_pages()[&1];
    let content = lo.get_page_content(page_id);
    // Keep the clip alive after ET by dropping the stream's closing Q.
    let text = String::from_utf8_lossy(&content)
        .replace("0 Tr", "7 Tr")
        .replace("ET\nQ", "ET");
    let patched = format!("{text} 0 g 0 0 200 100 re f Q");
    lo.change_page_content(page_id, patched.into_bytes())
        .unwrap();
    bytes.clear();
    lo.save_to(&mut bytes).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    // Black only inside the glyph.
    assert!(dark_pixels(&out, [10, 20, 70, 80]) > 1000);
    assert_eq!(dark_pixels(&out, [120, 0, 200, 100]), 0);
}

fn image(dict: Dictionary, data: Vec<u8>) -> Stream {
    let mut d = dictionary! { "Type" => "XObject", "Subtype" => "Image" };
    for (k, v) in dict.into_iter() {
        d.set(k, v);
    }
    Stream::new(d, data)
}

/// Draws `/Im` over the left 100x100 pt square of the page.
fn image_page(img: Stream, smask: Option<Stream>) -> Vec<u8> {
    pdf_with(
        "q 100 0 0 100 0 0 cm /Im Do Q",
        |doc| {
            let mut img = img;
            if let Some(m) = smask {
                let id = doc.add_object(m);
                img.dict.set("SMask", id);
            }
            let id = doc.add_object(img);
            dictionary! { "XObject" => dictionary! { "Im" => id } }
        },
        Dictionary::new(),
    )
}

#[test]
fn rgb_image_is_drawn_top_row_first() {
    // 2x2: red, green / blue, black.
    let img = image(
        dictionary! {
            "Width" => 2, "Height" => 2, "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0],
    );
    let doc = Document::from_bytes(&image_page(img, None)).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 25, 25), [255, 0, 0, 255]);
    assert_eq!(px(&out, 75, 25), [0, 255, 0, 255]);
    assert_eq!(px(&out, 25, 75), [0, 0, 255, 255]);
    assert_eq!(px(&out, 75, 75), [0, 0, 0, 255]);
    assert_eq!(px(&out, 150, 50), [255, 255, 255, 255]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn indexed_decode_and_smask() {
    // 1-bit indexed image, inverted by /Decode, half-covered by an SMask.
    let img = image(
        dictionary! {
            "Width" => 2, "Height" => 1, "BitsPerComponent" => 1,
            "ColorSpace" => vec![
                "Indexed".into(), "DeviceRGB".into(), 1.into(),
                Object::string_literal(vec![255u8, 0, 0, 0, 0, 255]),
            ],
            "Decode" => vec![1.into(), 0.into()],
        },
        vec![0b0100_0000],
    );
    let smask = image(
        dictionary! {
            "Width" => 2, "Height" => 1, "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8,
        },
        vec![255, 0],
    );
    let doc = Document::from_bytes(&image_page(img, Some(smask))).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    // Sample 0 decodes to index 1 (blue); sample 1 is masked out.
    assert_eq!(px(&out, 25, 50), [0, 0, 255, 255]);
    assert_eq!(px(&out, 75, 50), [255, 255, 255, 255]);
}

#[test]
fn stencil_mask_and_inline_image() {
    let content = b"q 1 0 0 rg 100 0 0 100 0 0 cm BI /W 2 /H 1 /IM true /BPC 1 ID \x80 EI Q \
q 100 0 0 100 100 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \x00 EI Q";
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let c = doc.add_object(Stream::new(Dictionary::new(), content.to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        "Contents" => c, "Resources" => Dictionary::new(),
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();

    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    // Stencil: sample 1 (bit set) is unpainted, sample 0 paints red.
    assert_eq!(px(&out, 25, 50), [255, 255, 255, 255]);
    assert_eq!(px(&out, 75, 50), [255, 0, 0, 255]);
    // Inline 1x1 grey image (black).
    assert_eq!(px(&out, 150, 50), [0, 0, 0, 255]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn jpx_uses_the_pluggable_decoder_or_a_placeholder() {
    use harumi::{DecodedImage, ImageDecoder, ImageFilter, ImageRequest};
    use std::sync::Arc;

    struct Green;
    impl ImageDecoder for Green {
        fn decode(&self, req: &ImageRequest) -> Option<DecodedImage> {
            (req.filter == ImageFilter::Jpx).then(|| DecodedImage::new(1, 1, 3, vec![0, 255, 0]))
        }
    }
    let img = image(
        dictionary! {
            "Width" => 1, "Height" => 1, "Filter" => "JPXDecode",
        },
        b"not really jpeg 2000".to_vec(),
    );
    let bytes = image_page(img, None);
    let doc = Document::from_bytes(&bytes).unwrap();

    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    let p = px(&out, 50, 50);
    assert!(
        p[0] == p[1] && p[1] == p[2] && p[0] < 250,
        "placeholder {p:?}"
    );
    assert!(!out.warnings.is_empty());

    let opts = RenderOptions::new().with_image_decoder(Arc::new(Green));
    let out = doc.render_page(1, &opts).unwrap();
    assert_eq!(px(&out, 50, 50), [0, 255, 0, 255]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn render_types_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<Document>();
    check::<RenderOptions>();
    check::<harumi::RenderCache>();
    check::<harumi::RenderedPage>();
}

#[test]
fn shared_cache_gives_identical_output_across_threads() {
    use std::sync::Arc;
    let form = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
        },
        b"0 1 0 rg 0 0 10 10 re f".to_vec(),
    );
    let bytes = pdf_with(
        "q 2 0 0 2 0 0 cm /F Do Q 1 0 0 rg 50 50 20 20 re f",
        |doc| {
            let id = doc.add_object(form);
            dictionary! { "XObject" => dictionary! { "F" => id } }
        },
        Dictionary::new(),
    );
    let doc = Arc::new(Document::from_bytes(&bytes).unwrap());
    let plain = doc
        .render_page(1, &RenderOptions::new().with_scale(2.0))
        .unwrap();
    let cache = Arc::new(harumi::RenderCache::new());
    // Warm the cache at another scale, then render in parallel.
    doc.render_page(1, &RenderOptions::new().with_cache(cache.clone()))
        .unwrap();
    assert!(cache.memory_bytes() > 0);
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let (doc, cache) = (doc.clone(), cache.clone());
            std::thread::spawn(move || {
                doc.render_page(1, &RenderOptions::new().with_scale(2.0).with_cache(cache))
                    .unwrap()
            })
        })
        .collect();
    for h in handles {
        let out = h.join().unwrap();
        assert_eq!(out.data, plain.data);
    }
    cache.clear();
    assert_eq!(cache.memory_bytes(), 0);
}

#[test]
fn fallback_families_report_non_embedded_fonts() {
    let bytes = pdf_with(
        "",
        |doc| {
            // A Form XObject whose own resources use a Japanese Mincho font.
            let mincho = doc.add_object(dictionary! {
                "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Ryumin-Light",
                "Encoding" => "UniJIS-UCS2-H",
                "DescendantFonts" => vec![Object::Dictionary(dictionary! {
                    "Type" => "Font", "Subtype" => "CIDFontType0", "BaseFont" => "Ryumin-Light",
                    "CIDSystemInfo" => dictionary! {
                        "Registry" => Object::string_literal("Adobe"),
                        "Ordering" => Object::string_literal("Japan1"),
                        "Supplement" => 2,
                    },
                })],
            });
            let form = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form",
                    "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
                    "Resources" => dictionary! { "Font" => dictionary! { "F2" => mincho } },
                },
                Vec::new(),
            ));
            // Embedded font: needs no fallback.
            let program = doc.add_object(Stream::new(Dictionary::new(), vec![0; 4]));
            let embedded = dictionary! {
                "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "Embedded",
                "FontDescriptor" => dictionary! { "FontFile2" => program },
            };
            dictionary! {
                "Font" => dictionary! {
                    "F1" => dictionary! {
                        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
                    },
                    "F3" => embedded,
                },
                "XObject" => dictionary! { "X1" => form },
            }
        },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    use harumi::FallbackFamily::{Mincho, SansSerif};
    assert_eq!(doc.fallback_families(1).unwrap(), vec![SansSerif, Mincho]);
    assert_eq!(
        doc.fallback_families_all().unwrap(),
        vec![SansSerif, Mincho]
    );
    assert!(doc.fallback_families(2).is_err());
}

#[test]
fn fallback_families_match_the_render_warning() {
    let bytes = pdf(
        "BT /F1 12 Tf 10 10 Td (Hi) Tj ET",
        dictionary! {
            "Font" => dictionary! {
                "F1" => dictionary! {
                    "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
                },
            },
        },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(
        doc.fallback_families(1).unwrap(),
        vec![harumi::FallbackFamily::Monospace]
    );
    let page = doc.render_page(1, &RenderOptions::new()).unwrap();
    let expected = if cfg!(feature = "standard-fonts") {
        "fallback font"
    } else {
        "not embedded"
    };
    assert!(page.warnings.iter().any(|w| w.message.contains(expected)));
}

/// Page with one annotation built by `annot` (which can add indirect
/// objects); `content` is drawn first.
fn annotated_pdf(content: &str, annot: impl FnOnce(&mut lopdf::Document) -> Dictionary) -> Vec<u8> {
    let mut doc =
        lopdf::Document::load_mem(&pdf(content, Dictionary::new(), Dictionary::new())).unwrap();
    let annot = annot(&mut doc);
    let id = doc.add_object(annot);
    let page_id = *doc.get_pages().get(&1).unwrap();
    doc.get_object_mut(page_id)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", vec![Object::Reference(id)]);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// A form XObject filling its 10×10 BBox with `rgb`.
fn appearance(doc: &mut lopdf::Document, rgb: &str, extra: Dictionary) -> Object {
    let mut dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Form",
        "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
    };
    for (k, v) in extra.into_iter() {
        dict.set(k, v);
    }
    let s = Stream::new(dict, format!("{rgb} rg 0 0 10 10 re f").into_bytes());
    Object::Reference(doc.add_object(s))
}

#[test]
fn annotation_appearance_is_mapped_onto_its_rect() {
    // Appearance BBox 10×10 stretched onto Rect [50 20 150 70].
    let bytes = annotated_pdf("", |doc| {
        let ap = appearance(doc, "1 0 0", Dictionary::new());
        dictionary! {
            "Type" => "Annot", "Subtype" => "Square",
            "Rect" => vec![50.into(), 20.into(), 150.into(), 70.into()],
            "AP" => dictionary! { "N" => ap },
        }
    });
    let doc = Document::from_bytes(&bytes).unwrap();
    let page = doc.render_page(1, &RenderOptions::new()).unwrap();
    // Device y = 100 - pdf y.
    assert_eq!(px(&page, 100, 55), [255, 0, 0, 255]);
    assert_eq!(px(&page, 52, 32), [255, 0, 0, 255]);
    assert_eq!(px(&page, 148, 78), [255, 0, 0, 255]);
    assert_eq!(px(&page, 45, 55), [255, 255, 255, 255]);
    assert_eq!(px(&page, 155, 55), [255, 255, 255, 255]);
    assert_eq!(px(&page, 100, 25), [255, 255, 255, 255]);
    assert_eq!(px(&page, 100, 85), [255, 255, 255, 255]);

    // Turned off: page content only.
    let page = doc
        .render_page(
            1,
            &RenderOptions::new().with_annotations(harumi::AnnotationMode::None),
        )
        .unwrap();
    assert_eq!(px(&page, 100, 55), [255, 255, 255, 255]);
}

#[test]
fn annotation_matrix_and_appearance_state() {
    // /N is a state dictionary; /AS picks "On". The form's /Matrix rotates
    // it 90°, so the transformed BBox is [-10 0 0 10] and still lands on
    // the Rect.
    let bytes = annotated_pdf("", |doc| {
        let rotate = dictionary! {
            "Matrix" => vec![0.into(), 1.into(), (-1).into(), 0.into(), 0.into(), 0.into()],
        };
        let on = appearance(doc, "0 0 1", rotate);
        let off = appearance(doc, "1 0 0", Dictionary::new());
        dictionary! {
            "Type" => "Annot", "Subtype" => "Widget",
            "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
            "AS" => "On",
            "AP" => dictionary! { "N" => dictionary! { "On" => on, "Off" => off } },
        }
    });
    let doc = Document::from_bytes(&bytes).unwrap();
    let page = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&page, 20, 80), [0, 0, 255, 255]);
    assert_eq!(px(&page, 35, 80), [255, 255, 255, 255]);
}

#[test]
fn annotation_flags_decide_view_and_print() {
    let render = |flags: i64, mode: harumi::AnnotationMode| {
        let bytes = annotated_pdf("", |doc| {
            let ap = appearance(doc, "0 1 0", Dictionary::new());
            dictionary! {
                "Type" => "Annot", "Subtype" => "Stamp", "F" => flags,
                "Rect" => vec![0.into(), 0.into(), 20.into(), 20.into()],
                "AP" => dictionary! { "N" => ap },
            }
        });
        let doc = Document::from_bytes(&bytes).unwrap();
        let page = doc
            .render_page(1, &RenderOptions::new().with_annotations(mode))
            .unwrap();
        px(&page, 10, 90) == [0, 255, 0, 255]
    };
    use harumi::AnnotationMode::{Print, View};
    assert!(render(0, View));
    assert!(render(4, View));
    assert!(!render(2, View), "Hidden");
    assert!(!render(32, View), "NoView");
    assert!(render(32 | 4, Print), "NoView but Print");
    assert!(!render(0, Print), "no Print flag");
    assert!(!render(2 | 4, Print), "Hidden wins");
}

#[test]
fn annotation_is_drawn_over_page_content_after_unbalanced_state() {
    // The page leaves a q and a clip open; the annotation still draws in
    // default user space, unclipped.
    let bytes = annotated_pdf("q 0 0 1 1 re W n 1 0 0 1 100 0 cm", |doc| {
        let ap = appearance(doc, "1 0 0", Dictionary::new());
        dictionary! {
            "Type" => "Annot", "Subtype" => "Highlight",
            "Rect" => vec![20.into(), 20.into(), 40.into(), 40.into()],
            "AP" => dictionary! { "N" => ap },
        }
    });
    let doc = Document::from_bytes(&bytes).unwrap();
    let page = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&page, 30, 70), [255, 0, 0, 255]);
}

#[test]
fn annotations_without_appearance_streams_are_drawn() {
    let bytes = pdf_with(
        "",
        |_| Dictionary::new(),
        dictionary! {
            "Annots" => vec![
                Object::Dictionary(dictionary! {
                    "Type" => "Annot", "Subtype" => "Square",
                    "Rect" => vec![10.into(), 10.into(), 90.into(), 90.into()],
                    "C" => vec![0.into(), 0.into(), 1.into()],
                    "IC" => vec![1.into(), 0.into(), 0.into()],
                    "BS" => dictionary! { "W" => 4 },
                }),
                Object::Dictionary(dictionary! {
                    "Type" => "Annot", "Subtype" => "Ink",
                    "Rect" => vec![100.into(), 0.into(), 200.into(), 100.into()],
                    "C" => vec![0.into(), 0.5.into(), 0.into()],
                    "BS" => dictionary! { "W" => 6 },
                    "InkList" => vec![Object::Array(vec![
                        110.into(), 50.into(), 190.into(), 50.into(),
                    ])],
                }),
            ],
        },
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    // Fill (/IC) inside, border (/C) on the edge, ink stroke on the right.
    assert_eq!(px(&out, 50, 50), [255, 0, 0, 255]);
    assert_eq!(px(&out, 12, 50), [0, 0, 255, 255]);
    let ink = px(&out, 150, 50);
    assert!(ink[0] < 20 && ink[1] > 100 && ink[2] < 20, "{ink:?}");
    let off = RenderOptions::new().with_annotations(harumi::AnnotationMode::None);
    let plain = doc.render_page(1, &off).unwrap();
    assert_eq!(px(&plain, 50, 50), [255, 255, 255, 255]);
}

#[test]
fn indirect_contents_array_is_followed() {
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let a = doc.add_object(Stream::new(Dictionary::new(), b"1 0 0 rg".to_vec()));
    let b = doc.add_object(Stream::new(Dictionary::new(), b"0 0 200 100 re f".to_vec()));
    let array = doc.add_object(Object::Array(vec![a.into(), b.into()]));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        "Contents" => array, "Resources" => Dictionary::new(),
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 100, 50), [255, 0, 0, 255]);
}

#[test]
fn filtered_inline_images_are_drawn() {
    // A 2×1 grey inline image, ASCIIHex-encoded: black then white.
    let bytes = pdf(
        "q 200 0 0 100 0 0 cm BI /W 2 /H 1 /CS /G /BPC 8 /F /AHx ID 00FF> EI Q",
        Dictionary::new(),
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 20, 50), [0, 0, 0, 255]);
    assert_eq!(px(&out, 180, 50), [255, 255, 255, 255]);
}

#[test]
fn visibility_expressions_decide_optional_content() {
    let bytes = pdf_with(
        "/OC /ve BDC 1 0 0 rg 0 0 100 100 re f EMC /OC /not BDC 0 0 1 rg 100 0 100 100 re f EMC",
        |doc| {
            let on = doc.add_object(
                dictionary! { "Type" => "OCG", "Name" => Object::string_literal("on") },
            );
            let off = doc.add_object(
                dictionary! { "Type" => "OCG", "Name" => Object::string_literal("off") },
            );
            let props = doc.add_object(dictionary! {
                "Type" => "OCProperties",
                "OCGs" => vec![on.into(), off.into()],
                "D" => dictionary! { "OFF" => vec![off.into()] },
            });
            let ve = dictionary! {
                "Type" => "OCMD",
                "VE" => vec!["Or".into(), on.into(), off.into()],
            };
            let not = dictionary! {
                "Type" => "OCMD",
                "VE" => vec!["Not".into(), on.into()],
            };
            // Stashed in the trailer until the catalog exists.
            doc.trailer.set("OCHint", props);
            dictionary! { "Properties" => dictionary! { "ve" => ve, "not" => not } }
        },
        Dictionary::new(),
    );
    // The catalog needs /OCProperties: patch it in.
    let mut doc = lopdf::Document::load_mem(&bytes).unwrap();
    let props = doc.trailer.get(b"OCHint").unwrap().clone();
    doc.trailer.remove(b"OCHint");
    doc.catalog_mut().unwrap().set("OCProperties", props);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 50, 50), [255, 0, 0, 255]);
    assert_eq!(px(&out, 150, 50), [255, 255, 255, 255]);
}

#[test]
fn uncoloured_type3_glyphs_take_the_text_colour() {
    let bytes = pdf_with(
        "BT 0 0 1 rg /T3 100 Tf 0 0 Td (a) Tj ET",
        |doc| {
            let glyph = doc.add_object(Stream::new(
                Dictionary::new(),
                b"1000 0 0 0 1000 1000 d1 1 1 1 rg 0 0 1000 1000 re f".to_vec(),
            ));
            let font = dictionary! {
                "Type" => "Font", "Subtype" => "Type3",
                "FontBBox" => vec![0.into(), 0.into(), 1000.into(), 1000.into()],
                "FontMatrix" => vec![0.001.into(), 0.into(), 0.into(), 0.001.into(), 0.into(), 0.into()],
                "CharProcs" => dictionary! { "a" => glyph },
                "Encoding" => dictionary! { "Differences" => vec![97.into(), "a".into()] },
                "FirstChar" => 97, "LastChar" => 97, "Widths" => vec![1000.into()],
            };
            dictionary! { "Font" => dictionary! { "T3" => font } }
        },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    // The glyph's own `1 1 1 rg` is ignored: it is painted blue.
    assert_eq!(px(&out, 50, 50), [0, 0, 255, 255]);
}

#[test]
fn empty_media_box_falls_back_to_letter() {
    let bytes = pdf(
        "0 g 0 0 10 10 re f",
        Dictionary::new(),
        dictionary! { "MediaBox" => vec![0.into(), 0.into(), 0.into(), 0.into()] },
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(
        doc.render_size(1, &RenderOptions::new()).unwrap(),
        (612, 792)
    );
}

#[test]
fn truncated_jpeg_is_still_decoded() {
    let jpeg = include_bytes!("fixtures/red_1x1.jpg");
    assert_eq!(&jpeg[jpeg.len() - 2..], &[0xFF, 0xD9]);
    let img = image(
        dictionary! {
            "Width" => 1, "Height" => 1, "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8, "Filter" => "DCTDecode",
        },
        // Cut off the end-of-image marker.
        jpeg[..jpeg.len() - 2].to_vec(),
    );
    let doc = Document::from_bytes(&image_page(img, None)).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    let [r, g, b, _] = px(&out, 50, 50);
    assert!(r > 200 && g < 60 && b < 60, "{:?}", px(&out, 50, 50));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

/// A non-embedded Type0 font over a CIDFont of `subtype` with `extra` keys.
fn cid_font(base: &str, subtype: &str, encoding: &str, ordering: &str) -> Dictionary {
    dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => base,
        "Encoding" => encoding,
        "DescendantFonts" => vec![Object::Dictionary(dictionary! {
            "Type" => "Font", "Subtype" => subtype, "BaseFont" => base,
            "CIDSystemInfo" => dictionary! {
                "Registry" => Object::string_literal("Adobe"),
                "Ordering" => Object::string_literal(ordering),
                "Supplement" => 0,
            },
            "FontDescriptor" => dictionary! {
                "Type" => "FontDescriptor", "FontName" => base, "Flags" => 32,
                "FontBBox" => vec![0.into(), (-200).into(), 1000.into(), 900.into()],
                "ItalicAngle" => 0, "Ascent" => 900, "Descent" => -200,
                "CapHeight" => 700, "StemV" => 80,
            },
        })],
    }
}

#[test]
fn non_embedded_arial_glyph_ids_are_read_as_text() {
    // Identity-H codes of a non-embedded Arial without ToUnicode are glyph
    // ids of the Windows font ("Hello").
    let bytes = pdf(
        "BT /F1 30 Tf 10 40 Td <002B0048004F004F0052> Tj ET",
        dictionary! { "Font" => dictionary! {
            "F1" => cid_font("Arial", "CIDFontType2", "Identity-H", "Identity"),
        } },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let fonts = harumi::FontFallbacks::new().with(harumi::FallbackFamily::SansSerif, NOTO.to_vec());
    let out = doc
        .render_page(1, &RenderOptions::new().with_fallback_fonts(fonts))
        .unwrap();
    assert!(dark_pixels(&out, [10, 35, 200, 62]) > 200);
}

#[test]
fn non_embedded_japanese_cmap_text_is_drawn() {
    // Shift-JIS "(あ)" with a predefined CMap and no ToUnicode: CIDs come
    // from the Adobe-Japan1 tables and text from the collection.
    let bytes = pdf(
        "BT /F1 30 Tf 10 40 Td <2882A029> Tj ET",
        dictionary! { "Font" => dictionary! {
            "F1" => cid_font("Ryumin-Light", "CIDFontType0", "90ms-RKSJ-H", "Japan1"),
        } },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let fonts = harumi::FontFallbacks::new().with(harumi::FallbackFamily::Mincho, NOTO.to_vec());
    let out = doc
        .render_page(1, &RenderOptions::new().with_fallback_fonts(fonts))
        .unwrap();
    // Each code advances 1 em (no /W): あ sits at x = 40..70.
    assert!(dark_pixels(&out, [40, 35, 70, 64]) > 60);
}

#[test]
fn brotli_streams_undo_their_png_predictor() {
    // 2x2 RGB red, green / blue, yellow under PNG Up (predictor 12), then
    // Brotli (pdf.js issue22486).
    let data = vec![
        0x1b, 0x0d, 0x00, 0xf8, 0xa7, 0x01, 0xfe, 0x05, 0x02, 0x96, 0x26, 0xb8, 0x44, 0x01, 0x3f,
        0xe4, 0x13,
    ];
    let img = image(
        dictionary! {
            "Width" => 2, "Height" => 2, "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8, "Filter" => "BrotliDecode",
            "DecodeParms" => dictionary! {
                "Predictor" => 12, "Colors" => 3, "BitsPerComponent" => 8, "Columns" => 2,
            },
        },
        data,
    );
    let doc = Document::from_bytes(&image_page(img, None)).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 25, 25), [255, 0, 0, 255]);
    assert_eq!(px(&out, 75, 25), [0, 255, 0, 255]);
    assert_eq!(px(&out, 25, 75), [0, 0, 255, 255]);
    assert_eq!(px(&out, 75, 75), [255, 255, 0, 255]);
}

#[test]
fn pattern_chosen_mid_path_keeps_the_path() {
    // `scn` between `re` and `f` (pdf.js tiling-pattern-large-steps): the
    // cell's own path must not swallow the page's pending rectangle.
    let bytes = pdf_with(
        "10 10 180 80 re /Pattern cs /P1 scn f",
        |doc| {
            let cell = Stream::new(
                dictionary! {
                    "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1,
                    "TilingType" => 1, "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
                    "XStep" => 10, "YStep" => 10, "Resources" => Dictionary::new(),
                },
                b"1 0 0 rg 0 0 10 10 re f".to_vec(),
            );
            let id = doc.add_object(cell);
            dictionary! { "Pattern" => dictionary! { "P1" => id } }
        },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    let [r, g, b, _] = px(&out, 100, 50);
    assert!(r > 200 && g < 60 && b < 60, "{:?}", px(&out, 100, 50));
    assert_eq!(px(&out, 5, 5), [255, 255, 255, 255]);
}

#[test]
fn shading_with_a_wrong_input_count_paints_nothing() {
    // An axial shading whose function takes two inputs is invalid.
    let bytes = pdf_with(
        "/S0 sh",
        |doc| {
            let sampled = doc.add_object(Stream::new(
                dictionary! {
                    "FunctionType" => 0,
                    "Domain" => vec![0.into(), 1.into(), 0.into(), 1.into()],
                    "Range" => vec![0.into(), 1.into(), 0.into(), 1.into(), 0.into(), 1.into()],
                    "Size" => vec![1.into(), 1.into()], "BitsPerSample" => 8,
                },
                vec![0, 0, 0],
            ));
            let sh = doc.add_object(dictionary! {
                "ShadingType" => 2, "ColorSpace" => "DeviceRGB",
                "Coords" => vec![0.into(), 0.into(), 200.into(), 0.into()],
                "Function" => sampled, "Extend" => vec![true.into(), true.into()],
            });
            dictionary! { "Shading" => dictionary! { "S0" => sh } }
        },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 100, 50), [255, 255, 255, 255]);
}

#[test]
fn non_embedded_chinese_gbk_text_is_drawn() {
    // GBK "你好" under the predefined GBK-EUC-H CMap, no ToUnicode.
    let bytes = pdf(
        "BT /F1 30 Tf 10 40 Td <C4E3BAC3> Tj ET",
        dictionary! { "Font" => dictionary! {
            "F1" => cid_font("SimHei", "CIDFontType2", "GBK-EUC-H", "GB1"),
        } },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let fonts = harumi::FontFallbacks::new().with(harumi::FallbackFamily::Gothic, NOTO.to_vec());
    let out = doc
        .render_page(1, &RenderOptions::new().with_fallback_fonts(fonts))
        .unwrap();
    assert!(dark_pixels(&out, [10, 35, 70, 64]) > 100);
}

#[test]
fn page_resources_fall_back_to_the_parent_pages_node() {
    // The page's own /Resources lacks the font its /Pages parent defines.
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let content = doc.add_object(Stream::new(
        Dictionary::new(),
        b"BT /F1 30 Tf 10 40 Td (Hello) Tj ET".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
        "Resources" => dictionary! { "XObject" => Dictionary::new() },
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            } } },
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let fonts = harumi::FontFallbacks::new().with(harumi::FallbackFamily::SansSerif, NOTO.to_vec());
    let out = doc
        .render_page(1, &RenderOptions::new().with_fallback_fonts(fonts))
        .unwrap();
    assert!(dark_pixels(&out, [10, 35, 120, 62]) > 200);
}

#[test]
fn repeated_glyphs_match_and_honour_the_clip() {
    let font = dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    };
    // Two copies of "H" 50 units apart, then a row clipped at x = 100.
    let bytes = pdf(
        "BT /F1 30 Tf 10 60 Td (H) Tj 50 0 Td (H) Tj ET \
         q 0 0 100 100 re W n BT /F1 30 Tf 10 10 Td (HHHHHHHHHH) Tj ET Q",
        dictionary! { "Font" => dictionary! { "F1" => font } },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let fonts = harumi::FontFallbacks::new().with(harumi::FallbackFamily::SansSerif, NOTO.to_vec());
    let out = doc
        .render_page(1, &RenderOptions::new().with_fallback_fonts(fonts))
        .unwrap();
    for y in 10..42 {
        for x in 5..35 {
            assert_eq!(px(&out, x, y), px(&out, x + 50, y), "at {x},{y}");
        }
    }
    assert!(dark_pixels(&out, [10, 10, 40, 40]) > 50);
    // Four whole H glyphs at Helvetica's AFM advance (722) fit before the clip.
    assert!(dark_pixels(&out, [0, 60, 100, 90]) > 200);
    assert_eq!(dark_pixels(&out, [101, 60, 200, 100]), 0);
}

#[test]
fn small_luminosity_soft_mask_keeps_its_backdrop_outside_the_group() {
    // A 20×20 mask group with a white backdrop: the page outside the group's
    // BBox stays visible, the black square inside it hides the fill.
    let bytes = pdf_with(
        "/GS1 gs 1 0 0 rg 0 0 200 100 re f",
        |doc| {
            let group = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form",
                    "BBox" => vec![10.into(), 10.into(), 30.into(), 30.into()],
                    "Group" => dictionary! { "S" => "Transparency", "CS" => "DeviceGray" },
                },
                b"0 g 10 10 20 20 re f".to_vec(),
            ));
            dictionary! { "ExtGState" => dictionary! { "GS1" => dictionary! {
                "SMask" => dictionary! { "S" => "Luminosity", "G" => group, "BC" => vec![1.into()] },
            } } }
        },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 150, 50), [255, 0, 0, 255]);
    assert_eq!(px(&out, 20, 80), [255, 255, 255, 255]);
}

#[test]
fn page_sized_pattern_fill_under_a_small_clip() {
    // A pattern fill of the whole page, clipped to a small rectangle.
    let bytes = pdf_with(
        "q 20 20 40 40 re W n /Pattern cs /P1 scn 0 0 200 100 re f Q",
        |doc| {
            let pat = doc.add_object(Stream::new(
                dictionary! {
                    "PatternType" => 1, "PaintType" => 1, "TilingType" => 1,
                    "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
                    "XStep" => 10, "YStep" => 10, "Resources" => Dictionary::new(),
                },
                b"0 0 1 rg 0 0 10 10 re f".to_vec(),
            ));
            dictionary! { "Pattern" => dictionary! { "P1" => pat } }
        },
        Dictionary::new(),
    );
    let doc = Document::from_bytes(&bytes).unwrap();
    let out = doc.render_page(1, &RenderOptions::new()).unwrap();
    assert_eq!(px(&out, 40, 60), [0, 0, 255, 255]);
    assert_eq!(px(&out, 100, 50), [255, 255, 255, 255]);
    assert_eq!(px(&out, 10, 60), [255, 255, 255, 255]);
}

/// Renders `content` with the non-embedded Type0 font `F1` and `fonts`.
fn render_cid(
    content: &str,
    font: Dictionary,
    fonts: harumi::FontFallbacks,
) -> harumi::RenderedPage {
    let bytes = pdf(
        content,
        dictionary! { "Font" => dictionary! { "F1" => font } },
        Dictionary::new(),
    );
    Document::from_bytes(&bytes)
        .unwrap()
        .render_page(1, &RenderOptions::new().with_fallback_fonts(fonts))
        .unwrap()
}

#[test]
fn embedded_pmingliu_uses_composite_glyph_instructions() {
    // The synthetic font's GID 2 overlays two copies of the same stroke.
    // Its TrueType instructions move the second copy right by 200 font units.
    let font_file = include_bytes!("fixtures/instructed-composite.ttf");
    let bytes = pdf_with(
        "BT /F1 50 Tf 20 30 Td <0002> Tj ET",
        |doc| {
            let file = doc.add_object(Stream::new(Dictionary::new(), font_file.to_vec()));
            let mut font = cid_font("ABCDEF+PMingLiU", "CIDFontType2", "Identity-H", "Identity");
            let descendant = font
                .get_mut(b"DescendantFonts")
                .unwrap()
                .as_array_mut()
                .unwrap();
            let descriptor = descendant[0]
                .as_dict_mut()
                .unwrap()
                .get_mut(b"FontDescriptor")
                .unwrap()
                .as_dict_mut()
                .unwrap();
            descriptor.set("FontFile2", file);
            dictionary! { "Font" => dictionary! { "F1" => font } }
        },
        Dictionary::new(),
    );
    let out = Document::from_bytes(&bytes)
        .unwrap()
        .render_page(1, &RenderOptions::new())
        .unwrap();
    assert!(dark_pixels(&out, [20, 46, 25, 66]) > 60, "first stroke");
    assert!(dark_pixels(&out, [30, 46, 35, 66]) > 60, "second stroke");
}

#[test]
fn unicode_cmap_render_advances_by_cid_width() {
    let mut font = cid_font("Batang", "CIDFontType0", "UniKS-UCS2-H", "Korea1");
    let descendant = font
        .get_mut(b"DescendantFonts")
        .unwrap()
        .as_array_mut()
        .unwrap();
    // Space is CID 1. A Unicode code lookup would miss this width.
    descendant[0]
        .as_dict_mut()
        .unwrap()
        .set("W", vec![1.into(), Object::Array(vec![250.into()])]);
    let fonts = harumi::FontFallbacks::new().with(harumi::FallbackFamily::BatangKR, NOTO.to_vec());
    let out = render_cid("BT /F1 40 Tf 10 50 Td <00200041> Tj ET", font, fonts);
    assert!(dark_pixels(&out, [20, 19, 48, 51]) > 70);
    assert_eq!(dark_pixels(&out, [49, 19, 80, 51]), 0);
}

#[test]
fn bare_v_cmap_is_drawn_vertically() {
    // JIS 縦書 under the predefined `V` CMap: a column from (100, 90) down.
    let fonts = harumi::FontFallbacks::new().with(harumi::FallbackFamily::Mincho, NOTO.to_vec());
    let out = render_cid(
        "BT /F1 20 Tf 100 90 Td <3D443D71> Tj ET",
        cid_font("Ryumin-Light", "CIDFontType0", "V", "Japan1"),
        fonts,
    );
    // The second glyph sits below the first, centred on x = 100.
    assert!(dark_pixels(&out, [88, 30, 112, 52]) > 30);
    // Nothing to the right, where horizontal text would continue.
    assert_eq!(dark_pixels(&out, [118, 0, 160, 100]), 0);
}

#[cfg(feature = "cjk-gb1")]
#[test]
fn gb1_identity_cids_reach_the_fallback_font() {
    // CIDs 4559 / 3795 are 中文 in Adobe-GB1.
    let fonts = harumi::FontFallbacks::new().with(harumi::FallbackFamily::Gothic, NOTO.to_vec());
    let out = render_cid(
        "BT /F1 30 Tf 10 40 Td <11CF0ED3> Tj ET",
        cid_font("SimHei", "CIDFontType0", "Identity-H", "GB1"),
        fonts,
    );
    assert!(dark_pixels(&out, [10, 35, 70, 64]) > 100);
}

#[test]
fn chinese_and_korean_fonts_use_their_own_families() {
    use harumi::FallbackFamily::{BatangKR, Gothic, HeiSC, MingTC};
    let doc = |font: Dictionary| {
        let bytes = pdf(
            "",
            dictionary! { "Font" => dictionary! { "F1" => font } },
            Dictionary::new(),
        );
        Document::from_bytes(&bytes)
            .unwrap()
            .fallback_families(1)
            .unwrap()
    };
    assert_eq!(
        doc(cid_font("SimHei", "CIDFontType0", "UniGB-UCS2-H", "GB1")),
        vec![HeiSC]
    );
    assert_eq!(
        doc(cid_font(
            "MingLiU",
            "CIDFontType0",
            "Identity-H",
            "Identity"
        )),
        vec![MingTC]
    );
    assert_eq!(
        doc(cid_font("Batang", "CIDFontType0", "KSCms-UHC-H", "Korea1")),
        vec![BatangKR]
    );
    assert_eq!(HeiSC.generic(), Gothic);

    // Only the Simplified Chinese family is set: it draws 中.
    let fonts = harumi::FontFallbacks::new().with(HeiSC, NOTO.to_vec());
    let out = render_cid(
        "BT /F1 30 Tf 10 40 Td <4E2D> Tj ET",
        cid_font("SimHei", "CIDFontType0", "UniGB-UCS2-H", "GB1"),
        fonts,
    );
    assert!(dark_pixels(&out, [10, 35, 40, 64]) > 50);
    // A Chinese font with only the generic Gothic family set still draws.
    let fonts = harumi::FontFallbacks::new().with(Gothic, NOTO.to_vec());
    let out = render_cid(
        "BT /F1 30 Tf 10 40 Td <4E2D> Tj ET",
        cid_font("SimHei", "CIDFontType0", "UniGB-UCS2-H", "GB1"),
        fonts,
    );
    assert!(dark_pixels(&out, [10, 35, 40, 64]) > 50);
}
