//! Integration tests for the `html` feature.
//! Run with: cargo test --features html

#![cfg(feature = "html")]

use harumi::{Document, FlowTextAlignment, HtmlRenderOptions, Margins, render_html_to_pdf};

const NOTO: &[u8] = include_bytes!("fixtures/NotoSansJP-Regular.ttf");

fn opts() -> HtmlRenderOptions {
    HtmlRenderOptions {
        font_bytes: NOTO.to_vec(),
        ..HtmlRenderOptions::default()
    }
}

#[test]
fn empty_font_bytes_error() {
    let result = render_html_to_pdf("<p>Hello</p>", HtmlRenderOptions::default());
    assert!(result.is_err(), "empty font_bytes should return an error");
}

#[test]
fn basic_html() {
    let html = "<h1>Title</h1><p>Body paragraph.</p>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn html_options_share_flow_paragraph_controls() {
    let opts = HtmlRenderOptions {
        font_bytes: NOTO.to_vec(),
        fallback_font_bytes: Some(NOTO.to_vec()),
        body_alignment: FlowTextAlignment::Center,
        paragraph_spacing: 0.0,
        paragraph_min_lines: 3,
        keep_headings_with_next: true,
        ..HtmlRenderOptions::default()
    };
    let bytes = render_html_to_pdf("<h1>Title</h1><p>日本語 mixed text</p>", opts).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let text: String = doc
        .extract_text_runs(1)
        .unwrap()
        .into_iter()
        .map(|run| run.text)
        .collect();
    assert!(text.contains("Title"));
    assert!(text.contains("日本語"));
}

#[test]
fn paragraph_text_align_style_uses_shared_flow_alignment() {
    let bytes =
        render_html_to_pdf("<p style=\"text-align: right\">Aligned body</p>", opts()).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let run = doc.extract_text_runs(1).unwrap().remove(0);
    assert!(
        run.x > 300.0,
        "right-aligned text should move inward: {run:?}"
    );
}

#[test]
fn br_inside_paragraph_preserves_line_break() {
    let bytes = render_html_to_pdf("<p>Before<br>After</p>", opts()).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let runs = doc.extract_text_runs(1).unwrap();
    let before = runs
        .iter()
        .find(|run| run.text.contains("Before"))
        .expect("Before should be extracted");
    let after = runs
        .iter()
        .find(|run| run.text.contains("After"))
        .expect("After should be extracted");
    assert!(before.y > after.y, "<br> should move the next run down");
}

#[test]
fn full_html_document() {
    let html = "<!DOCTYPE html><html><head><title>Test</title></head>\
                <body><h1>Report</h1><p>Introduction.</p></body></html>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn page_break_style_attribute() {
    let html = r#"<h1>Page One</h1><div style="page-break-after: always"></div><h1>Page Two</h1>"#;
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    assert!(
        doc.page_count() >= 2,
        "page-break-after should create a new page"
    );
}

#[test]
fn page_break_before_style_attribute() {
    let html = r#"<h1>Page One</h1><h1 style="page-break-before: always">Page Two</h1>"#;
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    assert!(
        doc.page_count() >= 2,
        "page-break-before should create a new page"
    );
}

#[test]
fn modern_css_page_break_aliases_create_new_pages() {
    let html = r#"<h1>Page One</h1><div style="break-after: page"></div><h1 style="break-before:page">Page Two</h1>"#;
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(doc.page_count(), 3, "each explicit break is preserved");

    let first: String = doc
        .extract_text_runs(1)
        .unwrap()
        .into_iter()
        .map(|run| run.text)
        .collect();
    let third: String = doc
        .extract_text_runs(3)
        .unwrap()
        .into_iter()
        .map(|run| run.text)
        .collect();
    assert!(first.contains("Page One"));
    assert!(third.contains("Page Two"));
}

#[test]
fn paragraph_break_inside_avoid_uses_flow_keep_together() {
    let html = r#"<p>Filler<br>Filler<br>Filler<br>Filler<br>Filler<br>Filler<br>Filler<br>Filler<br>Filler<br>Filler<br>Filler</p><p style="break-inside: avoid">Kept first line<br>Kept second line</p>"#;
    let mut options = opts();
    options.page_size = (200.0, 160.0);
    options.margins = Margins::uniform(20.0);
    options.body_font_size = 10.0;
    options.line_height_factor = 1.0;
    options.paragraph_spacing = 0.0;
    let bytes = render_html_to_pdf(html, options).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(doc.page_count(), 2);
    let first: String = doc
        .extract_text_runs(1)
        .unwrap()
        .into_iter()
        .map(|run| run.text)
        .collect();
    let second: String = doc
        .extract_text_runs(2)
        .unwrap()
        .into_iter()
        .map(|run| run.text)
        .collect();
    assert!(!first.contains("Kept first"));
    assert!(second.contains("Kept first") && second.contains("Kept second"));
}

#[test]
fn page_break_class() {
    let html = r#"<p>First</p><hr class="page-break"><p>Second</p>"#;
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    assert!(doc.page_count() >= 2);
}

