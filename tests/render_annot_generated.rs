//! Appearances built for annotations and form fields that have none.
#![cfg(feature = "render")]

mod render_support;

use harumi::RenderedPage;
use lopdf::{Dictionary, Object, StringFormat, dictionary};
use render_support::*;

fn page_with(annots: Vec<Dictionary>, acroform: Option<Dictionary>) -> RenderedPage {
    let catalog = match acroform {
        Some(f) => dictionary! { "AcroForm" => f },
        None => Dictionary::new(),
    };
    render(&pdf(
        "",
        |_| {
            let annots: Vec<Object> = annots.into_iter().map(Object::Dictionary).collect();
            (Dictionary::new(), dictionary! { "Annots" => annots })
        },
        catalog,
    ))
}

fn annot(subtype: &str, rect: [f32; 4], extra: Dictionary) -> Dictionary {
    let mut d = dictionary! {
        "Type" => "Annot", "Subtype" => subtype, "Rect" => reals(&rect),
    };
    for (k, v) in extra.into_iter() {
        d.set(k, v);
    }
    d
}

fn one(subtype: &str, rect: [f32; 4], extra: Dictionary) -> RenderedPage {
    page_with(vec![annot(subtype, rect, extra)], None)
}

fn string(s: &str) -> Object {
    Object::String(s.as_bytes().to_vec(), StringFormat::Literal)
}

fn inked(p: [u8; 3]) -> bool {
    p != WHITE
}

fn dark(p: [u8; 3]) -> bool {
    p.iter().all(|&v| v < 128)
}

fn reddish(p: [u8; 3]) -> bool {
    p[0] > 150 && p[1] < 100 && p[2] < 100
}

const RED: [f32; 3] = [1.0, 0.0, 0.0];
const ALL: [u32; 4] = [0, 0, 200, 100];

#[test]
fn square_and_circle_respect_colours_inset_and_dashes() {
    let rect = [20.0, 20.0, 100.0, 80.0];
    let out = one(
        "Square",
        rect,
        dictionary! { "IC" => reals(&RED), "RD" => reals(&[10.0, 10.0, 10.0, 10.0]) },
    );
    assert_eq!(at(&out, 50, 50), [255, 0, 0]);
    assert_eq!(at(&out, 25, 50), WHITE);

    let out = one("Circle", rect, dictionary! { "IC" => reals(&RED) });
    assert_eq!(at(&out, 60, 50), [255, 0, 0]);
    assert_eq!(at(&out, 22, 22), WHITE);

    // Outline only, gray and CMYK colours.
    let out = one("Square", rect, dictionary! { "C" => reals(&[0.0]) });
    assert!(count(&out, [18, 45, 23, 55], inked) > 0);
    assert_eq!(at(&out, 60, 50), WHITE);
    let out = one(
        "Square",
        rect,
        dictionary! { "IC" => reals(&[0.0, 1.0, 1.0, 0.0]) },
    );
    assert!(reddish(at(&out, 60, 50)));

    // A dashed border leaves gaps that a solid one does not.
    let edge = |bs: Dictionary| {
        let out = one(
            "Square",
            rect,
            dictionary! { "C" => reals(&RED), "BS" => bs },
        );
        count(&out, [30, 20, 90, 24], reddish)
    };
    let solid = edge(dictionary! { "W" => 4 });
    let dashed = edge(dictionary! { "W" => 4, "S" => "D", "D" => vec![6.into(), 6.into()] });
    let default_dash = edge(dictionary! { "W" => 4, "S" => "D" });
    assert!(dashed > 0 && dashed < solid * 3 / 4, "{dashed} of {solid}");
    assert!(default_dash > 0 && default_dash < solid * 3 / 4);
}

#[test]
fn shapes_without_a_colour_or_area_draw_nothing() {
    let rect = [20.0, 20.0, 100.0, 80.0];
    for (subtype, extra) in [
        ("Square", Dictionary::new()),
        (
            "Line",
            dictionary! { "L" => reals(&[0.0, 0.0, 100.0, 100.0]) },
        ),
        (
            "Ink",
            dictionary! { "InkList" => vec![reals(&[0.0, 0.0, 50.0, 50.0])] },
        ),
        (
            "Polygon",
            dictionary! { "Vertices" => reals(&[0.0, 0.0, 9.0, 9.0]) },
        ),
        (
            "PolyLine",
            dictionary! { "Vertices" => reals(&[0.0, 0.0]), "C" => reals(&RED) },
        ),
        (
            "Highlight",
            dictionary! { "QuadPoints" => reals(&[0.0; 8]), "C" => reals(&RED) },
        ),
        ("Popup", dictionary! { "C" => reals(&RED) }),
    ] {
        let out = one(subtype, rect, extra);
        assert_eq!(count(&out, ALL, inked), 0, "{subtype}");
    }
}

