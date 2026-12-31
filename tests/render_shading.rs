//! Shadings and PDF functions, checked by the colours they paint.
#![cfg(feature = "render")]

mod render_support;

use harumi::RenderedPage;
use lopdf::{Dictionary, Object, Stream, dictionary};
use render_support::*;

/// Render `/S0 sh` with the shading built by `build`.
fn shade(build: impl FnOnce(&mut lopdf::Document) -> Object) -> RenderedPage {
    render(&pdf(
        "/S0 sh",
        |doc| {
            let sh = build(doc);
            (
                dictionary! { "Shading" => dictionary! { "S0" => sh } },
                Dictionary::new(),
            )
        },
        Dictionary::new(),
    ))
}

fn exponential(c0: &[f32], c1: &[f32]) -> Object {
    Object::Dictionary(dictionary! {
        "FunctionType" => 2, "Domain" => reals(&[0.0, 1.0]),
        "C0" => reals(c0), "C1" => reals(c1), "N" => 1,
    })
}

fn gradient(kind: i64, coords: &[f32], extend: bool, function: Object) -> RenderedPage {
    shade(|_| {
        Object::Dictionary(dictionary! {
            "ShadingType" => kind, "ColorSpace" => "DeviceRGB",
            "Coords" => reals(coords), "Function" => function,
            "Extend" => vec![extend.into(), extend.into()],
        })
    })
}

const RED_TO_BLUE: ([f32; 3], [f32; 3]) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);

#[test]
fn axial_shading_extends_or_stops_at_its_ends() {
    let f = || exponential(&RED_TO_BLUE.0, &RED_TO_BLUE.1);
    let coords = [50.0, 0.0, 150.0, 0.0];
    let out = gradient(2, &coords, true, f());
    assert!(near(at(&out, 10, 50), [255, 0, 0], 4));
    assert!(near(at(&out, 100, 50), [127, 0, 127], 8));
    assert!(near(at(&out, 190, 50), [0, 0, 255], 4));

    let out = gradient(2, &coords, false, f());
    assert_eq!(at(&out, 10, 50), WHITE);
    assert_eq!(at(&out, 190, 50), WHITE);
    assert!(near(at(&out, 100, 50), [127, 0, 127], 8));
}

#[test]
fn radial_shading_runs_from_the_inner_to_the_outer_circle() {
    let f = || exponential(&RED_TO_BLUE.0, &RED_TO_BLUE.1);
    let out = gradient(3, &[100.0, 50.0, 0.0, 100.0, 50.0, 40.0], false, f());
    assert!(near(at(&out, 100, 50), [255, 0, 0], 16));
    assert!(near(at(&out, 120, 50), [127, 0, 127], 16));
    assert_eq!(at(&out, 190, 50), WHITE);

    // A non-zero start radius leaves the middle unpainted without /Extend.
    let out = gradient(3, &[100.0, 50.0, 20.0, 100.0, 50.0, 40.0], false, f());
    assert_eq!(at(&out, 100, 50), WHITE);
    assert!(near(at(&out, 130, 50), [127, 0, 127], 20));

    let out = gradient(3, &[100.0, 50.0, 20.0, 100.0, 50.0, 40.0], true, f());
    assert!(near(at(&out, 100, 50), [255, 0, 0], 4));
    assert!(near(at(&out, 190, 50), [0, 0, 255], 4));
}

#[test]
fn gradient_with_missing_coords_paints_nothing() {
    let out = gradient(2, &[0.0, 0.0], true, exponential(&[0.0; 3], &[0.0; 3]));
    assert_eq!(at(&out, 100, 50), WHITE);
}

