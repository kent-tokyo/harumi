use harumi::Document;

const FONT: &[u8] = include_bytes!("fixtures/NotoSansJP-Regular.ttf");

// ---------------------------------------------------------------------------
// Cross-operator replace test helpers
// ---------------------------------------------------------------------------

/// Modify the first content stream on page 1 of a PDF, splitting the first
/// `<HEX> Tj` into two consecutive Tj operators at `split_at_char` CID chars.
/// Returns the modified PDF bytes. Used to simulate text split across multiple
/// Tj operators in the same BT/ET block (the cross-operator match scenario).
#[allow(dead_code)]
fn split_first_tj(pdf_bytes: &[u8], split_at_char: usize) -> Vec<u8> {
    let mut ldoc = lopdf::Document::load_from(pdf_bytes).unwrap();
    let page_id = *ldoc.get_pages().values().next().unwrap();

    let contents_val = {
        let obj = ldoc.get_object(page_id).unwrap();
        obj.as_dict().unwrap().get(b"Contents").unwrap().clone()
    };
    let stream_ids: Vec<lopdf::ObjectId> = match contents_val {
        lopdf::Object::Reference(id) => vec![id],
        lopdf::Object::Array(arr) => arr
            .into_iter()
            .filter_map(|o| {
                if let lopdf::Object::Reference(id) = o {
                    Some(id)
                } else {
                    None
                }
            })
            .collect(),
        _ => panic!("unexpected Contents type"),
    };

    for stream_id in stream_ids {
        let stream_obj = ldoc.get_object(stream_id).unwrap().clone();
        let Ok(stream) = stream_obj.as_stream() else {
            continue;
        };
        let mut owned = stream.clone();
        if owned.dict.get(b"Filter").is_ok() {
            owned.decompress().ok();
        }
        let Ok(content_str) = std::str::from_utf8(&owned.content) else {
            continue;
        };
        if let Some(new_content) = try_split_hex_tj(content_str, split_at_char) {
            ldoc.objects.insert(
                stream_id,
                lopdf::Object::Stream(lopdf::Stream::new(
                    lopdf::Dictionary::new(),
                    new_content.into_bytes(),
                )),
            );
            break;
        }
    }

    let mut out = Vec::new();
    ldoc.save_to(&mut out).unwrap();
    out
}

/// Find the first `<HEX> Tj` in `content` and split it at `split_at_char`
/// CID characters (each CID char = 4 hex digits). Returns `None` if no
/// suitable Tj is found or the split point is out of range.
#[allow(dead_code)]
fn try_split_hex_tj(content: &str, split_at_char: usize) -> Option<String> {
    let tj_idx = content.find("> Tj")?;
    let lt_idx = content[..tj_idx].rfind('<')?;
    let hex_str = &content[lt_idx + 1..tj_idx];
    if !hex_str.len().is_multiple_of(4) || hex_str.is_empty() {
        return None;
    }
    let split_pos = split_at_char * 4;
    if split_pos == 0 || split_pos >= hex_str.len() {
        return None;
    }
    Some(format!(
        "{}<{}> Tj\n<{}> Tj{}",
        &content[..lt_idx],
        &hex_str[..split_pos],
        &hex_str[split_pos..],
        &content[tj_idx + 4..], // skip "> Tj"
    ))
}

fn quote_first_tj(pdf_bytes: &[u8]) -> Vec<u8> {
    let mut ldoc = lopdf::Document::load_from(pdf_bytes).unwrap();
    let page_id = *ldoc.get_pages().values().next().unwrap();
    let contents = ldoc
        .get_object(page_id)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .as_reference()
        .unwrap();
    let stream = ldoc.get_object(contents).unwrap().as_stream().unwrap();
    let mut content = stream.content.clone();
    let marker = b"> Tj";
    let index = content
        .windows(marker.len())
        .position(|window| window == marker)
        .unwrap();
    content.splice(index + 2..index + marker.len(), b"'".iter().copied());
    ldoc.objects.insert(
        contents,
        lopdf::Object::Stream(lopdf::Stream::new(lopdf::Dictionary::new(), content)),
    );
    let mut out = Vec::new();
    ldoc.save_to(&mut out).unwrap();
    out
}

fn double_quote_first_tj(pdf_bytes: &[u8]) -> Vec<u8> {
    let mut ldoc = lopdf::Document::load_from(pdf_bytes).unwrap();
    let page_id = *ldoc.get_pages().values().next().unwrap();
    let contents = ldoc
        .get_object(page_id)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .as_reference()
        .unwrap();
    let stream = ldoc.get_object(contents).unwrap().as_stream().unwrap();
    let mut content = stream.content.clone();
    let marker = b"> Tj";
    let index = content
        .windows(marker.len())
        .position(|window| window == marker)
        .unwrap();
    let lt = content[..index]
        .iter()
        .rposition(|&byte| byte == b'<')
        .unwrap();
    content.splice(lt..lt, b"14 2 ".iter().copied());
    let index = index + 5;
    content.splice(index + 2..index + 4, b"\"".iter().copied());
    ldoc.objects.insert(
        contents,
        lopdf::Object::Stream(lopdf::Stream::new(lopdf::Dictionary::new(), content)),
    );
    let mut out = Vec::new();
    ldoc.save_to(&mut out).unwrap();
    out
}

/// Helper: create a minimal PDF with a known text run, save to bytes.
fn pdf_with_text(text: &str) -> Vec<u8> {
    let mut doc = Document::new((595.0, 842.0)).unwrap();
    let font = doc.embed_font(FONT).unwrap();
    doc.page(1)
        .unwrap()
        .add_invisible_text(text, font, [72.0, 700.0], 14.0)
        .unwrap();
    doc.save_to_bytes().unwrap()
}

// ============================================================================
// Test Suite
// ============================================================================

#[test]
fn replace_text_resubset_basic() {
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset("Hello", "世界", FONT)
        .unwrap();
    assert_eq!(count, 1);

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(all.contains("世界"), "expected '世界' in output: {}", all);
}

