#![cfg(feature = "image")]

use harumi::{Document, PageImage, PageImageFormat};

const JPEG: &[u8] = include_bytes!("fixtures/red_1x1.jpg");
const PNG: &[u8] = include_bytes!("fixtures/red_1x1.png");

fn roundtrip(image_bytes: &[u8]) -> PageImage {
    let mut doc = Document::new((10.0, 10.0)).unwrap();
    doc.page(1)
        .unwrap()
        .add_image(image_bytes, [0.0, 0.0, 10.0, 10.0])
        .unwrap();
    let pdf_bytes = doc.save_to_bytes().unwrap();

    let reloaded = Document::from_bytes(&pdf_bytes).unwrap();
    reloaded.extract_page_image(1).unwrap()
}

#[test]
fn extract_jpeg_roundtrip() {
    let img = roundtrip(JPEG);
    assert_eq!(img.format, PageImageFormat::Jpeg);
    assert!(
        img.bytes.starts_with(b"\xff\xd8\xff"),
        "should be JPEG magic bytes"
    );
    assert_eq!(img.width, 1);
    assert_eq!(img.height, 1);
}

#[test]
fn extract_png_roundtrip() {
    let img = roundtrip(PNG);
    assert_eq!(img.format, PageImageFormat::Png);
    assert!(
        img.bytes.starts_with(&[0x89, b'P', b'N', b'G']),
        "should be PNG magic bytes"
    );
    assert_eq!(img.width, 1);
    assert_eq!(img.height, 1);
}

#[test]
fn extract_multiple_xobjects_returns_largest() {
    // Add two images; the second (PNG, 1×1) and first (JPEG, 1×1) are the same size.
    // extract_page_image must not error — it returns one of them.
    let mut doc = Document::new((20.0, 10.0)).unwrap();
    let mut page = doc.page(1).unwrap();
    page.add_image(JPEG, [0.0, 0.0, 10.0, 10.0]).unwrap();
    page.add_image(PNG, [10.0, 0.0, 10.0, 10.0]).unwrap();

    let pdf_bytes = doc.save_to_bytes().unwrap();
    let reloaded = Document::from_bytes(&pdf_bytes).unwrap();
    // Must succeed — either image is acceptable.
    let img = reloaded.extract_page_image(1).unwrap();
    assert!(img.width > 0 && img.height > 0);
}

#[test]
fn extract_no_image_returns_error() {
    // A blank PDF page has no Image XObject.
    let doc = Document::new((100.0, 100.0)).unwrap();
    let err = doc.extract_page_image(1).unwrap_err();
    match err {
        harumi::Error::InvalidInput(msg) => {
            assert!(
                msg.contains("no Image XObject"),
                "unexpected message: {msg}"
            );
        }
        other => panic!("expected InvalidInput, got {other:?}"),
    }
}

#[test]
fn extract_page_not_found() {
    let doc = Document::new((100.0, 100.0)).unwrap();
    let err = doc.extract_page_image(99).unwrap_err();
    assert!(matches!(err, harumi::Error::PageNotFound(99)));
}

#[test]
fn extract_all_images_returns_both() {
    // Add two images of different formats on the same page.
    let mut doc = Document::new((20.0, 10.0)).unwrap();
    let mut page = doc.page(1).unwrap();
    page.add_image(JPEG, [0.0, 0.0, 10.0, 10.0]).unwrap();
    page.add_image(PNG, [10.0, 0.0, 10.0, 10.0]).unwrap();

    let pdf_bytes = doc.save_to_bytes().unwrap();
    let reloaded = Document::from_bytes(&pdf_bytes).unwrap();
    let images = reloaded.extract_page_images(1).unwrap();

    assert_eq!(images.len(), 2, "should return both images");
    // Check that we got both formats (order may vary).
    let has_jpeg = images.iter().any(|img| img.format == PageImageFormat::Jpeg);
    let has_png = images.iter().any(|img| img.format == PageImageFormat::Png);
    assert!(has_jpeg, "should have JPEG format");
    assert!(has_png, "should have PNG format");
}