#[test]
fn stitched_and_array_functions_colour_a_gradient() {
    // Red → green on the left half, green → blue on the right half.
    let stitched = Object::Dictionary(dictionary! {
        "FunctionType" => 3, "Domain" => reals(&[0.0, 1.0]),
        "Functions" => vec![
            exponential(&[1.0, 0.0, 0.0], &[0.0, 1.0, 0.0]),
            exponential(&[0.0, 1.0, 0.0], &[0.0, 0.0, 1.0]),
        ],
        "Bounds" => reals(&[0.5]), "Encode" => reals(&[0.0, 1.0, 0.0, 1.0]),
    });
    let out = gradient(2, &[0.0, 0.0, 200.0, 0.0], true, stitched);
    assert!(near(at(&out, 100, 50), [0, 255, 0], 10));
    assert!(near(at(&out, 1, 50), [255, 0, 0], 10));
    assert!(near(at(&out, 198, 50), [0, 0, 255], 10));

    // One single-output function per component.
    let array = Object::Array(vec![
        exponential(&[1.0], &[1.0]),
        exponential(&[0.0], &[0.0]),
        exponential(&[0.0], &[1.0]),
    ]);
    let out = gradient(2, &[0.0, 0.0, 200.0, 0.0], true, array);
    assert!(near(at(&out, 100, 50), [255, 0, 127], 8));
}

#[test]
fn sampled_function_interpolates_between_its_samples() {
    for (bps, data) in [
        (8i64, vec![255u8, 0, 0, 0, 0, 255]),
        (16, vec![255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255]),
    ] {
        let out = shade(|doc| {
            let f = doc.add_object(Stream::new(
                dictionary! {
                    "FunctionType" => 0, "Domain" => reals(&[0.0, 1.0]),
                    "Range" => reals(&[0.0, 1.0, 0.0, 1.0, 0.0, 1.0]),
                    "Size" => vec![2.into()], "BitsPerSample" => bps,
                },
                data,
            ));
            Object::Dictionary(dictionary! {
                "ShadingType" => 2, "ColorSpace" => "DeviceRGB",
                "Coords" => reals(&[0.0, 0.0, 200.0, 0.0]), "Function" => f,
            })
        });
        assert!(near(at(&out, 100, 50), [127, 0, 127], 8), "{bps} bits");
    }
}

/// Grey level painted by a PostScript function computing `program`.
fn postscript_grey(program: &str) -> u8 {
    let out = shade(|doc| {
        let f = doc.add_object(Stream::new(
            dictionary! {
                "FunctionType" => 4, "Domain" => reals(&[0.0, 1.0, 0.0, 1.0]),
                "Range" => reals(&[0.0, 1.0]),
            },
            format!("{{ % comment\n pop pop {program} }}").into_bytes(),
        ));
        Object::Dictionary(dictionary! {
            "ShadingType" => 1, "ColorSpace" => "DeviceGray",
            "Matrix" => reals(&[200.0, 0.0, 0.0, 100.0, 0.0, 0.0]),
            "Function" => f,
        })
    });
    at(&out, 100, 50)[0]
}