#[test]
fn lines_and_polygons_follow_their_points() {
    let rect = [0.0, 0.0, 200.0, 100.0];
    let border = reals(&[0.0, 0.0, 4.0]);
    let out = one(
        "Line",
        rect,
        dictionary! {
            "L" => reals(&[20.0, 50.0, 180.0, 50.0]), "C" => reals(&RED),
            "Border" => border.clone(),
        },
    );
    assert!(reddish(at(&out, 100, 50)));
    assert_eq!(at(&out, 100, 70), WHITE);

    let triangle = reals(&[20.0, 20.0, 100.0, 80.0, 180.0, 20.0]);
    let out = one(
        "Polygon",
        rect,
        dictionary! { "Vertices" => triangle.clone(), "IC" => reals(&RED) },
    );
    assert!(reddish(at(&out, 100, 40)));

    // A polyline stays open: nothing along the bottom.
    let out = one(
        "PolyLine",
        rect,
        dictionary! { "Vertices" => triangle, "C" => reals(&RED), "Border" => border },
    );
    assert!(reddish(at(&out, 60, 50)));
    assert_eq!(at(&out, 100, 20), WHITE);

    // A single-point ink stroke is a dot.
    let out = one(
        "Ink",
        rect,
        dictionary! {
            "InkList" => vec![reals(&[50.0, 50.0]), reals(&[1.0])],
            "C" => reals(&RED), "BS" => dictionary! { "W" => 8 },
        },
    );
    assert!(reddish(at(&out, 50, 50)));
}

#[test]
fn text_markup_sits_on_its_quad() {
    // Top edge first, then bottom edge.
    let quad = reals(&[20.0, 70.0, 180.0, 70.0, 20.0, 30.0, 180.0, 30.0]);
    let mark = |subtype: &str| {
        one(
            subtype,
            [20.0, 30.0, 180.0, 70.0],
            dictionary! { "QuadPoints" => quad.clone(), "C" => reals(&RED) },
        )
    };
    let out = mark("Highlight");
    assert_eq!(at(&out, 100, 50), [255, 0, 0]);
    let out = mark("Underline");
    assert!(count(&out, [90, 30, 110, 36], inked) > 0);
    assert_eq!(count(&out, [90, 45, 110, 70], inked), 0);
    let out = mark("StrikeOut");
    assert!(count(&out, [90, 46, 110, 54], inked) > 0);
    assert_eq!(count(&out, [90, 30, 110, 40], inked), 0);
    let out = mark("Squiggly");
    assert!(count(&out, [20, 28, 180, 39], inked) > 100);
    assert_eq!(count(&out, [20, 45, 180, 70], inked), 0);
}

#[test]
fn note_icon_and_free_text_are_drawn() {
    let out = one("Text", [50.0, 50.0, 70.0, 70.0], Dictionary::new());
    assert!(near(at(&out, 66, 56), [255, 255, 0], 2));
    assert!(count(&out, [50, 50, 70, 70], dark) > 20);

    let rect = [10.0, 10.0, 190.0, 90.0];
    let free = |extra: Dictionary| one("FreeText", rect, extra);
    let out = free(dictionary! {
        "Contents" => string("MMMM\rMMMM"), "DA" => string("/Helv 20 Tf 0 g"),
        "IC" => reals(&[1.0, 1.0, 0.0]),
    });
    assert_eq!(at(&out, 180, 20), [255, 255, 0]);
    assert!(count(&out, [12, 40, 100, 90], dark) > 50, "text");

    // UTF-16BE and UTF-8 contents draw the same glyphs as Latin-1.
    let ink = |contents: &[u8]| {
        let out = free(dictionary! {
            "Contents" => Object::String(contents.to_vec(), StringFormat::Literal),
            "Border" => reals(&[0.0, 0.0, 0.0]),
        });
        count(&out, ALL, inked)
    };
    let latin = ink(b"Hi");
    assert!(latin > 10);
    assert_eq!(ink(&[0xFE, 0xFF, 0, b'H', 0, b'i']), latin);
    assert_eq!(ink(b"\xEF\xBB\xBFHi"), latin);
}

fn widget(rect: [f32; 4], extra: Dictionary) -> RenderedPage {
    one("Widget", rect, extra)
}