#[test]
fn replace_text_resubset_no_match() {
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset("Goodbye", "世界", FONT)
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn replace_text_resubset_empty_replacement() {
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset("Hello", "", FONT)
        .unwrap();
    assert_eq!(count, 1);

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(
        !all.contains("Hello"),
        "expected 'Hello' to be removed: {}",
        all
    );
}

#[test]
fn replace_text_preserve_basic() {
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();
    // Use "Hello" → "Helo" (remove one 'l'), using only characters in the original text
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_preserve_font("Hello", "Helo")
        .unwrap();
    assert_eq!(count, 1);

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(all.contains("Helo"), "expected 'Helo' in output: {}", all);
}

#[test]
fn replace_text_preserve_single_quote_operator() {
    let initial = quote_first_tj(&pdf_with_text("Hello"));
    let mut doc = Document::from_bytes(&initial).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_preserve_font("Hello", "Helo")
        .unwrap();
    assert_eq!(count, 1);
    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    assert_eq!(check.extract_text(1).unwrap(), "Helo");
}

#[test]
fn replace_text_preserve_double_quote_operator_keeps_implicit_state() {
    let initial = double_quote_first_tj(&pdf_with_text("Hello"));
    let mut doc = Document::from_bytes(&initial).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_preserve_font("Hello", "Helo")
        .unwrap();
    assert_eq!(count, 1);
    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    assert_eq!(check.extract_text(1).unwrap(), "Helo");

    let loaded = lopdf::Document::load_mem(&out).unwrap();
    let page_id = *loaded.get_pages().values().next().unwrap();
    let contents = loaded
        .get_object(page_id)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .clone();
    let mut content = Vec::new();
    let stream_ids: Vec<lopdf::ObjectId> = match contents {
        lopdf::Object::Reference(id) => vec![id],
        lopdf::Object::Array(items) => items
            .into_iter()
            .filter_map(|item| match item {
                lopdf::Object::Reference(id) => Some(id),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    for stream_id in stream_ids {
        content.extend_from_slice(
            &loaded
                .get_object(stream_id)
                .unwrap()
                .as_stream()
                .unwrap()
                .content,
        );
    }
    assert!(
        content
            .windows(b"14 Tw\n2 Tc\nT*\n".len())
            .any(|window| { window == b"14 Tw\n2 Tc\nT*\n" })
    );
}

#[test]
fn replace_text_preserve_no_match() {
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_preserve_font("Goodbye", "Hi")
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn replace_text_preserve_empty_replacement() {
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_preserve_font("Hello", "")
        .unwrap();
    assert_eq!(count, 1);

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(
        !all.contains("Hello"),
        "expected 'Hello' to be removed: {}",
        all
    );
}

#[test]
fn replace_text_preserve_char_not_in_font() {
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();
    let err = doc
        .page(1)
        .unwrap()
        .replace_text_preserve_font("Hello", "Привет")
        .unwrap_err();
    assert!(matches!(err, harumi::Error::FontCharNotMapped { .. }));
}

#[test]
fn replace_text_resubset_japanese() {
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset("Hello", "日本語テスト", FONT)
        .unwrap();
    assert_eq!(count, 1);

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(
        all.contains("日本語"),
        "expected '日本語' in output: {:?}",
        all
    );
}

#[test]
fn replace_text_resubset_chinese() {
    // '中', '文', '字', '你', '好' are present in NotoSansJP (shared CJK Unified Ideographs).
    // '汉', '语' are NOT (simplified Chinese only) — we avoid them here.
    let mut doc = Document::new((595.0, 842.0)).unwrap();
    let font = doc.embed_font(FONT).unwrap();
    doc.page(1)
        .unwrap()
        .add_invisible_text("Hello", font, [72.0, 700.0], 14.0)
        .unwrap();
    let initial = doc.save_to_bytes().unwrap();

    // Verify preserve_font fails (Chinese chars not in the "Hello"-only subset).
    let mut doc_pf = Document::from_bytes(&initial).unwrap();
    let err = doc_pf
        .page(1)
        .unwrap()
        .replace_text_preserve_font("Hello", "中文字")
        .unwrap_err();
    assert!(matches!(err, harumi::Error::FontCharNotMapped { .. }));

    // resubset with NotoSansJP (which contains these CJK ideographs) must succeed.
    let mut doc2 = Document::from_bytes(&initial).unwrap();
    let count = doc2
        .page(1)
        .unwrap()
        .replace_text_resubset("Hello", "中文字", FONT)
        .unwrap();
    assert_eq!(count, 1);

    let out = doc2.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(
        all.contains("中文字"),
        "expected '中文字' in output: {:?}",
        all
    );
}

// ============================================================================
// Wrap Mode Tests (P3)
// ============================================================================

#[test]
fn replace_text_resubset_with_wrap_simple() {
    // Test simple text wrapping: short text → longer text that wraps to 2 lines
    let initial = pdf_with_text("Hi");
    let mut doc = Document::from_bytes(&initial).unwrap();

    // Replace "Hi" with a longer string that will wrap given page constraints
    // Page width ~595pt, margins ~144pt = ~451pt available for text
    let replacement = "This is a much longer replacement text";
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset_with_wrap("Hi", replacement, FONT, 14.4)
        .unwrap();
    assert_eq!(count, 1, "Expected 1 match for 'Hi'");

    // Save and verify output
    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");

    // The replacement text should be in the output (possibly across multiple fragments)
    assert!(
        all.contains("This") && all.contains("longer"),
        "expected wrapped text components in output: {}",
        all
    );
}

#[test]
fn replace_text_resubset_with_wrap_cjk() {
    // Test wrapping with CJK characters
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();

    // Replace with Japanese that will wrap
    let replacement = "日本語テスト文字列は複数行に折り返されるはずです";
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset_with_wrap("Hello", replacement, FONT, 14.4)
        .unwrap();
    assert_eq!(count, 1);

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");

    assert!(
        all.contains("日本語") && all.contains("文字"),
        "expected Japanese text components in output: {}",
        all
    );
}

#[test]
fn replace_text_resubset_with_wrap_custom_line_height() {
    // Test wrapping with custom line height
    let initial = pdf_with_text("X");
    let mut doc = Document::from_bytes(&initial).unwrap();

    // Use custom line height of 20.0 (larger spacing)
    let replacement = "A B C D E F G H I J K L M N O P";
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset_with_wrap("X", replacement, FONT, 20.0)
        .unwrap();
    assert_eq!(count, 1);

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");

    // Verify multiple components of the replacement are present
    assert!(
        all.contains("A") && all.contains("P"),
        "expected wrapped text in output: {}",
        all
    );
}

#[test]
fn replace_text_resubset_with_wrap_invalid_line_height_nan() {
    // Test that NaN line_height is rejected
    let initial = pdf_with_text("Hi");
    let mut doc = Document::from_bytes(&initial).unwrap();

    let result =
        doc.page(1)
            .unwrap()
            .replace_text_resubset_with_wrap("Hi", "Replacement", FONT, f32::NAN);
    assert!(
        result.is_err(),
        "Expected error for NaN line_height, got {:?}",
        result
    );
}

#[test]
fn replace_text_resubset_with_wrap_invalid_line_height_negative() {
    // Test that negative line_height is rejected
    let initial = pdf_with_text("Hi");
    let mut doc = Document::from_bytes(&initial).unwrap();

    let result =
        doc.page(1)
            .unwrap()
            .replace_text_resubset_with_wrap("Hi", "Replacement", FONT, -5.0);
    assert!(
        result.is_err(),
        "Expected error for negative line_height, got {:?}",
        result
    );
}

#[test]
fn replace_text_resubset_with_wrap_zero_line_height_defaults_to_14_4() {
    // Test that line_height of 0 defaults to 14.4 (12pt × 1.2)
    let initial = pdf_with_text("Hi");
    let mut doc = Document::from_bytes(&initial).unwrap();

    let replacement = "A longer replacement text";
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset_with_wrap("Hi", replacement, FONT, 0.0)
        .unwrap();
    assert_eq!(count, 1, "Expected wrap with default line_height=14.4");

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(
        all.contains("longer"),
        "expected replacement text in output: {}",
        all
    );
}

#[test]
fn replace_text_resubset_with_wrap_no_match_returns_zero() {
    // Test that wrapping with no matching text returns 0
    let initial = pdf_with_text("Hello");
    let mut doc = Document::from_bytes(&initial).unwrap();

    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset_with_wrap("NotPresent", "Replacement", FONT, 14.4)
        .unwrap();
    assert_eq!(count, 0, "Expected no matches");
}

#[test]
fn replace_text_resubset_with_wrap_single_line_fits() {
    // Test wrap mode when replacement text fits on single line (should still work)
    let initial = pdf_with_text("Hi");
    let mut doc = Document::from_bytes(&initial).unwrap();

    let count = doc
        .page(1)
        .unwrap()
        .replace_text_resubset_with_wrap("Hi", "OK", FONT, 14.4)
        .unwrap();
    assert_eq!(count, 1);

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let all: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(all.contains("OK"), "expected 'OK' in output: {}", all);
}

/// One page whose only text (`Hi`, Identity-H CID font with ToUnicode) lives in
/// a Form XObject referenced from the parent `/Pages` resources.
fn form_xobject_hi_pdf() -> Vec<u8> {
    use lopdf::{Object, Stream, StringFormat};

    let cmap_bytes = b"/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-H def\n\
         /CMapType 1 def\n\
         2 beginbfchar\n\
         <0048> <0048>\n\
         <0069> <0069>\n\
         endbfchar\n\
         endcmap\n\
         end end\n"
        .to_vec();

    let mut ldoc = lopdf::Document::new();

    let cmap_id = ldoc.add_object(Object::Stream(Stream::new(
        lopdf::Dictionary::new(),
        cmap_bytes,
    )));

    let mut cidfont_d = lopdf::Dictionary::new();
    cidfont_d.set("Type", Object::Name(b"Font".to_vec()));
    cidfont_d.set("Subtype", Object::Name(b"CIDFontType2".to_vec()));
    cidfont_d.set("BaseFont", Object::Name(b"TestCIDFont".to_vec()));
    {
        let mut cidsys = lopdf::Dictionary::new();
        cidsys.set(
            "Registry",
            Object::String(b"Adobe".to_vec(), StringFormat::Literal),
        );
        cidsys.set(
            "Ordering",
            Object::String(b"Identity".to_vec(), StringFormat::Literal),
        );
        cidsys.set("Supplement", Object::Integer(0));
        cidfont_d.set("CIDSystemInfo", Object::Dictionary(cidsys));
    }
    cidfont_d.set("DW", Object::Integer(1000));
    let cidfont_id = ldoc.add_object(Object::Dictionary(cidfont_d));

    let mut font_d = lopdf::Dictionary::new();
    font_d.set("Type", Object::Name(b"Font".to_vec()));
    font_d.set("Subtype", Object::Name(b"Type0".to_vec()));
    font_d.set("BaseFont", Object::Name(b"TestCIDFont".to_vec()));
    font_d.set("Encoding", Object::Name(b"Identity-H".to_vec()));
    font_d.set(
        "DescendantFonts",
        Object::Array(vec![Object::Reference(cidfont_id)]),
    );
    font_d.set("ToUnicode", Object::Reference(cmap_id));
    let existing_font_id = ldoc.add_object(Object::Dictionary(font_d));

    let mut xobj_font_d = lopdf::Dictionary::new();
    xobj_font_d.set("F1", Object::Reference(existing_font_id));
    let mut xobj_res = lopdf::Dictionary::new();
    xobj_res.set("Font", Object::Dictionary(xobj_font_d));
    let mut xobj_d = lopdf::Dictionary::new();
    xobj_d.set("Type", Object::Name(b"XObject".to_vec()));
    xobj_d.set("Subtype", Object::Name(b"Form".to_vec()));
    xobj_d.set(
        "BBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(595),
            Object::Integer(842),
        ]),
    );
    xobj_d.set("Resources", Object::Dictionary(xobj_res));
    let xobj_id = ldoc.add_object(Object::Stream(Stream::new(
        xobj_d,
        // GID 0x48='H', 0x69='i' — spells "Hi"
        b"BT /F1 12 Tf <00480069> Tj ET".to_vec(),
    )));

    let content_id = ldoc.add_object(Object::Stream(Stream::new(
        lopdf::Dictionary::new(),
        b"q Q".to_vec(),
    )));

    let mut page_d = lopdf::Dictionary::new();
    page_d.set("Type", Object::Name(b"Page".to_vec()));
    page_d.set(
        "MediaBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(595),
            Object::Integer(842),
        ]),
    );
    page_d.set("Contents", Object::Reference(content_id));
    let page_id = ldoc.add_object(Object::Dictionary(page_d));

    let mut xobj_dict = lopdf::Dictionary::new();
    xobj_dict.set("X1", Object::Reference(xobj_id));
    let mut pages_res = lopdf::Dictionary::new();
    pages_res.set("XObject", Object::Dictionary(xobj_dict));
    let mut pages_d = lopdf::Dictionary::new();
    pages_d.set("Type", Object::Name(b"Pages".to_vec()));
    pages_d.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    pages_d.set("Count", Object::Integer(1));
    pages_d.set("Resources", Object::Dictionary(pages_res));
    let pages_id = ldoc.add_object(Object::Dictionary(pages_d));

    if let Ok(obj) = ldoc.get_object_mut(page_id) {
        if let Ok(d) = obj.as_dict_mut() {
            d.set("Parent", Object::Reference(pages_id));
        }
    }

    let mut catalog = lopdf::Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    let catalog_id = ldoc.add_object(Object::Dictionary(catalog));
    ldoc.trailer.set("Root", Object::Reference(catalog_id));

    // Save and reload via harumi so we exercise the public Document API.
    let mut raw = Vec::new();
    ldoc.save_to(&mut raw).unwrap();
    raw
}

/// Existing-font replacement must rewrite text inside Form XObjects too: the
/// match count includes them, so skipping them reported a match but changed
/// nothing.
#[test]
fn replace_text_preserve_font_in_form_xobject() {
    let raw = form_xobject_hi_pdf();
    let mut doc = Document::from_bytes(&raw).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text_preserve_font("Hi", "iH")
        .unwrap();
    assert_eq!(count, 1);
    let out = doc.save_to_bytes().unwrap();
    let after = Document::from_bytes(&out).unwrap().extract_text(1).unwrap();
    assert!(after.contains("iH"), "form text not rewritten: {after:?}");
    assert!(!after.contains("Hi"), "old text still present: {after:?}");
}

// ---------------------------------------------------------------------------
// P1: replace_text inside Form XObjects (Chrome/Skia style PDFs)
// ---------------------------------------------------------------------------

/// Build a synthetic Chrome/Skia style PDF:
///   - /Resources (with /XObject) on the parent /Pages node, NOT on the page.
///   - A Form XObject with its own /Resources/Font containing a CID font.
///   - Content stream: `<00480069> Tj` (GID 0x0048→'H', 0x0069→'i') using Identity-H.
/// Then calls `replace_text("Hi", "Bye", font)` on page 1 and verifies the replacement.
#[test]
fn replace_text_in_form_xobject_inherited_resources() {
    let noto = FONT;

    // ---------- Build the synthetic lopdf Document ----------

    let raw = form_xobject_hi_pdf();

    let mut doc = Document::from_bytes(&raw).unwrap();

    // Verify extraction works (validates P0 on CID+hex path before attempting replace).
    let before: String = doc
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(
        before.contains("Hi"),
        "P0 extraction failed, got: {before:?}"
    );

    // Replace "Hi" → "Bye" with a new embedded font.
    let font = doc.embed_font(noto).unwrap();
    let count = doc
        .page(1)
        .unwrap()
        .replace_text("Hi", "Bye", font)
        .unwrap();
    assert!(
        count > 0,
        "replace_text returned 0 matches in XObject stream"
    );

    let out = doc.save_to_bytes().unwrap();
    let check = Document::from_bytes(&out).unwrap();
    let after: String = check
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(
        !after.contains("Hi"),
        "old text still present after replace: {after:?}"
    );
    assert!(
        after.contains("Bye"),
        "new text not found after replace: {after:?}"
    );
}

// ---------------------------------------------------------------------------
// replace_text_fragments
// ---------------------------------------------------------------------------

/// Build a PDF where each character is placed as a separate BT/Tj/ET block
/// (simulating PScript5/Distiller per-character layout).
fn make_per_char_pdf(text: &str) -> Vec<u8> {
    use lopdf::{Dictionary, Document as LDoc, Object, Stream};

    // Build a simple Type1 font (Helvetica, StandardEncoding).
    let mut font_d = Dictionary::new();
    font_d.set("Type", Object::Name(b"Font".to_vec()));
    font_d.set("Subtype", Object::Name(b"Type1".to_vec()));
    font_d.set("BaseFont", Object::Name(b"Helvetica".to_vec()));

    // Content: one BT/Tj/ET per ASCII character.
    let mut content = Vec::<u8>::new();
    for (i, ch) in text.chars().enumerate() {
        let x = 72.0 + i as f32 * 8.0;
        let line = format!("BT /F1 12 Tf {} 700 Td ({ch}) Tj ET\n", x);
        content.extend_from_slice(line.as_bytes());
    }

    let mut doc = LDoc::new();
    let font_id = doc.add_object(Object::Dictionary(font_d));

    let content_id = doc.add_object(Object::Stream(Stream::new(Dictionary::new(), content)));

    let mut font_dict = Dictionary::new();
    font_dict.set("F1", Object::Reference(font_id));
    let mut page_res = Dictionary::new();
    page_res.set("Font", Object::Dictionary(font_dict));

    let mut page_d = Dictionary::new();
    page_d.set("Type", Object::Name(b"Page".to_vec()));
    page_d.set(
        "MediaBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(595),
            Object::Integer(842),
        ]),
    );
    page_d.set("Resources", Object::Dictionary(page_res));
    page_d.set("Contents", Object::Reference(content_id));
    let page_id = doc.add_object(Object::Dictionary(page_d));

    let mut pages_d = Dictionary::new();
    pages_d.set("Type", Object::Name(b"Pages".to_vec()));
    pages_d.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    pages_d.set("Count", Object::Integer(1));
    let pages_id = doc.add_object(Object::Dictionary(pages_d));

    if let Ok(obj) = doc.get_object_mut(page_id)
        && let Ok(d) = obj.as_dict_mut()
    {
        d.set("Parent", Object::Reference(pages_id));
    }

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    let catalog_id = doc.add_object(Object::Dictionary(catalog));
    doc.trailer.set("Root", Object::Reference(catalog_id));

    let mut buf = Vec::new();
    doc.save_to(&mut buf).unwrap();
    buf
}

