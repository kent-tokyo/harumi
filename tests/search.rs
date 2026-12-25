use harumi::{Document, Error, SearchOptions};

const FONT: &[u8] = include_bytes!("fixtures/NotoSansJP-Regular.ttf");

/// A page with one string at each position, size 10.
fn page(lines: &[(&str, f32, f32)]) -> Document {
    let mut doc = Document::new((595.0, 842.0)).unwrap();
    let font = doc.embed_font(FONT).unwrap();
    for &(text, x, y) in lines {
        doc.page(1)
            .unwrap()
            .add_text(text, font, [x, y], 10.0, [0.0; 3])
            .unwrap();
    }
    Document::from_bytes(&doc.save_to_bytes().unwrap()).unwrap()
}

fn texts(doc: &Document, query: &str, options: &SearchOptions) -> Vec<String> {
    let hits = doc.find_text(1, query, options).unwrap();
    hits.into_iter().map(|h| h.text).collect()
}

#[test]
fn finds_a_word_with_its_box() {
    let doc = page(&[("The annual report", 72.0, 700.0)]);
    let hits = doc
        .find_text(1, "annual", &SearchOptions::default())
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].page, hits[0].text.as_str()), (1, "annual"));
    let [x, y, w, h] = hits[0].rects[0];
    assert!(x > 85.0 && x < 100.0, "{x}");
    assert!(y < 700.0 && y + h > 706.0, "{y} {h}");
    assert!(w > 25.0 && w < 40.0, "{w}");
}

#[test]
fn case_and_whole_word_options() {
    let doc = page(&[("Report reports REPORT", 72.0, 700.0)]);
    let all = SearchOptions::default();
    assert_eq!(texts(&doc, "report", &all), ["Report", "report", "REPORT"]);
    let exact = SearchOptions::default().case_sensitive(true);
    assert_eq!(texts(&doc, "report", &exact), ["report"]);
    let whole = SearchOptions::default().whole_word(true);
    assert_eq!(texts(&doc, "report", &whole), ["Report", "REPORT"]);
    assert!(texts(&doc, "  ", &all).is_empty());
}

#[test]
fn phrase_across_strings_and_lines() {
    let doc = page(&[
        ("the annual", 72.0, 700.0),
        ("financial sta-", 72.0, 688.0),
        ("tement of the", 72.0, 676.0),
        ("year", 72.0, 664.0),
        ("second column", 320.0, 700.0),
    ]);
    let all = SearchOptions::default();
    let hits = doc.find_text(1, "annual financial", &all).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rects.len(), 2);
    assert_eq!(texts(&doc, "statement of the year", &all).len(), 1);
    assert_eq!(texts(&doc, "sta-tement", &all).len(), 1);
}

#[test]
fn japanese_across_lines_and_width_forms() {
    let doc = page(&[
        ("本日は晴天な", 72.0, 700.0),
        ("り。ＰＤＦ２０２６年", 72.0, 688.0),
    ]);
    let all = SearchOptions::default();
    assert_eq!(texts(&doc, "晴天なり", &all), ["晴天なり"]);
    assert_eq!(texts(&doc, "pdf2026", &all), ["ＰＤＦ２０２６"]);
}

#[test]
fn a_text_page_answers_many_queries_and_all_pages_are_searched() {
    let mut doc = page(&[("total and tax", 72.0, 700.0)]);
    doc.merge_from(page(&[("grand total", 72.0, 700.0)]))
        .unwrap();
    let all = SearchOptions::default();
    let text = doc.text_page(1).unwrap();
    assert_eq!(text.find("tax", &all).len(), 1);
    assert_eq!(text.find("total", &all).len(), 1);
    let hits = doc.find_text_all("total", &all).unwrap();
    assert_eq!(hits.iter().map(|h| h.page).collect::<Vec<_>>(), [1, 2]);
    assert!(matches!(
        doc.find_text(3, "total", &all),
        Err(Error::PageNotFound(3))
    ));
}

/// Type3 widths are in the glyph space of `/FontMatrix`, as in TeX's dvips
/// output.
#[test]
fn type3_widths_follow_the_font_matrix() {
    use lopdf::{Object, Stream, dictionary};
    let mut pdf = lopdf::Document::load_mem(
        &Document::new((200.0, 100.0))
            .unwrap()
            .save_to_bytes()
            .unwrap(),
    )
    .unwrap();
    let font = pdf.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type3",
        "FontMatrix" => vec![0.01.into(), 0.into(), 0.into(), 0.01.into(), 0.into(), 0.into()],
        "FontBBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
        "FirstChar" => 97, "LastChar" => 98,
        "Widths" => vec![50.into(), 50.into()],
        "CharProcs" => dictionary! {},
        "Encoding" => dictionary! { "Differences" => vec![97.into(), "a".into(), "b".into()] },
    });
    let content = pdf.add_object(Stream::new(
        dictionary! {},
        b"BT /F 20 Tf 10 50 Td (abab) Tj ET".to_vec(),
    ));
    let id = *pdf.get_pages().get(&1).unwrap();
    let dict = pdf.get_object_mut(id).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set(
        "Resources",
        Object::Dictionary(dictionary! { "Font" => dictionary! { "F" => font } }),
    );
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();
    let doc = Document::from_bytes(&bytes).unwrap();
    let chars = doc.extract_text_chars(1).unwrap();
    assert_eq!(chars.len(), 4);
    assert!((chars[3].origin[0] - 40.0).abs() < 0.01, "{:?}", chars[3]);
}