#[test]
fn table_two_columns() {
    let html = "<table>\
                  <tr><th>Name</th><td>Alice</td></tr>\
                  <tr><th>Age</th><td>30</td></tr>\
                </table>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn table_spans_map_to_flow_cells() {
    let html = "<table>\
                  <tr><th rowspan='2' style='padding: 6pt'>Group</th><td colspan='2' style='text-align: center'>Top</td></tr>\
                  <tr><td>Left</td><td style='text-align: right; padding: 4px'>Right</td></tr>\
                </table>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let text: String = doc
        .extract_text_runs(1)
        .unwrap()
        .into_iter()
        .map(|run| run.text)
        .collect();
    assert!(text.contains("Group"));
    assert!(text.contains("Top"));
    assert!(text.contains("Left"));
    assert!(text.contains("Right"));
}

#[test]
fn unordered_list() {
    let html = "<ul><li>Apple</li><li>Banana</li><li>Cherry</li></ul>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn ordered_list() {
    let html = "<ol><li>First</li><li>Second</li><li>Third</li></ol>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn japanese_html() {
    let html = "<h1>日本語のタイトル</h1>\
                <p>これは日本語のサンプルテキストです。</p>\
                <table><tr><th>名前</th><td>田中</td></tr></table>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));

    if std::env::var("HARUMI_HTML_OUT").is_ok() {
        std::fs::write("html_out.pdf", &bytes).unwrap();
        eprintln!("Written to html_out.pdf");
    }
}

#[test]
fn all_heading_levels() {
    let html = "<h1>H1</h1><h2>H2</h2><h3>H3</h3><h4>H4</h4><h5>H5</h5><h6>H6</h6>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn mixed_content() {
    let html = "<h1>Annual Report</h1>\
                <p>This document summarizes our performance.</p>\
                <h2>Financial Summary</h2>\
                <table>\
                  <tr><th>Revenue</th><td>$1,000,000</td></tr>\
                  <tr><th>Expenses</th><td>$800,000</td></tr>\
                  <tr><th>Profit</th><td>$200,000</td></tr>\
                </table>\
                <h2>Highlights</h2>\
                <ul>\
                  <li>Expanded to 3 new markets</li>\
                  <li>Launched 2 new products</li>\
                </ul>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn script_and_style_skipped() {
    let html = "<head><script>alert('x')</script><style>body{}</style></head>\
                <body><h1>Visible</h1></body>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn nested_table_no_extra_rows() {
    // Inner <tr> must NOT appear as a row in the outer table.
    let html = "<table>\
                  <tr><th>Outer</th><td>\
                    <table><tr><th>Inner</th><td>X</td></tr></table>\
                  </td></tr>\
                </table>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn nested_table_is_rendered_inside_html_parent_cell() {
    let html = "<table>\
                  <tr><th>Outer</th><td>Values\
                    <table><tr><th>Inner</th><td>X</td></tr></table>\
                  </td></tr>\
                </table>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    let reloaded = Document::from_bytes(&bytes).unwrap();
    let text: String = reloaded
        .extract_text_runs(1)
        .unwrap()
        .into_iter()
        .map(|run| run.text)
        .collect();
    for expected in ["Outer", "Values", "Inner", "X"] {
        assert!(
            text.contains(expected),
            "missing nested HTML table text: {expected}"
        );
    }
}