#[test]
fn replace_text_fragments_suppresses_source_ops() {
    let pdf = make_per_char_pdf("Hello");
    let mut doc = Document::from_bytes(&pdf).unwrap();

    // Extract fragments — each letter is a separate fragment.
    let frags = doc.extract_text_runs(1).unwrap();
    assert_eq!(
        frags.len(),
        5,
        "expected 5 per-char fragments, got: {frags:?}"
    );

    // All fragments must have source tracking.
    for f in &frags {
        assert!(
            f.source_stream.is_some(),
            "fragment {:?} has no source_stream",
            f.text
        );
        assert!(
            f.source_op_start.is_some(),
            "fragment {:?} has no source_op_start",
            f.text
        );
    }

    // Replace all fragments with translated text.
    let font = doc.embed_font(FONT).unwrap();
    let suppressed = doc
        .page(1)
        .unwrap()
        .replace_text_fragments(&frags, "World", font)
        .unwrap();
    assert_eq!(suppressed, 5, "expected 5 ops suppressed, got {suppressed}");

    // After save+reload, original text must be gone and new text present.
    let out = doc.save_to_bytes().unwrap();
    let reloaded = Document::from_bytes(&out).unwrap();
    let after: String = reloaded
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(
        !after.contains("Hello"),
        "original text still present after replace_text_fragments: {after:?}"
    );
    assert!(
        after.contains("World"),
        "new text not found after replace_text_fragments: {after:?}"
    );
}