#[test]
fn postscript_operators_compute_their_values() {
    // (program, expected value in 0..=1)
    let cases: &[(&str, f32)] = &[
        ("-0.25 abs", 0.25),
        ("0.5 0.25 add", 0.75),
        ("0.75 0.25 sub", 0.5),
        ("0.5 0.5 mul", 0.25),
        ("1 4 div", 0.25),
        ("1 0 div", 0.0),
        ("7 2 idiv 4 div", 0.75),
        ("7 0 idiv", 0.0),
        ("7 4 mod 4 div", 0.75),
        ("7 0 mod", 0.0),
        ("0.25 neg neg", 0.25),
        ("0.2 ceiling", 1.0),
        ("0.9 floor", 0.0),
        ("0.6 round", 1.0),
        ("1.9 truncate 4 div", 0.25),
        ("1.9 cvi cvr 2 div", 0.5),
        ("0.25 sqrt", 0.5),
        ("30 sin", 0.5),
        ("60 cos", 0.5),
        ("1 1 atan 90 div", 0.5),
        ("-1 1 atan 360 div", 0.875),
        ("0.5 2 exp", 0.25),
        ("1 ln", 0.0),
        ("-1 ln", 0.0),
        ("10 log", 1.0),
        ("0 log", 0.0),
        ("1 1 eq { 0.5 } { 0 } ifelse", 0.5),
        ("1 1 ne { 0.5 } { 0.25 } ifelse", 0.25),
        ("2 1 gt { 0.5 } { 0 } ifelse", 0.5),
        ("1 1 ge { 0.5 } { 0 } ifelse", 0.5),
        ("2 1 lt { 0 } { 0.5 } ifelse", 0.5),
        ("1 1 le { 0.5 } { 0 } ifelse", 0.5),
        ("true false and { 0 } { 0.5 } ifelse", 0.5),
        ("true false or { 0.5 } { 0 } ifelse", 0.5),
        ("true true xor { 0 } { 0.5 } ifelse", 0.5),
        ("3 5 and 4 div", 0.25),
        ("1 2 or 4 div", 0.75),
        ("3 1 xor 4 div", 0.5),
        ("false not { 0.5 } if", 0.5),
        ("0 not neg 4 div", 0.25),
        ("1 2 bitshift 8 div", 0.5),
        ("4 -1 bitshift 4 div", 0.5),
        ("0.5 0.9 pop", 0.5),
        ("0.5 dup mul", 0.25),
        ("0.25 0.75 exch pop", 0.75),
        ("0.25 0.5 2 copy add add add", 1.0),
        ("0.25 0.5 1 index exch pop exch pop", 0.25),
        ("0.25 0.5 0.75 3 1 roll pop pop", 0.75),
        // Errors paint the function's zero output.
        ("0.5 exch_", 0.0),
        ("pop", 0.0),
        ("9 index", 0.0),
        ("9 copy", 0.0),
        ("9 1 roll", 0.0),
    ];
    for &(program, expected) in cases {
        let got = postscript_grey(program);
        let want = (expected * 255.0).round() as u8;
        assert!(got.abs_diff(want) <= 1, "`{program}`: {got}, not {want}");
    }
}

#[test]
fn function_based_shading_stays_inside_its_domain() {
    let out = shade(|doc| {
        // Red = x, green = y, blue = 0.
        let f = doc.add_object(Stream::new(
            dictionary! {
                "FunctionType" => 4, "Domain" => reals(&[0.0, 1.0, 0.0, 1.0]),
                "Range" => reals(&[0.0, 1.0, 0.0, 1.0, 0.0, 1.0]),
            },
            b"{ 0 }".to_vec(),
        ));
        Object::Dictionary(dictionary! {
            "ShadingType" => 1, "ColorSpace" => "DeviceRGB",
            "Domain" => reals(&[0.0, 1.0, 0.0, 1.0]),
            "Matrix" => reals(&[100.0, 0.0, 0.0, 100.0, 0.0, 0.0]),
            "Function" => f,
        })
    });
    assert!(near(at(&out, 25, 75), [64, 192, 0], 6));
    assert_eq!(at(&out, 150, 50), WHITE);
}

/// Mesh data writer: 8-bit flags, 16-bit coordinates over `[0, 200]` ×
/// `[0, 100]` and 8-bit colour components.
#[derive(Default)]
struct Mesh(Vec<u8>);

impl Mesh {
    fn flag(mut self, f: u8) -> Self {
        self.0.push(f);
        self
    }
    fn point(mut self, x: f32, y: f32) -> Self {
        for (v, max) in [(x, 200.0), (y, 100.0)] {
            let q = (v / max * 65535.0).round() as u16;
            self.0.extend(q.to_be_bytes());
        }
        self
    }
    fn points(mut self, pts: &[(f32, f32)]) -> Self {
        for &(x, y) in pts {
            self = self.point(x, y);
        }
        self
    }
    fn rgb(mut self, c: [u8; 3]) -> Self {
        self.0.extend(c);
        self
    }
    fn vertex(self, f: u8, x: f32, y: f32, c: [u8; 3]) -> Self {
        self.flag(f).point(x, y).rgb(c)
    }

