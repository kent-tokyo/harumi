//! Page rasterisation benchmarks (`render` feature, issue #146).
//!
//! Representative A5 pages (vector shapes, embedded Japanese text, a
//! full-page scanned JPEG) rendered to fit 1080 px high, with a fresh
//! render each time (`cold`) and with a warm shared [`RenderCache`]
//! (`warm`). The target is 50 ms per page.
//!
//! Run with `cargo bench --features render --bench render`.

use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use harumi::{Document, RenderCache, RenderOptions};
use lopdf::{Dictionary, Object, Stream, dictionary};

const A5: [f32; 4] = [0.0, 0.0, 420.0, 595.0];

fn page(content: String, resources: impl FnOnce(&mut lopdf::Document) -> Dictionary) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let resources = resources(&mut doc);
    let content = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => A5.iter().map(|&v| Object::Real(f64::from(v))).collect::<Vec<_>>(),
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
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("save");
    out
}

/// Deterministic pseudo-random numbers in 0..1.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// 600 filled, stroked and semi-transparent paths plus an axial shading.
fn vector_page() -> Vec<u8> {
    let mut rng = Lcg(7);
    let mut c = String::from("q 0 0 420 120 re W n /Sh sh Q\n");
    for i in 0..600 {
        let (x, y) = (rng.next() * 400.0, 120.0 + rng.next() * 460.0);
        let (r, g, b) = (rng.next(), rng.next(), rng.next());
        let s = 4.0 + rng.next() * 30.0;
        if i % 3 == 0 {
            c.push_str("/Half gs ");
        }
        c.push_str(&format!(
            "{r:.2} {g:.2} {b:.2} rg {b:.2} {r:.2} {g:.2} RG 0.8 w "
        ));
        match i % 3 {
            0 => c.push_str(&format!("{x:.1} {y:.1} {s:.1} {s:.1} re B\n")),
            1 => c.push_str(&format!(
                "{x:.1} {y:.1} m {:.1} {:.1} {:.1} {:.1} {:.1} {y:.1} c h f\n",
                x + s,
                y + s,
                x + 2.0 * s,
                y - s,
                x + s * 0.5
            )),
            _ => c.push_str(&format!("{x:.1} {y:.1} m {:.1} {:.1} l S\n", x + s, y + s)),
        }
        if i % 3 == 0 {
            c.push_str("/Opaque gs ");
        }
    }
    page(c, |doc| {
        let half = doc.add_object(dictionary! { "Type" => "ExtGState", "ca" => 0.5, "CA" => 0.5 });
        let opaque = doc.add_object(dictionary! { "Type" => "ExtGState", "ca" => 1, "CA" => 1 });
        dictionary! {
            "ExtGState" => dictionary! { "Half" => half, "Opaque" => opaque },
            "Shading" => dictionary! { "Sh" => dictionary! {
                "ShadingType" => 2,
                "ColorSpace" => "DeviceRGB",
                "Coords" => vec![0.into(), 0.into(), 420.into(), 0.into()],
                "Function" => dictionary! {
                    "FunctionType" => 2,
                    "Domain" => vec![0.into(), 1.into()],
                    "C0" => vec![0.2.into(), 0.4.into(), 0.8.into()],
                    "C1" => vec![0.9.into(), 0.8.into(), 0.3.into()],
                    "N" => 1,
                },
            } },
        }
    })
}

/// 40 lines of 9 pt Japanese text in an embedded CID TrueType font.
fn text_page(font: &[u8]) -> Vec<u8> {
    use skrifa::MetadataProvider;
    let map = skrifa::FontRef::new(font).expect("font").charmap();
    let text = "吾輩は猫である。名前はまだ無い。どこで生れたかとんと見当がつかぬ。\
                何でも薄暗いじめじめした所でニャーニャー泣いていた事だけは記憶している。";
    let chars: Vec<char> = text.chars().collect();
    let mut c = String::from("BT /F1 9 Tf 12 TL 20 570 Td\n");
    for line in 0..46 {
        c.push('<');
        for i in 0..42 {
            let ch = chars[(line * 7 + i) % chars.len()];
            let g = map.map(ch).map(|g| g.to_u32()).unwrap_or(0);
            c.push_str(&format!("{g:04X}"));
        }
        c.push_str("> Tj T*\n");
    }
    c.push_str("ET");
    let font = font.to_vec();
    page(c, move |doc| {
        let file = doc.add_object(Stream::new(
            dictionary! { "Length1" => font.len() as i64 },
            font,
        ));
        let descriptor = doc.add_object(dictionary! {
            "Type" => "FontDescriptor", "FontName" => "NotoSansJP-Regular", "Flags" => 4,
            "FontBBox" => vec![0.into(), (-120).into(), 1000.into(), 880.into()],
            "ItalicAngle" => 0, "Ascent" => 880, "Descent" => -120, "CapHeight" => 733,
            "StemV" => 80, "FontFile2" => file,
        });
        let cid = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "NotoSansJP-Regular",
            "CIDSystemInfo" => dictionary! {
                "Registry" => Object::string_literal("Adobe"),
                "Ordering" => Object::string_literal("Identity"),
                "Supplement" => 0,
            },
            "FontDescriptor" => descriptor, "DW" => 1000, "CIDToGIDMap" => "Identity",
        });
        let f = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "NotoSansJP-Regular",
            "Encoding" => "Identity-H", "DescendantFonts" => vec![cid.into()],
        });
        dictionary! { "Font" => dictionary! { "F1" => f } }
    })
}

/// A 1240×1754 JPEG (A5 at 300 dpi) covering the page.
fn image_page(jpeg: &[u8]) -> Vec<u8> {
    let jpeg = jpeg.to_vec();
    page("q 420 0 0 595 0 0 cm /Scan Do Q".into(), move |doc| {
        let img = doc.add_object(
            Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 1240, "Height" => 1754, "ColorSpace" => "DeviceRGB",
                    "BitsPerComponent" => 8, "Filter" => "DCTDecode",
                },
                jpeg,
            )
            .with_compression(false),
        );
        dictionary! { "XObject" => dictionary! { "Scan" => img } }
    })
}

fn bench(c: &mut Criterion) {
    let font = std::fs::read("tests/fixtures/NotoSansJP-Regular.ttf").expect("font fixture");
    let jpeg = std::fs::read("tests/fixtures/render-scan.jpg").expect("jpeg fixture");
    let pages = [
        ("vector", vector_page()),
        ("text", text_page(&font)),
        ("image", image_page(&jpeg)),
    ];
    let mut group = c.benchmark_group("render_a5_1080p");
    for (name, bytes) in &pages {
        let doc = Document::from_bytes(bytes).expect("open");
        let cold = RenderOptions::new().with_fit(2000, 1080);
        let out = doc.render_page(1, &cold).expect("render");
        assert!(out.warnings.is_empty(), "{name}: {:?}", out.warnings);
        group.bench_function(format!("{name}/cold"), |b| {
            b.iter(|| black_box(doc.render_page(1, &cold).expect("render")))
        });
        let warm = cold.clone().with_cache(Arc::new(RenderCache::new()));
        group.bench_function(format!("{name}/warm"), |b| {
            b.iter(|| black_box(doc.render_page(1, &warm).expect("render")))
        });
    }
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
