//! Helpers shared by the render test files.
#![allow(dead_code)]

use harumi::{Document, RenderOptions, RenderedPage};
use lopdf::{Dictionary, Object, Stream, dictionary};

/// One-page 200×100 pt PDF. `build` can add objects and returns the page
/// resources and extra page keys; `catalog` adds keys to the catalog.
pub fn pdf(
    content: &str,
    build: impl FnOnce(&mut lopdf::Document) -> (Dictionary, Dictionary),
    catalog: Dictionary,
) -> Vec<u8> {
    let mut doc = lopdf::Document::with_version("1.7");
    let (resources, extra) = build(&mut doc);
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
    let mut cat = dictionary! { "Type" => "Catalog", "Pages" => pages_id };
    for (k, v) in catalog.into_iter() {
        cat.set(k, v);
    }
    let cat = doc.add_object(cat);
    doc.trailer.set("Root", cat);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

pub fn render(bytes: &[u8]) -> RenderedPage {
    Document::from_bytes(bytes)
        .unwrap()
        .render_page(1, &RenderOptions::new())
        .unwrap()
}

/// RGB at PDF user-space position `(x, y)` (origin bottom-left).
pub fn at(page: &RenderedPage, x: u32, y: u32) -> [u8; 3] {
    let i = (99 - y) as usize * page.stride + x as usize * 4;
    page.data[i..i + 3].try_into().unwrap()
}

/// Pixels in the PDF-space rectangle `[x0, y0, x1, y1]` matching `keep`.
pub fn count(page: &RenderedPage, r: [u32; 4], keep: impl Fn([u8; 3]) -> bool) -> usize {
    (r[0]..r[2])
        .flat_map(|x| (r[1]..r[3]).map(move |y| (x, y)))
        .filter(|&(x, y)| keep(at(page, x, y)))
        .count()
}

pub fn near(a: [u8; 3], b: [u8; 3], tol: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tol)
}

pub fn reals(v: &[f32]) -> Object {
    Object::Array(v.iter().map(|&x| Object::Real(x.into())).collect())
}

pub const WHITE: [u8; 3] = [255, 255, 255];
