//! Layout analysis behind `Document::extract_as_markdown`.

use harumi::{Document, FontHandle};

/// A page built from `(text, x, y, size)` runs, saved and read back.
fn page(runs: &[(&str, f32, f32, f32)], lines: &[[f32; 4]]) -> String {
    let font_bytes = std::fs::read("tests/fixtures/NotoSansJP-Regular.ttf").unwrap();
    let mut doc = Document::new((595.0, 842.0)).unwrap();
    let font: FontHandle = doc.embed_font(&font_bytes).unwrap();
    for &(text, x, y, size) in runs {
        doc.page(1)
            .unwrap()
            .add_text(text, font, [x, y], size, [0.0; 3])
            .unwrap();
    }
    #[cfg(feature = "draw")]
    for &[x0, y0, x1, y1] in lines {
        doc.page(1)
            .unwrap()
            .add_line([x0, y0], [x1, y1], [0.0; 3], 0.5, 1.0)
            .unwrap();
    }
    #[cfg(not(feature = "draw"))]
    let _ = lines;
    let bytes = doc.save_to_bytes().unwrap();
    Document::from_bytes(&bytes)
        .unwrap()
        .extract_as_markdown(1)
        .unwrap()
}

#[test]
fn columns_are_read_one_after_the_other() {
    let mut runs = vec![("A title across both columns of the page", 72.0, 780.0, 20.0)];
    let rows: Vec<f32> = (0..6).map(|i| 720.0 - 14.0 * i as f32).collect();
    for &y in &rows {
        runs.push(("left column of running text", 72.0, y, 10.0));
        runs.push(("right column of running text", 320.0, y, 10.0));
    }
    let markdown = page(&runs, &[]);
    assert!(markdown.starts_with("# A title"), "{markdown}");
    let last_left = markdown.rfind("left column").unwrap();
    let first_right = markdown.find("right column").unwrap();
    assert!(last_left < first_right, "{markdown}");
}

#[test]
fn wrapped_lines_join_into_a_paragraph() {
    let markdown = page(
        &[
            ("A long sentence that is bro-", 72.0, 700.0, 10.0),
            ("ken across two lines.", 72.0, 688.0, 10.0),
            ("A second paragraph after space.", 72.0, 640.0, 10.0),
        ],
        &[],
    );
    assert_eq!(
        markdown,
        "A long sentence that is broken across two lines.\n\nA second paragraph after space."
    );
}

#[test]
fn aligned_columns_become_a_table() {
    let markdown = page(
        &[
            ("Name", 72.0, 700.0, 10.0),
            ("Count", 250.0, 700.0, 10.0),
            ("Apples", 72.0, 686.0, 10.0),
            ("12", 250.0, 686.0, 10.0),
            ("Pears", 72.0, 672.0, 10.0),
            ("7", 250.0, 672.0, 10.0),
        ],
        &[],
    );
    assert_eq!(
        markdown,
        "| Name | Count |\n| --- | --- |\n| Apples | 12 |\n| Pears | 7 |"
    );
}

#[cfg(feature = "draw")]
#[test]
fn ruled_cells_keep_their_spans() {
    let markdown = page(
        &[
            ("Both years", 80.0, 706.0, 10.0),
            ("2025", 80.0, 686.0, 10.0),
            ("2026", 180.0, 686.0, 10.0),
            ("10", 80.0, 666.0, 10.0),
            ("20", 180.0, 666.0, 10.0),
        ],
        &[
            [72.0, 720.0, 272.0, 720.0],
            [72.0, 700.0, 272.0, 700.0],
            [72.0, 680.0, 272.0, 680.0],
            [72.0, 660.0, 272.0, 660.0],
            [72.0, 660.0, 72.0, 720.0],
            [172.0, 660.0, 172.0, 700.0],
            [272.0, 660.0, 272.0, 720.0],
        ],
    );
    assert!(
        markdown.contains("<td colspan=\"2\">Both years</td>"),
        "{markdown}"
    );
    assert!(markdown.contains("<td>2026</td>"), "{markdown}");
}
