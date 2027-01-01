//! `RenderedPage::pixel_to_page` maps pixels back to drawing coordinates.
#![cfg(all(feature = "render", feature = "draw"))]

use harumi::{Color, Document, RenderOptions, RenderRegion};

/// Centre of the dark pixels, in page coordinates.
fn dark_centre(doc: &Document, opts: &RenderOptions) -> (f32, f32) {
    let page = doc.render_page(1, opts).unwrap();
    let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
    for (i, px) in page.data.chunks(4).enumerate() {
        if px[0] < 128 {
            sx += (i % page.width as usize) as f32 + 0.5;
            sy += (i / page.width as usize) as f32 + 0.5;
            n += 1.0;
        }
    }
    assert!(n > 0.0, "the square is not visible");
    let (x, y) = (sx / n, sy / n);
    let [a, b, c, d, e, f] = page.pixel_to_page;
    (a * x + c * y + e, b * x + d * y + f)
}

#[test]
fn maps_back_through_crop_rotation_scale_and_region() {
    for rotate in [0, 90, 180, 270] {
        let mut doc = Document::new((200.0, 120.0)).unwrap();
        let mut page = doc.page(1).unwrap();
        page.add_rect([60.0, 40.0, 10.0, 10.0], Color::Rgb([0.0; 3]), 1.0)
            .unwrap();
        page.set_crop_box([20.0, 10.0, 150.0, 100.0]).unwrap();
        doc.rotate_page(1, rotate).unwrap();
        let doc = Document::from_bytes(&doc.save_to_bytes().unwrap()).unwrap();

        let full = RenderOptions::new().with_scale(2.0);
        let (w, h) = doc.render_size(1, &full).unwrap();
        let region = full
            .clone()
            .with_region(RenderRegion::new(5, 7, w - 5, h - 7));
        for opts in [full, region] {
            let (x, y) = dark_centre(&doc, &opts);
            assert!(
                (x - 65.0).abs() < 0.3 && (y - 45.0).abs() < 0.3,
                "rotate {rotate}: ({x}, {y})"
            );
        }
    }
}
