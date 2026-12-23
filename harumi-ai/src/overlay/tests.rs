use super::*;
use crate::OverflowStrategy;
use harumi::{Face, LayoutRegionRole};

#[test]
fn form_label_separator_and_value_are_separate_cells() {
    // "　製品名" … "：" … "(+)-ジ-…" on one baseline, 10pt text.
    assert!(cell_break_between(
        90.0,
        10.0,
        "　製品名",
        197.0,
        10.0,
        "："
    ));
    assert!(cell_break_between(207.0, 10.0, "：", 212.0, 10.0, "(+)-ジ"));
    // Adjacent glyph runs of one phrase stay together.
    assert!(!cell_break_between(100.0, 10.0, "製品", 101.0, 10.0, "名"));
    // A normal word space does not split.
    assert!(!cell_break_between(
        100.0, 10.0, "Product", 103.0, 10.0, "name"
    ));
}

#[test]
fn separator_detection() {
    assert!(is_separator_text("："));
    assert!(is_separator_text(" : "));
    assert!(!is_separator_text("：値"));
    assert!(!is_separator_text("・"));
    assert!(!is_separator_text(""));
}

fn narrow_line() -> OverlayLine {
    OverlayLine {
        x: 10.0,
        y: 20.0,
        right: 22.0,
        col_right: 22.0,
        line_height: 10.0,
        is_heading: false,
        is_bold: false,
        color: [0.0; 3],
        opacity: 1.0,
        is_italic: false,
        page_width: 100.0,
        text: "x".to_owned(),
        fragment_texts: vec!["x".to_owned()],
        style_spans: vec![],
        font_size: 10.0,
        normalized_font_size: 10.0,
        region_usable_right: 22.0,
        region_role: LayoutRegionRole::Unknown,
        rotation_degrees: 0.0,
        source_rect: [10.0, 20.0, 12.0, 10.0],
        is_skip: false,
        para_lines: 1,
        line_pitch: 0.0,
    }
}

#[test]
fn narrow_region_is_not_expanded_to_fifty_points() {
    assert_eq!(available_width(&narrow_line()), 12.0);
}

#[test]
fn adjacent_cjk_fragments_do_not_gain_space() {
    assert!(!needs_space_between('日', '本', 0.1, 10.0));
    assert!(needs_space_between('日', '本', 9.0, 10.0));
}

#[test]
fn translated_text_keeps_proportional_mixed_styles() {
    let plain = TextStyle {
        color: [0.0, 0.0, 0.0],
        opacity: 1.0,
        is_bold: false,
        is_italic: false,
    };
    let bold = TextStyle {
        is_bold: true,
        color: [1.0, 0.0, 0.0],
        ..plain
    };
    let runs = translation_style_runs(
        "abcdef",
        &[
            StyleSpan {
                source_len: 2,
                style: plain,
            },
            StyleSpan {
                source_len: 4,
                style: bold,
            },
        ],
        plain,
    );
    assert_eq!(
        runs,
        vec![("ab".to_owned(), plain), ("cdef".to_owned(), bold)]
    );
}

#[test]
fn cover_requires_non_empty_translation() {
    let translations = vec![String::new(), "  ".to_owned(), "translated".to_owned()];
    assert!(!has_translation(Some(&translations), 0));
    assert!(!has_translation(Some(&translations), 1));
    assert!(has_translation(Some(&translations), 2));
    assert!(!has_translation(None, 0));
}

#[test]
fn uncovered_chars_are_distinct_and_preserve_order() {
    let face = Face::parse(
        include_bytes!("../../../tests/fixtures/NotoSansJP-Regular.ttf"),
        0,
    )
    .unwrap();
    let missing = uncovered_chars("🙂🙂؟", &[&face]);
    assert_eq!(missing, vec!['🙂', '؟']);
}

fn para_line(y: f32, right: f32, text: &str) -> OverlayLine {
    OverlayLine {
        x: 50.0,
        y,
        right,
        col_right: right,
        region_usable_right: 300.0,
        text: text.to_owned(),
        fragment_texts: vec![text.to_owned()],
        source_rect: [50.0, y + 8.0, right - 50.0, 10.0],
        ..narrow_line()
    }
}

#[test]
fn paragraph_join_spacing() {
    assert_eq!(join_paragraph_text("hello", "world"), "hello world");
    assert_eq!(join_paragraph_text("日本", "語"), "日本語");
    assert_eq!(join_paragraph_text("co-", "operate"), "co-operate");
}

#[test]
fn full_lines_of_one_paragraph_are_merged() {
    let lines = vec![
        para_line(500.0, 300.0, "本製品は試験研究用であり、"),
        para_line(486.0, 300.0, "それ以外の用途には使用しないで"),
        para_line(472.0, 180.0, "ください。"),
    ];
    let merged = merge_paragraph_lines(lines, 300.0);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].para_lines, 3);
    assert!((merged[0].line_pitch - 14.0).abs() < 0.01);
    assert!(merged[0].text.starts_with("本製品は"));
    assert!(merged[0].text.ends_with("ください。"));
}

#[test]
fn sentence_end_and_short_lines_are_not_merged() {
    // Upper line ends a sentence.
    let lines = vec![
        para_line(500.0, 300.0, "最初の文です。"),
        para_line(486.0, 300.0, "次の文"),
    ];
    assert_eq!(merge_paragraph_lines(lines, 300.0).len(), 2);
    // Upper line is short (not filled to the block edge).
    let lines = vec![
        para_line(500.0, 120.0, "見出し"),
        para_line(486.0, 300.0, "本文が続く"),
    ];
    assert_eq!(merge_paragraph_lines(lines, 300.0).len(), 2);
}

#[test]
fn multi_line_plan_wraps_within_block() {
    let face = Face::parse(
        include_bytes!("../../../tests/fixtures/NotoSansJP-Regular.ttf"),
        0,
    )
    .unwrap();
    let mut line = para_line(500.0, 300.0, "x");
    line.para_lines = 3;
    line.line_pitch = 14.0;
    let text = "This product is for research use only and must not be used \
                for any other purpose, including diagnostic or therapeutic use.";
    let plan = plan_line(&line, text, &face, 10.0, 4.0, &OverflowStrategy::default());
    assert!(
        plan.rows.len() > 1 && plan.rows.len() <= 3,
        "{:?}",
        plan.rows
    );
    assert!(plan.width <= available_width(&line) + 0.5);
    let r = plan.placed_rect(&line);
    let src = source_ink_rect(&line);
    // Placed block stays within the source block vertically.
    assert!(r[1] >= src[1] - 1.0, "placed {r:?} src {src:?}");
}