#[test]
fn replace_text_fragments_xobject() {
    use lopdf::{Dictionary, Document as LDoc, Object, Stream};

    // Build a PDF where text lives in a Form XObject (like Chrome/Skia or Distiller PDFs).
    let mut ldoc = LDoc::new();

    // Simple Type1 font.
    let mut font_d = Dictionary::new();
    font_d.set("Type", Object::Name(b"Font".to_vec()));
    font_d.set("Subtype", Object::Name(b"Type1".to_vec()));
    font_d.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
    let font_id = ldoc.add_object(Object::Dictionary(font_d));

    // Form XObject with "Hello" text.
    let xobj_content = b"BT /F1 12 Tf 0 0 Td (Hello) Tj ET".to_vec();
    let mut xobj_font_d = Dictionary::new();
    xobj_font_d.set("F1", Object::Reference(font_id));
    let mut xobj_res = Dictionary::new();
    xobj_res.set("Font", Object::Dictionary(xobj_font_d));
    let mut xobj_d = Dictionary::new();
    xobj_d.set("Type", Object::Name(b"XObject".to_vec()));
    xobj_d.set("Subtype", Object::Name(b"Form".to_vec()));
    xobj_d.set(
        "BBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(595),
            Object::Integer(842),
        ]),
    );
    xobj_d.set("Resources", Object::Dictionary(xobj_res));
    let xobj_id = ldoc.add_object(Object::Stream(Stream::new(xobj_d, xobj_content)));

    // Page content: `Do` to invoke the XObject.
    let page_content_id = ldoc.add_object(Object::Stream(Stream::new(
        Dictionary::new(),
        b"/X1 Do".to_vec(),
    )));

    // Page resources include the XObject.
    let mut xobj_ref_d = Dictionary::new();
    xobj_ref_d.set("X1", Object::Reference(xobj_id));
    let mut page_res = Dictionary::new();
    page_res.set("XObject", Object::Dictionary(xobj_ref_d));

    let mut page_d = Dictionary::new();
    page_d.set("Type", Object::Name(b"Page".to_vec()));
    page_d.set(
        "MediaBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(595),
            Object::Integer(842),
        ]),
    );
    page_d.set("Resources", Object::Dictionary(page_res));
    page_d.set("Contents", Object::Reference(page_content_id));
    let page_id = ldoc.add_object(Object::Dictionary(page_d));

    let mut pages_d = Dictionary::new();
    pages_d.set("Type", Object::Name(b"Pages".to_vec()));
    pages_d.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    pages_d.set("Count", Object::Integer(1));
    let pages_id = ldoc.add_object(Object::Dictionary(pages_d));

    if let Ok(obj) = ldoc.get_object_mut(page_id)
        && let Ok(d) = obj.as_dict_mut()
    {
        d.set("Parent", Object::Reference(pages_id));
    }

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    let catalog_id = ldoc.add_object(Object::Dictionary(catalog));
    ldoc.trailer.set("Root", Object::Reference(catalog_id));

    let mut buf = Vec::new();
    ldoc.save_to(&mut buf).unwrap();

    // Load with harumi and extract fragments.
    let mut doc = harumi::Document::from_bytes(&buf).unwrap();
    let frags = doc.extract_text_runs(1).unwrap();

    // All fragments from the XObject must have source_xobject set.
    assert!(!frags.is_empty(), "expected fragments from XObject");
    for f in &frags {
        assert!(
            f.source_xobject.is_some(),
            "XObject fragment missing source_xobject: {:?}",
            f.text
        );
        assert!(
            f.source_stream.is_none(),
            "XObject fragment should not have source_stream"
        );
    }

    // Replace all XObject fragments.
    let font = doc.embed_font(FONT).unwrap();
    let suppressed = doc
        .page(1)
        .unwrap()
        .replace_text_fragments(&frags, "World", font)
        .unwrap();
    assert!(suppressed > 0, "expected at least 1 op suppressed, got 0");

    // After save + reload, original text must be gone and new text present.
    let out = doc.save_to_bytes().unwrap();
    let reloaded = harumi::Document::from_bytes(&out).unwrap();
    let after: String = reloaded
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");
    assert!(
        !after.contains("Hello"),
        "XObject text still present after replace: {after:?}"
    );
    assert!(
        after.contains("World"),
        "replacement text not found: {after:?}"
    );
}