    fn paint(self, kind: i64, extra: Dictionary) -> RenderedPage {
        shade(|doc| {
            let mut dict = dictionary! {
                "ShadingType" => kind, "ColorSpace" => "DeviceRGB",
                "BitsPerCoordinate" => 16, "BitsPerComponent" => 8, "BitsPerFlag" => 8,
                "Decode" => reals(&[0.0, 200.0, 0.0, 100.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]),
            };
            for (k, v) in extra.into_iter() {
                dict.set(k, v);
            }
            doc.add_object(Stream::new(dict, self.0)).into()
        })
    }
}

const R: [u8; 3] = [255, 0, 0];
const G: [u8; 3] = [0, 255, 0];
const B: [u8; 3] = [0, 0, 255];

#[test]
fn free_form_triangle_mesh_follows_its_edge_flags() {
    let out = Mesh::default()
        .vertex(0, 10.0, 10.0, R)
        .vertex(0, 60.0, 10.0, R)
        .vertex(0, 10.0, 90.0, R)
        // Flag 1 shares the edge (60,10)–(10,90).
        .vertex(1, 60.0, 90.0, R)
        // Flag 2 shares the edge (60,10)–(60,90).
        .vertex(2, 120.0, 50.0, R)
        .paint(4, Dictionary::new());
    assert_eq!(at(&out, 20, 20), R);
    assert_eq!(at(&out, 50, 80), R);
    assert_eq!(at(&out, 80, 50), R);
    assert_eq!(at(&out, 150, 50), WHITE);
}

#[test]
fn triangle_mesh_interpolates_vertex_colours() {
    let out = Mesh::default()
        .vertex(0, 0.0, 0.0, R)
        .vertex(0, 200.0, 0.0, G)
        .vertex(0, 0.0, 100.0, B)
        .paint(4, Dictionary::new());
    assert!(near(at(&out, 3, 3), R, 16));
    assert!(near(at(&out, 190, 2), G, 24));
    assert!(near(at(&out, 3, 94), B, 24));
}

#[test]
fn lattice_mesh_joins_its_rows() {
    let row = |m: Mesh, y: f32| m.point(20.0, y).rgb(G).point(180.0, y).rgb(G);
    let mesh = row(row(row(Mesh::default(), 10.0), 50.0), 90.0);
    let out = mesh.paint(5, dictionary! { "VerticesPerRow" => 2 });
    assert_eq!(at(&out, 100, 30), G);
    assert_eq!(at(&out, 100, 70), G);
    assert_eq!(at(&out, 10, 50), WHITE);
}

/// The twelve boundary points of an axis-aligned patch, starting at its
/// lower-left corner and going up first.
fn boundary([x0, y0, x1, y1]: [f32; 4]) -> [(f32, f32); 12] {
    let x = |t: f32| x0 + (x1 - x0) * t / 3.0;
    let y = |t: f32| y0 + (y1 - y0) * t / 3.0;
    [
        (x0, y0),
        (x0, y(1.0)),
        (x0, y(2.0)),
        (x0, y1),
        (x(1.0), y1),
        (x(2.0), y1),
        (x1, y1),
        (x1, y(2.0)),
        (x1, y(1.0)),
        (x1, y0),
        (x(2.0), y0),
        (x(1.0), y0),
    ]
}

fn coons(rect: [f32; 4], c: [u8; 3]) -> Mesh {
    let mut m = Mesh::default().flag(0).points(&boundary(rect));
    for _ in 0..4 {
        m = m.rgb(c);
    }
    m
}

