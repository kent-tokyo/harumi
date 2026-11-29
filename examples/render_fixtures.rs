//! Write the vector-graphics fixtures used to compare `render_page` with
//! Poppler in CI.
//!
//! Usage: cargo run --example render_fixtures -- <output-dir>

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
        "C0" => c0.into_iter().map(Object::Real).collect::<Vec<_>>(),
        "C1" => c1.into_iter().map(Object::Real).collect::<Vec<_>>(),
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
    let mb = |b: [f32; 4]| b.iter().map(|&v| Object::Real(v)).collect::<Vec<_>>();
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

fn main() {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp/harumi-render-fixtures".into());
    std::fs::create_dir_all(&dir).expect("create output dir");
    for f in FIXTURES {
        let mut doc = build(f);
        let path = format!("{dir}/{}.pdf", f.name);
        doc.save(&path).expect("save fixture");
        println!("{path}");
    }
}