// ---------------------------------------------------------------------------
// replace_text_fragments_batch
// ---------------------------------------------------------------------------

/// Build a per-character PDF with two independent text lines on one page.
fn make_two_line_per_char_pdf(line1: &str, line2: &str) -> Vec<u8> {
    use lopdf::{Dictionary, Document as LDoc, Object, Stream};

    let mut doc = LDoc::new();

    let mut font_d = Dictionary::new();
    font_d.set("Type", Object::Name(b"Font".to_vec()));
    font_d.set("Subtype", Object::Name(b"Type1".to_vec()));
    font_d.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
    let font_id = doc.add_object(Object::Dictionary(font_d));

    // Build content stream: line1 at y=700, line2 at y=680, one Tj per char each.
    let mut content = Vec::<u8>::new();
    for (i, ch) in line1.chars().enumerate() {
        content.extend_from_slice(
            format!(
                "BT /F1 12 Tf {} 700 Td ({ch}) Tj ET\n",
                72.0 + i as f32 * 8.0
            )
            .as_bytes(),
        );
    }
    for (i, ch) in line2.chars().enumerate() {
        content.extend_from_slice(
            format!(
                "BT /F1 12 Tf {} 680 Td ({ch}) Tj ET\n",
                72.0 + i as f32 * 8.0
            )
            .as_bytes(),
        );
    }

    let content_id = doc.add_object(Object::Stream(Stream::new(Dictionary::new(), content)));

    let mut font_dict = Dictionary::new();
    font_dict.set("F1", Object::Reference(font_id));
    let mut page_res = Dictionary::new();
    page_res.set("Font", Object::Dictionary(font_dict));

    let mut page_d = Dictionary::new();
    page_d.set("Type", Object::Name(b"Page".to_vec()));
    page_d.set(
        "MediaBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(595),
            Object::Integer(842),
        ]),
    );
    page_d.set("Resources", Object::Dictionary(page_res));
    page_d.set("Contents", Object::Reference(content_id));
    let page_id = doc.add_object(Object::Dictionary(page_d));

    let mut pages_d = Dictionary::new();
    pages_d.set("Type", Object::Name(b"Pages".to_vec()));
    pages_d.set("Kids", Object::Array(vec![Object::Reference(page_id)]));
    pages_d.set("Count", Object::Integer(1));
    let pages_id = doc.add_object(Object::Dictionary(pages_d));

    if let Ok(obj) = doc.get_object_mut(page_id)
        && let Ok(d) = obj.as_dict_mut()
    {
        d.set("Parent", Object::Reference(pages_id));
    }

    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    let catalog_id = doc.add_object(Object::Dictionary(catalog));
    doc.trailer.set("Root", Object::Reference(catalog_id));

    let mut buf = Vec::new();
    doc.save_to(&mut buf).unwrap();
    buf
}