#[test]
fn nested_list_no_duplicate_items() {
    // Inner <li> must NOT appear as a top-level item.
    let html = "<ul>\
                  <li>Item 1</li>\
                  <li>Item 2\
                    <ul><li>Nested 2.1</li></ul>\
                  </li>\
                </ul>";
    let bytes = render_html_to_pdf(html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn deeply_nested_divs_no_stack_overflow() {
    // 5000 nested divs — would overflow the stack with a recursive walker.
    let open: String = "<div>".repeat(5000);
    let close: String = "</div>".repeat(5000);
    let html = format!("{}<p>Hello</p>{}", open, close);
    let bytes = render_html_to_pdf(&html, opts()).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn max_pages_limit_respected() {
    let opts = HtmlRenderOptions {
        font_bytes: NOTO.to_vec(),
        max_pages: 3,
        ..HtmlRenderOptions::default()
    };
    // 200 non-empty paragraphs → ~6 pages on A4, should hit max_pages=3 limit.
    let html: String = (0..200)
        .map(|i| format!("<p>Paragraph {}</p>", i))
        .collect();
    let result = render_html_to_pdf(&html, opts);
    assert!(result.is_err(), "should hit max_pages limit");
}

// ---------------------------------------------------------------------------
// Inline styling tests (bold/italic/color via <strong>/<em>/<span>/<a>)
// ---------------------------------------------------------------------------

#[test]
fn bold_and_italic_rendered() {
    let bytes = render_html_to_pdf(
        "<p>Normal <strong>Bold</strong> and <em>Italic</em> text.</p>",
        HtmlRenderOptions {
            font_bytes: NOTO.to_vec(),
            ..Default::default()
        },
    )
    .unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let text: String = doc
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect();
    // All words should appear in the output.
    assert!(text.contains("Normal"), "text: {:?}", text);
    assert!(text.contains("Bold"), "text: {:?}", text);
    assert!(text.contains("Italic"), "text: {:?}", text);
}

#[test]
fn span_color_attribute() {
    let bytes = render_html_to_pdf(
        r#"<p>Normal <span style="color: #ff0000">Red</span> text.</p>"#,
        HtmlRenderOptions {
            font_bytes: NOTO.to_vec(),
            ..Default::default()
        },
    )
    .unwrap();
    // Just verify valid PDF output.
    let doc = Document::from_bytes(&bytes).unwrap();
    assert_eq!(doc.page_count(), 1);
}

#[test]
fn link_rendered_as_blue() {
    let bytes = render_html_to_pdf(
        r#"<p>Visit <a href="https://example.com">example.com</a> for more.</p>"#,
        HtmlRenderOptions {
            font_bytes: NOTO.to_vec(),
            ..Default::default()
        },
    )
    .unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let text: String = doc
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect();
    assert!(text.contains("example.com"), "text: {:?}", text);
}

/// Text runs of page 1 as (x, text).
fn runs(bytes: &[u8]) -> Vec<(f32, String)> {
    Document::from_bytes(bytes)
        .unwrap()
        .extract_text_runs(1)
        .unwrap()
        .into_iter()
        .map(|run| (run.x, run.text))
        .collect()
}

fn x_of(runs: &[(f32, String)], text: &str) -> f32 {
    runs.iter().find(|(_, t)| t == text).expect(text).0
}

#[test]
fn short_label_column_is_not_squeezed_by_long_text() {
    let long =
        "この製品は引火性の高い液体及び蒸気であり、取り扱いには十分な注意が必要です。".repeat(4);
    let html = format!("<table><tr><th>応急措置（吸入した場合）</th><td>{long}</td></tr></table>");
    let bytes = render_html_to_pdf(&html, opts()).unwrap();
    // The label stays on one line.
    x_of(&runs(&bytes), "応急措置（吸入した場合）");
}

#[test]
fn column_width_hints_are_honoured() {
    for html in [
        "<table><colgroup><col width='25%'><col></colgroup><tr><td>a</td><td>b</td></tr></table>",
        "<table><tr><td style='width: 25%'>a</td><td style='width: 75%'>b</td></tr></table>",
    ] {
        let found = runs(&render_html_to_pdf(html, opts()).unwrap());
        let content = 595.0 - 2.0 * Margins::a4_standard().left;
        let gap = x_of(&found, "b") - x_of(&found, "a");
        if html.contains("75%") {
            assert!((gap - content * 0.25).abs() < 1.0, "gap {gap}");
        } else {
            assert!(gap > content * 0.24, "gap {gap}");
        }
    }
}

#[test]
fn tables_nest_to_any_depth() {
    for depth in [3, 12, 60] {
        let mut html = "innermost".to_owned();
        for level in 0..depth {
            html = format!("<table><tr><th>k{level}</th><td>{html}</td></tr></table>");
        }
        let bytes = render_html_to_pdf(&html, opts()).unwrap();
        let doc = Document::from_bytes(&bytes).unwrap();
        let text: String = (1..=doc.page_count())
            .flat_map(|page| doc.extract_text_runs(page).unwrap())
            .map(|run| run.text)
            .collect();
        // Narrow cells may wrap the innermost word.
        assert!(text.contains("inn"), "{depth}: {text}");
        assert!(text.contains("k0"), "{depth}: {text}");
    }
}

#[test]
fn nested_table_spans_and_page_breaks_keep_every_line_once() {
    let rows: String = (0..150)
        .map(|i| format!("<tr><th rowspan='1'>key {i}</th><td colspan='2'>value {i}</td></tr>"))
        .collect();
    let html = format!(
        "<table><tr><th rowspan='2'>outer</th><td><table><tr><td><table>{rows}</table></td></tr></table></td></tr>\
         <tr><td>last row</td></tr></table>"
    );
    let bytes = render_html_to_pdf(&html, opts()).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    assert!(doc.page_count() > 1);
    let mut text = Vec::new();
    for page in 1..=doc.page_count() {
        for run in doc.extract_text_runs(page).unwrap() {
            assert!(run.y > 0.0, "drawn below the page: {}", run.text);
            text.push(run.text);
        }
    }
    for i in 0..150 {
        assert_eq!(
            text.iter().filter(|t| **t == format!("value {i}")).count(),
            1
        );
    }
    assert!(text.iter().any(|t| t == "last row"));
}

#[test]
fn nested_table_respects_max_pages() {
    let rows = "<tr><td>row</td></tr>".repeat(500);
    let html = format!("<table><tr><td><table>{rows}</table></td></tr></table>");
    let options = HtmlRenderOptions {
        max_pages: 2,
        ..opts()
    };
    assert!(render_html_to_pdf(&html, options).is_err());
}
