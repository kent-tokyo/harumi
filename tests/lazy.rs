//! Incremental loading with `LazyDocument`.

use harumi::lopdf::{self, Object, SaveOptions, Stream, dictionary};
use harumi::{ChunkedSource, Document, Error, LazyDocument, LinkTarget};

const NOTO: &[u8] = include_bytes!("fixtures/NotoSansJP-Regular.ttf");

/// A `pages`-page PDF with text on each page and a link on page 1 to the
/// last page, padded with a large stream per page so pages are far apart.
fn many_pages(pages: u32, compressed: bool) -> Vec<u8> {
    let mut doc = Document::new((300.0, 400.0)).unwrap();
    for i in 1..pages {
        doc.insert_blank_page(i, (300.0, 400.0)).unwrap();
    }
    let font = doc.embed_font(NOTO).unwrap();
    for i in 1..=pages {
        doc.page(i)
            .unwrap()
            .add_text(
                &format!("Page {i} ページ"),
                font,
                [20.0, 300.0],
                14.0,
                [0.0, 0.0, 0.0],
            )
            .unwrap();
    }
    doc.page(1)
        .unwrap()
        .add_link_internal([20.0, 100.0, 50.0, 20.0], pages)
        .unwrap();
    let bytes = doc.save_to_bytes().unwrap();

    // Pad every page with its own 20 KB comment-only content stream.
    let mut pdf = lopdf::Document::load_mem(&bytes).unwrap();
    for (_, page_id) in pdf.get_pages() {
        let pad = Stream::new(dictionary! {}, vec![b'%'; 20_000]);
        let pad_id = pdf.add_object(pad);
        let page = pdf.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
        let mut contents = match page.get(b"Contents").unwrap().clone() {
            Object::Array(a) => a,
            other => vec![other],
        };
        contents.push(Object::Reference(pad_id));
        page.set("Contents", contents);
    }
    let mut out = Vec::new();
    if compressed {
        let opts = SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .build();
        pdf.save_with_options(&mut out, opts).unwrap();
    } else {
        pdf.save_to(&mut out).unwrap();
    }
    out
}

#[test]
fn pages_match_the_fully_loaded_document() {
    for compressed in [false, true] {
        let bytes = many_pages(5, compressed);
        let full = Document::from_bytes(&bytes).unwrap();
        let mut lazy = LazyDocument::open(bytes.clone()).unwrap();
        assert_eq!(lazy.page_count(), 5);
        lazy.load_page(3).unwrap();
        lazy.load_page(1).unwrap();
        let doc = lazy.document();
        for page in [1, 3] {
            assert_eq!(
                doc.extract_text(page).unwrap(),
                full.extract_text(page).unwrap(),
                "page {page}, compressed {compressed}"
            );
        }
        assert_eq!(doc.extract_text(2).unwrap(), "", "page 2 is not loaded");
        // The link resolves to the last page by number.
        let links = doc.links(1).unwrap();
        assert!(
            matches!(links[0].target, LinkTarget::Page { page: 5, .. }),
            "{links:?}"
        );
        assert_eq!(lazy.page_size(4).unwrap(), (300.0, 400.0));
    }
}

#[cfg(feature = "render")]
#[test]
fn rendered_page_matches_the_fully_loaded_document() {
    use harumi::RenderOptions;
    let bytes = many_pages(3, true);
    let full = Document::from_bytes(&bytes).unwrap();
    let mut lazy = LazyDocument::open(bytes.as_slice()).unwrap();
    lazy.load_page(2).unwrap();
    let a = lazy
        .document()
        .render_page(2, &RenderOptions::new())
        .unwrap();
    let b = full.render_page(2, &RenderOptions::new()).unwrap();
    assert_eq!(a.data, b.data);
    assert!(a.data.iter().any(|&v| v < 128), "text was drawn");
}

#[test]
fn loading_one_page_reads_a_small_fraction() {
    let bytes = many_pages(60, false);
    let mut lazy = LazyDocument::open(bytes.as_slice()).unwrap();
    lazy.load_page(1).unwrap();
    let read = lazy.bytes_read();
    assert!(
        read * 10 < bytes.len() as u64,
        "read {read} of {} bytes",
        bytes.len()
    );
    assert_eq!(lazy.document().page_count(), 60);
}

#[test]
fn chunked_source_asks_for_missing_ranges() {
    let bytes = many_pages(40, true);
    let source = ChunkedSource::new(bytes.len() as u64, 8 * 1024);
    let mut fetched = 0u64;
    let mut fetch = |source: &ChunkedSource, ranges: Vec<std::ops::Range<u64>>| {
        for r in ranges {
            fetched += r.end - r.start;
            source.add_range(r.start, bytes[r.start as usize..r.end as usize].to_vec());
        }
    };
    let mut rounds = 0;
    let mut lazy = loop {
        rounds += 1;
        assert!(rounds < 50, "open did not converge");
        match LazyDocument::open(&source) {
            Ok(l) => break l,
            Err(Error::RangeNotLoaded(r)) => fetch(&source, r),
            Err(e) => panic!("{e}"),
        }
    };
    loop {
        rounds += 1;
        assert!(rounds < 100, "load_page did not converge");
        match lazy.load_page(7) {
            Ok(()) => break,
            Err(Error::RangeNotLoaded(r)) => fetch(&source, r),
            Err(e) => panic!("{e}"),
        }
    }
    assert_eq!(lazy.document().extract_text(7).unwrap(), "Page 7 ページ");
    assert!(
        fetched * 4 < bytes.len() as u64,
        "fetched {fetched} of {} bytes",
        bytes.len()
    );
}