#[test]
fn replace_text_fragments_batch_two_lines() {
    let pdf = make_two_line_per_char_pdf("Hello", "World");
    let mut doc = Document::from_bytes(&pdf).unwrap();

    let all_frags = doc.extract_text_runs(1).unwrap();

    // Split fragments by y-coordinate: ~700 = line1, ~680 = line2
    let line1: Vec<_> = all_frags.iter().filter(|f| f.y > 690.0).cloned().collect();
    let line2: Vec<_> = all_frags.iter().filter(|f| f.y <= 690.0).cloned().collect();

    assert_eq!(line1.len(), 5, "expected 5 frags for 'Hello'");
    assert_eq!(line2.len(), 5, "expected 5 frags for 'World'");

    let font = doc.embed_font(FONT).unwrap();

    let entries: Vec<(&[harumi::TextFragment], &str)> = vec![(&line1, "你好"), (&line2, "世界")];
    let suppressed = doc
        .page(1)
        .unwrap()
        .replace_text_fragments_batch(&entries, font, harumi::FragmentReplaceOpts::default())
        .unwrap();

    assert_eq!(suppressed, 10, "expected 10 ops suppressed (5 per line)");

    let out = doc.save_to_bytes().unwrap();
    let reloaded = Document::from_bytes(&out).unwrap();
    let after: String = reloaded
        .extract_text_runs(1)
        .unwrap()
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join("");

    assert!(
        !after.contains("Hello"),
        "original line 1 still present: {after:?}"
    );
    assert!(
        !after.contains("World"),
        "original line 2 still present: {after:?}"
    );
    assert!(
        after.contains("你好"),
        "translated line 1 missing: {after:?}"
    );
    assert!(
        after.contains("世界"),
        "translated line 2 missing: {after:?}"
    );
}

#[test]
fn can_suppress_fragment_ok_and_not_found() {
    let pdf = make_per_char_pdf("Hi");
    let mut doc = Document::from_bytes(&pdf).unwrap();
    let frags = doc.extract_text_runs(1).unwrap();
    assert_eq!(frags.len(), 2);

    // Before any suppression → Ok
    for f in &frags {
        assert!(
            doc.page(1).unwrap().can_suppress_fragment(f).is_ok(),
            "expected Ok before suppression"
        );
    }

    // After suppressing, the operator is gone → OperatorNotFound
    let font = doc.embed_font(FONT).unwrap();
    doc.page(1)
        .unwrap()
        .replace_text_fragments(&frags, "", font)
        .unwrap();

    for f in &frags {
        let r = doc.page(1).unwrap().can_suppress_fragment(f);
        assert_eq!(
            r,
            Err(harumi::FragmentReplaceFailureReason::OperatorNotFound),
            "expected OperatorNotFound after suppression"
        );
    }
}

// ---------------------------------------------------------------------------
// Layout preservation: text after a replacement must keep its position
// ---------------------------------------------------------------------------

/// Rewrite the first `<HEX> Tj` of page 1 with `f(hex)`.
fn rewrite_first_hex_tj(pdf_bytes: &[u8], f: impl Fn(&str) -> String) -> Vec<u8> {
    let mut ldoc = lopdf::Document::load_from(pdf_bytes).unwrap();
    let page_id = *ldoc.get_pages().values().next().unwrap();
    let cid = ldoc
        .get_object(page_id)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .as_reference()
        .unwrap();
    let content = String::from_utf8(ldoc.get_page_content(page_id)).unwrap();
    let tj = content.find("> Tj").unwrap();
    let lt = content[..tj].rfind('<').unwrap();
    let new = format!(
        "{}{}{}",
        &content[..lt],
        f(&content[lt + 1..tj]),
        &content[tj + 4..]
    );
    ldoc.objects.insert(
        cid,
        lopdf::Object::Stream(lopdf::Stream::new(
            lopdf::Dictionary::new(),
            new.into_bytes(),
        )),
    );
    let mut out = Vec::new();
    ldoc.save_to(&mut out).unwrap();
    out
}