#[test]
fn check_boxes_and_radio_buttons_show_their_state() {
    let rect = [20.0, 20.0, 60.0, 60.0];
    let marks = |extra: Dictionary| count(&widget(rect, extra), [20, 20, 60, 60], dark);
    let on = marks(dictionary! { "FT" => "Btn", "AS" => "Yes" });
    assert!(on > 30, "{on}");
    assert!(marks(dictionary! { "FT" => "Btn", "V" => "Yes", "Ff" => 1 << 15 }) > 30);
    let caption = marks(dictionary! {
        "FT" => "Btn", "AS" => "Yes", "DA" => string("/ZaDb 10 Tf 0 g"),
        "MK" => dictionary! { "CA" => string("8") },
    });
    assert!(caption > 0 && caption < on);
    assert_eq!(marks(dictionary! { "FT" => "Btn", "AS" => "Off" }), 0);
    assert_eq!(marks(dictionary! { "FT" => "Btn" }), 0);
    assert_eq!(
        marks(dictionary! { "FT" => "Btn", "AS" => "Yes", "Ff" => 1 << 16 }),
        0
    );

    // /MK background and border.
    let out = widget(
        rect,
        dictionary! {
            "FT" => "Btn",
            "MK" => dictionary! { "BG" => reals(&[0.0, 1.0, 0.0]), "BC" => reals(&RED) },
            "BS" => dictionary! { "W" => 4 },
        },
    );
    assert_eq!(at(&out, 40, 40), [0, 255, 0]);
    assert_eq!(at(&out, 21, 40), [255, 0, 0]);
}

/// Mean x of the dark pixels of a text field holding `extra`.
fn text_centre(extra: Dictionary) -> Option<f32> {
    let mut d = dictionary! { "FT" => "Tx", "DA" => string("/Helv 12 Tf 0 g") };
    for (k, v) in extra.into_iter() {
        d.set(k, v);
    }
    let out = widget([20.0, 20.0, 180.0, 80.0], d);
    let xs: Vec<u32> = (20..180)
        .flat_map(|x| (20..80).map(move |y| (x, y)))
        .filter(|&(x, y)| dark(at(&out, x, y)))
        .map(|(x, _)| x)
        .collect();
    (!xs.is_empty()).then(|| xs.iter().sum::<u32>() as f32 / xs.len() as f32)
}

#[test]
fn text_fields_are_aligned_and_masked() {
    let value = |q: i64| dictionary! { "V" => string("MMM"), "Q" => q };
    let left = text_centre(value(0)).unwrap();
    let centre = text_centre(value(1)).unwrap();
    let right = text_centre(value(2)).unwrap();
    assert!(left < 60.0, "{left}");
    assert!((centre - 100.0).abs() < 8.0, "{centre}");
    assert!(right > 140.0, "{right}");

    assert!(text_centre(Dictionary::new()).is_none(), "no value");
    assert!(text_centre(dictionary! { "V" => string("") }).is_none());
    assert!(
        text_centre(dictionary! { "V" => string("secret"), "Ff" => 1 << 13 }).is_some(),
        "password shows asterisks"
    );
    // A list box shows the first entry of an array value.
    let list = dictionary! { "FT" => "Ch", "V" => vec![string("MMM"), string("x")] };
    assert!(text_centre(list).is_some());
}

#[test]
fn multiline_fields_break_lines() {
    let field = |flags: i64| {
        widget(
            [20.0, 10.0, 180.0, 90.0],
            dictionary! {
                "FT" => "Tx", "Ff" => flags, "V" => string("MMMM\nMMMM\nMMMM"),
            },
        )
    };
    // Automatic size; the third line only shows in a multiline field.
    let multi = field(1 << 12);
    assert!(count(&multi, [20, 45, 180, 90], dark) > 40);
    let single = field(0);
    assert_eq!(count(&single, [20, 65, 180, 90], dark), 0);
    assert!(count(&single, [20, 40, 180, 60], dark) > 10);
}

#[test]
fn need_appearances_rebuilds_a_stale_field_from_the_form_defaults() {
    let form = |need: bool| {
        dictionary! {
            "NeedAppearances" => need,
            "DA" => string("/F1 14 Tf 0 g"),
            "DR" => dictionary! { "Font" => dictionary! { "F1" => dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            } } },
        }
    };
    // The field type and value are inherited from /Parent.
    let field = || {
        annot(
            "Widget",
            [20.0, 20.0, 180.0, 80.0],
            dictionary! {
                "Parent" => dictionary! { "FT" => "Tx", "V" => string("MMMM") },
            },
        )
    };
    let out = page_with(vec![field()], Some(form(true)));
    assert!(count(&out, ALL, dark) > 40);
    let out = page_with(vec![field()], Some(form(false)));
    assert!(count(&out, ALL, dark) > 40, "no /AP: still generated");
}