#[test]
fn coons_patch_fills_its_outline() {
    let out = coons([20.0, 20.0, 80.0, 80.0], B).paint(6, Dictionary::new());
    assert_eq!(at(&out, 50, 50), B);
    assert_eq!(at(&out, 25, 75), B);
    assert_eq!(at(&out, 100, 50), WHITE);
}

#[test]
fn coons_patches_can_share_an_edge() {
    // Flag 2 continues to the right of the first patch.
    let right = [
        (100.0, 20.0),
        (120.0, 20.0),
        (140.0, 20.0),
        (140.0, 40.0),
        (140.0, 60.0),
        (140.0, 80.0),
        (120.0, 80.0),
        (100.0, 80.0),
    ];
    let out = coons([20.0, 20.0, 80.0, 80.0], B)
        .flag(2)
        .points(&right)
        .rgb(B)
        .rgb(B)
        .paint(6, Dictionary::new());
    assert_eq!(at(&out, 110, 50), B);
    assert_eq!(at(&out, 170, 50), WHITE);

    // Flag 1 continues above, flag 3 below.
    for (flag, y, probe) in [(1u8, 90.0f32, 85u32), (3, 10.0, 15)] {
        let (from, to) = if flag == 1 {
            (20.0, 80.0)
        } else {
            (80.0, 20.0)
        };
        let step = (to - from) / 3.0;
        let start = if flag == 1 { 80.0 } else { 20.0 };
        let mid = |t: f32| start + (y - start) * t / 3.0;
        let pts = [
            (to, mid(1.0)),
            (to, mid(2.0)),
            (to, y),
            (to - step, y),
            (from + step, y),
            (from, y),
            (from, mid(2.0)),
            (from, mid(1.0)),
        ];
        let out = coons([20.0, 20.0, 80.0, 80.0], B)
            .flag(flag)
            .points(&pts)
            .rgb(B)
            .rgb(B)
            .paint(6, Dictionary::new());
        assert_eq!(at(&out, 50, probe), B, "flag {flag}");
    }
}

#[test]
fn tensor_patch_uses_its_interior_points() {
    let interior = [(40.0, 40.0), (40.0, 60.0), (60.0, 60.0), (60.0, 40.0)];
    let mut mesh = Mesh::default()
        .flag(0)
        .points(&boundary([20.0, 20.0, 80.0, 80.0]))
        .points(&interior);
    for _ in 0..4 {
        mesh = mesh.rgb(G);
    }
    // A second patch continuing from the first one's right edge.
    let right = [
        (100.0, 20.0),
        (120.0, 20.0),
        (140.0, 20.0),
        (140.0, 40.0),
        (140.0, 60.0),
        (140.0, 80.0),
        (120.0, 80.0),
        (100.0, 80.0),
    ];
    let out = mesh
        .flag(2)
        .points(&right)
        .points(&interior.map(|(x, y)| (x + 60.0, y)))
        .rgb(G)
        .rgb(G)
        .paint(7, Dictionary::new());
    assert_eq!(at(&out, 50, 50), G);
    assert_eq!(at(&out, 110, 50), G);
    assert_eq!(at(&out, 170, 50), WHITE);
}

#[test]
fn unreadable_mesh_falls_back_to_a_solid_colour() {
    // No data at all: the function's mid colour is painted instead.
    let out = Mesh::default().paint(
        4,
        dictionary! { "Function" => exponential(&[0.0; 3], &[1.0, 0.0, 0.0]) },
    );
    assert!(near(at(&out, 100, 50), [128, 0, 0], 2));
    assert!(!out.warnings.is_empty());

    // Without a function it is mid grey, also in CMYK.
    let out = Mesh::default().paint(5, dictionary! { "VerticesPerRow" => 1 });
    assert!(near(at(&out, 100, 50), [128, 128, 128], 2));
    let out = Mesh::default().paint(6, dictionary! { "ColorSpace" => "DeviceCMYK" });
    let p = at(&out, 100, 50);
    assert!(p != WHITE && p[0] > 60 && p[0] < 200, "{p:?}");
}