fn visible_pdf(text: &str) -> Vec<u8> {
    let mut doc = Document::new((595.0, 842.0)).unwrap();
    let font = doc.embed_font(FONT).unwrap();
    doc.page(1)
        .unwrap()
        .add_text(
            text,
            font,
            [72.0, 700.0],
            14.0,
            harumi::Color::Rgb([0.0, 0.0, 0.0]),
        )
        .unwrap();
    doc.save_to_bytes().unwrap()
}

/// `HelloWorld` drawn as `<Hello> Tj <World> Tj`.
fn two_tj_pdf() -> Vec<u8> {
    rewrite_first_hex_tj(&visible_pdf("HelloWorld"), |h| {
        format!("<{}> Tj\n<{}> Tj", &h[..20], &h[20..])
    })
}

fn run_x(pdf: &[u8], text: &str) -> f32 {
    let doc = Document::from_bytes(pdf).unwrap();
    let runs = doc.extract_text_runs(1).unwrap();
    runs.iter()
        .find(|r| r.text == text)
        .unwrap_or_else(|| panic!("run {text:?} not found in {runs:?}"))
        .x
}

#[test]
fn following_text_keeps_position_preserve_font() {
    let pdf = two_tj_pdf();
    let before = run_x(&pdf, "World");
    let mut doc = Document::from_bytes(&pdf).unwrap();
    assert_eq!(
        doc.page(1)
            .unwrap()
            .replace_text_preserve_font("Hello", "Hel")
            .unwrap(),
        1
    );
    let out = doc.save_to_bytes().unwrap();
    assert!((run_x(&out, "World") - before).abs() < 0.05);
}

#[test]
fn following_text_keeps_position_new_font_and_resubset() {
    let pdf = two_tj_pdf();
    let before = run_x(&pdf, "World");

    let mut doc = Document::from_bytes(&pdf).unwrap();
    let font = doc.embed_font(FONT).unwrap();
    doc.page(1)
        .unwrap()
        .replace_text("Hello", "Hi", font)
        .unwrap();
    let out = doc.save_to_bytes().unwrap();
    assert!((run_x(&out, "World") - before).abs() < 0.05);

    let mut doc = Document::from_bytes(&pdf).unwrap();
    doc.page(1)
        .unwrap()
        .replace_text_resubset("Hello", "こんにちは世界", FONT)
        .unwrap();
    let out = doc.save_to_bytes().unwrap();
    assert!((run_x(&out, "World") - before).abs() < 0.05);
}

/// Re-editing a harumi-generated PDF must not reuse the `/HR0` resource name
/// of the existing font (that would garble the surrounding text).
#[test]
fn reembedded_font_gets_unique_resource_name() {
    let pdf = two_tj_pdf();
    let mut doc = Document::from_bytes(&pdf).unwrap();
    let font = doc.embed_font(FONT).unwrap();
    doc.page(1)
        .unwrap()
        .replace_text("Hello", "Hi", font)
        .unwrap();
    let out = doc.save_to_bytes().unwrap();
    let text = Document::from_bytes(&out).unwrap().extract_text(1).unwrap();
    assert!(text.contains("World"), "surrounding text intact: {text:?}");
    let ldoc = lopdf::Document::load_from(&out[..]).unwrap();
    let page_id = *ldoc.get_pages().values().next().unwrap();
    assert_eq!(ldoc.get_page_fonts(page_id).unwrap().len(), 2);
}

/// A match inside a single Tj (prefix and suffix in the same operator).
#[test]
fn substring_inside_single_tj_is_replaced() {
    let pdf = visible_pdf("HelloWorld!");
    let mut doc = Document::from_bytes(&pdf).unwrap();
    assert_eq!(
        doc.page(1)
            .unwrap()
            .replace_text_resubset("World", "世界", FONT)
            .unwrap(),
        1
    );
    let out = doc.save_to_bytes().unwrap();
    let text = Document::from_bytes(&out).unwrap().extract_text(1).unwrap();
    assert!(text.contains("Hello世界!"), "got {text:?}");
}

/// A match across kerned TJ elements; the kerning after the match and the
/// position of the following text are preserved.
#[test]
fn match_across_kerned_tj_elements() {
    let pdf = rewrite_first_hex_tj(&visible_pdf("HelloWorld"), |h| {
        // [<Hel> -80 <lo> 120 <World>] TJ
        format!(
            "[<{}> -80 <{}> 120 <{}>] TJ",
            &h[..12],
            &h[12..20],
            &h[20..]
        )
    });
    let before = run_x(&pdf, "World");
    let mut doc = Document::from_bytes(&pdf).unwrap();
    assert_eq!(
        doc.page(1)
            .unwrap()
            .replace_text_preserve_font("Hello", "Hel")
            .unwrap(),
        1
    );
    let out = doc.save_to_bytes().unwrap();
    let text = Document::from_bytes(&out).unwrap().extract_text(1).unwrap();
    assert!(text.contains("Hel"), "got {text:?}");
    assert!(!text.contains("Hello"), "got {text:?}");
    assert!((run_x(&out, "World") - before).abs() < 0.05);
}

fn run_of<'a>(runs: &'a [harumi::TextFragment], text: &str) -> &'a harumi::TextFragment {
    runs.iter()
        .find(|r| r.text == text)
        .unwrap_or_else(|| panic!("run {text:?} not found in {runs:?}"))
}

fn fit_opts() -> harumi::ReplaceOptions {
    let mut o = harumi::ReplaceOptions::default();
    o.fit_to_original_width = true;
    o
}

#[test]
fn fit_to_original_width_new_font_uses_horizontal_scale() {
    let pdf = two_tj_pdf();
    let doc0 = Document::from_bytes(&pdf).unwrap();
    let runs0 = doc0.extract_text_runs(1).unwrap();
    let orig = run_of(&runs0, "Hello").width;
    let world_x = run_of(&runs0, "World").x;

    // ~10 % wider than "Hello": handled by Tz alone, size unchanged.
    let mut doc = Document::from_bytes(&pdf).unwrap();
    let font = doc.embed_font(FONT).unwrap();
    doc.page(1)
        .unwrap()
        .replace_text_opts("Hello", "Hellos", font, fit_opts())
        .unwrap();
    let out = doc.save_to_bytes().unwrap();
    let runs = Document::from_bytes(&out)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let r = run_of(&runs, "Hellos");
    assert!((r.width - orig).abs() < 0.3, "width {} vs {orig}", r.width);
    assert!((r.font_size - 14.0).abs() < 0.01);
    assert!((run_of(&runs, "World").x - world_x).abs() < 0.05);
}