#[test]
fn incremental_updates_and_outline() {
    let mut doc = Document::new((300.0, 400.0)).unwrap();
    doc.insert_blank_page(1, (300.0, 400.0)).unwrap();
    doc.add_outline_item("Second", 2, 380.0, 1).unwrap();
    let bytes = doc.save_to_bytes().unwrap();

    // Append an update that replaces page 2's MediaBox.
    let pdf = lopdf::Document::load_mem(&bytes).unwrap();
    let page2 = *pdf.get_pages().get(&2).unwrap();
    let mut page = pdf.get_dictionary(page2).unwrap().clone();
    page.set("MediaBox", vec![0.into(), 0.into(), 500.into(), 250.into()]);
    let mut out = bytes.clone();
    let prev = harumi_startxref(&bytes);
    let at = out.len();
    out.extend_from_slice(format!("{} {} obj\n", page2.0, page2.1).as_bytes());
    let mut body = Vec::new();
    write_dict(&page, &mut body);
    out.extend_from_slice(&body);
    out.extend_from_slice(b"\nendobj\n");
    let xref_at = out.len();
    let root = pdf.trailer.get(b"Root").unwrap().as_reference().unwrap();
    out.extend_from_slice(
        format!(
            "xref\n{} 1\n{:010} {:05} n \ntrailer\n<</Size {} /Root {} {} R /Prev {}>>\nstartxref\n{}\n%%EOF\n",
            page2.0, at, page2.1, pdf.max_id + 1, root.0, root.1, prev, xref_at
        )
        .as_bytes(),
    );

    let mut lazy = LazyDocument::open(out).unwrap();
    assert_eq!(lazy.page_size(2).unwrap(), (500.0, 250.0));
    assert_eq!(lazy.page_size(1).unwrap(), (300.0, 400.0));
    lazy.load_outline().unwrap();
    let outline = lazy.document().outline().unwrap();
    assert_eq!(outline[0].title, "Second");
    assert_eq!(outline[0].page, Some(2));
}

#[test]
fn rejects_garbage_and_bad_pages() {
    assert!(LazyDocument::open(b"not a pdf at all".to_vec()).is_err());
    let mut lazy = LazyDocument::open(many_pages(2, false)).unwrap();
    assert!(matches!(lazy.load_page(3), Err(Error::PageNotFound(3))));
}

fn harumi_startxref(bytes: &[u8]) -> usize {
    let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap();
    std::str::from_utf8(&bytes[at + 9..])
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

/// Minimal writer for the dictionary types this test uses.
fn write_dict(d: &lopdf::Dictionary, out: &mut Vec<u8>) {
    out.extend_from_slice(b"<<");
    for (k, v) in d.iter() {
        out.push(b'/');
        out.extend_from_slice(k);
        out.push(b' ');
        write_obj(v, out);
        out.push(b' ');
    }
    out.extend_from_slice(b">>");
}

fn write_obj(o: &Object, out: &mut Vec<u8>) {
    match o {
        Object::Integer(i) => out.extend_from_slice(i.to_string().as_bytes()),
        Object::Real(r) => out.extend_from_slice(r.to_string().as_bytes()),
        Object::Name(n) => {
            out.push(b'/');
            out.extend_from_slice(n);
        }
        Object::Reference((n, g)) => out.extend_from_slice(format!("{n} {g} R").as_bytes()),
        Object::Array(a) => {
            out.push(b'[');
            for v in a {
                write_obj(v, out);
                out.push(b' ');
            }
            out.push(b']');
        }
        Object::Dictionary(d) => write_dict(d, out),
        Object::Boolean(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Object::Null => out.extend_from_slice(b"null"),
        other => panic!("unsupported in test writer: {other:?}"),
    }
}

#[test]
fn corrupted_files_fail_cleanly() {
    let bytes = many_pages(3, true);
    let step = bytes.len() / 300;
    for i in (0..bytes.len()).step_by(step.max(1)) {
        for b in [0u8, b'(', b'<', b'9'] {
            let mut bad = bytes.clone();
            bad[i] = b;
            if let Ok(mut lazy) = LazyDocument::open(bad.as_slice()) {
                for p in 1..=lazy.page_count().min(4) {
                    let _ = lazy.load_page(p);
                }
                let _ = lazy.load_outline();
            }
        }
        // Truncated files too.
        let _ = LazyDocument::open(&bytes[..i]);
    }
}