#[test]
fn extract_all_images_no_image_returns_error() {
    // A blank PDF page has no Image XObject.
    let doc = Document::new((100.0, 100.0)).unwrap();
    let err = doc.extract_page_images(1).unwrap_err();
    match err {
        harumi::Error::InvalidInput(msg) => {
            assert!(
                msg.contains("no Image XObject"),
                "unexpected message: {msg}"
            );
        }
        other => panic!("expected InvalidInput, got {other:?}"),
    }
}

#[test]
fn extract_all_images_page_not_found() {
    let doc = Document::new((100.0, 100.0)).unwrap();
    let err = doc.extract_page_images(99).unwrap_err();
    assert!(matches!(err, harumi::Error::PageNotFound(99)));
}

/// A one-page PDF drawing `content`, with `image` as `/Im` inside a form
/// `/Fm` (scaled by 2) that the page can draw.
fn raw_page(image: lopdf::Stream, content: &str) -> Document {
    use lopdf::{Object, Stream, dictionary};
    let mut pdf = lopdf::Document::load_mem(
        &Document::new((100.0, 100.0))
            .unwrap()
            .save_to_bytes()
            .unwrap(),
    )
    .unwrap();
    let image = pdf.add_object(image);
    let form = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 50.into(), 50.into()],
            "Matrix" => vec![2.into(), 0.into(), 0.into(), 2.into(), 0.into(), 0.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Im" => image } },
        },
        b"q 10 0 0 10 5 5 cm /Im Do Q".to_vec(),
    ));
    let content = pdf.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let page = *pdf.get_pages().get(&1).unwrap();
    let page = pdf.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    page.set("Contents", content);
    page.set(
        "Resources",
        Object::Dictionary(dictionary! {
            "XObject" => dictionary! { "Fm" => form, "Im" => image },
        }),
    );
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();
    Document::from_bytes(&bytes).unwrap()
}

fn indexed_image(width: i64, height: i64, data: &[u8]) -> lopdf::Stream {
    use lopdf::{Object, Stream, dictionary};
    Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image",
            "Width" => width, "Height" => height, "BitsPerComponent" => 1,
            "ColorSpace" => vec![
                "Indexed".into(),
                "DeviceRGB".into(),
                1.into(),
                Object::string_literal(vec![255, 0, 0, 0, 0, 255]),
            ],
        },
        data.to_vec(),
    )
}

fn pixels(image: &PageImage) -> Vec<u8> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(&image.bytes))
        .read_info()
        .unwrap();
    let mut out = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut out).unwrap();
    out
}

#[test]
fn image_inside_a_form_is_found_with_its_position() {
    let doc = raw_page(indexed_image(2, 1, &[0b0100_0000]), "/Fm Do /Fm Do");
    let images = doc.extract_page_images(1).unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].bbox, Some([10.0, 10.0, 20.0, 20.0]));
    assert_eq!(pixels(&images[0]), [255, 0, 0, 0, 0, 255]);
}

#[test]
fn inline_stencil_mask_is_extracted() {
    let doc = raw_page(
        indexed_image(1, 1, &[0]),
        "q 8 0 0 1 0 0 cm BI /W 8 /H 1 /IM true /F /AHx ID 0F> EI Q",
    );
    let images = doc.extract_page_images(1).unwrap();
    assert_eq!((images[0].width, images[0].height), (8, 1));
    // Sample 0 paints (black).
    assert_eq!(pixels(&images[0]), [0, 0, 0, 0, 255, 255, 255, 255]);
}

#[test]
fn image_no_page_draws_is_not_reported() {
    let doc = raw_page(indexed_image(1, 1, &[0]), "");
    assert!(doc.extract_page_images(1).is_err());
}

#[test]
fn huge_declared_size_is_refused() {
    let doc = raw_page(indexed_image(100_000, 100_000, &[0]), "/Im Do");
    assert!(doc.extract_page_image(1).is_err());
}