#[test]
fn fit_to_original_width_shrinks_font_after_tz_limit() {
    let pdf = two_tj_pdf();
    let runs0 = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let orig = run_of(&runs0, "Hello").width;

    let mut doc = Document::from_bytes(&pdf).unwrap();
    let font = doc.embed_font(FONT).unwrap();
    doc.page(1)
        .unwrap()
        .replace_text_opts("Hello", "Hello there", font, fit_opts())
        .unwrap();
    let out = doc.save_to_bytes().unwrap();
    let runs = Document::from_bytes(&out)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let r = run_of(&runs, "Hello there");
    assert!(r.font_size < 14.0 && r.font_size >= 14.0 * 0.6 - 0.01);
    assert!(r.width <= orig + 0.3, "width {} vs {orig}", r.width);
}

#[test]
fn fit_never_stretches_shorter_text() {
    let pdf = two_tj_pdf();
    let mut doc = Document::from_bytes(&pdf).unwrap();
    doc.page(1)
        .unwrap()
        .replace_text_preserve_font_opts("Hello", "Hel", fit_opts())
        .unwrap();
    let out = doc.save_to_bytes().unwrap();
    let content = {
        let l = lopdf::Document::load_from(&out[..]).unwrap();
        let pid = *l.get_pages().values().next().unwrap();
        String::from_utf8_lossy(&l.get_page_content(pid)).into_owned()
    };
    assert!(!content.contains(" Tz"), "{content}");
}

#[test]
fn fit_to_original_width_preserve_font() {
    let pdf = two_tj_pdf();
    let runs0 = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let orig = run_of(&runs0, "Hello").width;
    let world_x = run_of(&runs0, "World").x;

    let mut doc = Document::from_bytes(&pdf).unwrap();
    doc.page(1)
        .unwrap()
        .replace_text_preserve_font_opts("Hello", "HelloHello", fit_opts())
        .unwrap();
    let out = doc.save_to_bytes().unwrap();
    let runs = Document::from_bytes(&out)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let r = run_of(&runs, "HelloHello");
    assert!(r.width <= orig + 0.3, "width {} vs {orig}", r.width);
    assert!((run_of(&runs, "World").x - world_x).abs() < 0.05);
}

#[test]
fn wrap_to_original_width_keeps_following_text() {
    let pdf = two_tj_pdf();
    let runs0 = Document::from_bytes(&pdf)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let world = run_of(&runs0, "World").clone();
    let hello_w = run_of(&runs0, "Hello").width;

    let mut doc = Document::from_bytes(&pdf).unwrap();
    let mut opts = harumi::ReplaceOptions::default();
    opts.wrap_to_original_width = true;
    assert_eq!(
        doc.page(1)
            .unwrap()
            .replace_text_resubset_opts("Hello", "ab cd ef gh", FONT, opts)
            .unwrap(),
        1
    );
    let out = doc.save_to_bytes().unwrap();
    let runs = Document::from_bytes(&out)
        .unwrap()
        .extract_text_runs(1)
        .unwrap();
    let w = run_of(&runs, "World");
    assert!(
        (w.x - world.x).abs() < 0.05 && (w.y - world.y).abs() < 0.05,
        "{runs:?}"
    );
    // Wrapped lines sit below the original baseline, within the original width.
    let below: Vec<_> = runs.iter().filter(|r| r.y < world.y - 1.0).collect();
    assert!(!below.is_empty(), "{runs:?}");
    for r in runs.iter().filter(|r| r.text != "World") {
        assert!(r.width <= hello_w + 0.5, "{r:?} wider than {hello_w}");
    }
    // Leading defaults to 1.2 × size.
    let first_below = below.iter().map(|r| r.y).fold(f32::MIN, f32::max);
    assert!((world.y - first_below - 16.8).abs() < 0.1, "{runs:?}");
}

/// Active `Tc` / `Tz` / `Tw` state is included in the width compensation.
#[test]
fn following_text_keeps_position_with_tc_tz_state() {
    let pdf = rewrite_first_hex_tj(&visible_pdf("HelloWorld"), |h| {
        format!("1.5 Tc 80 Tz 3 Tw\n<{}> Tj\n<{}> Tj", &h[..20], &h[20..])
    });
    let before = run_x(&pdf, "World");
    for new in ["Hel", "HelloHello"] {
        let mut doc = Document::from_bytes(&pdf).unwrap();
        doc.page(1)
            .unwrap()
            .replace_text_preserve_font("Hello", new)
            .unwrap();
        let out = doc.save_to_bytes().unwrap();
        assert!((run_x(&out, "World") - before).abs() < 0.05, "{new}");

        let mut doc = Document::from_bytes(&pdf).unwrap();
        let font = doc.embed_font(FONT).unwrap();
        doc.page(1)
            .unwrap()
            .replace_text("Hello", new, font)
            .unwrap();
        let out = doc.save_to_bytes().unwrap();
        assert!((run_x(&out, "World") - before).abs() < 0.05, "{new}");
    }
}

#[test]
fn fit_width_factor_allows_wider_text() {
    let pdf = two_tj_pdf();
    let mut doc = Document::from_bytes(&pdf).unwrap();
    let mut opts = fit_opts();
    opts.fit_width_factor = Some(1.5);
    doc.page(1)
        .unwrap()
        .replace_text_preserve_font_opts("Hello", "HelloH", opts)
        .unwrap();
    let out = doc.save_to_bytes().unwrap();
    let l = lopdf::Document::load_from(&out[..]).unwrap();
    let pid = *l.get_pages().values().next().unwrap();
    let content = String::from_utf8_lossy(&l.get_page_content(pid)).into_owned();
    assert!(!content.contains(" Tz"), "fits within 1.5x: {content}");
}
