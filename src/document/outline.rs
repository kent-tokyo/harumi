//! Reading the document outline (bookmarks) as a tree.

use std::collections::HashSet;

use lopdf::{Dictionary, Object, ObjectId};

use super::dest::{DestResolver, ItemTarget, deref, deref_dict};
use super::types::Document;
use crate::error::Result;

/// Deepest outline nesting followed by [`Document::outline`].
const MAX_OUTLINE_DEPTH: usize = 64;
/// Most outline items read by [`Document::outline`].
const MAX_OUTLINE_ITEMS: usize = 100_000;

/// One entry of the document outline, as returned by [`Document::outline`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct OutlineItem {
    /// Display title, decoded from PDFDocEncoding, UTF-16BE or UTF-8.
    pub title: String,
    /// Target page, 1-based (`None` when the destination cannot be resolved).
    pub page: Option<u32>,
    /// Vertical position on the target page in PDF points (default user
    /// space, origin bottom-left), when the destination gives one.
    pub y: Option<f32>,
    /// Child items, in document order.
    pub children: Vec<OutlineItem>,
}

struct OutlineReader<'a> {
    doc: &'a lopdf::Document,
    dests: DestResolver<'a>,
    visited: HashSet<ObjectId>,
    items: usize,
}

impl Document {
    /// Reads the document outline (the bookmarks shown as a table of
    /// contents by PDF readers) as a tree.
    ///
    /// Destinations are resolved from `/Dest` (explicit arrays and named
    /// destinations, through the catalog's `/Dests` dictionary or the
    /// `/Names` → `/Dests` name tree) and from `/A` GoTo actions. Items whose
    /// destination cannot be resolved, or that point elsewhere (URI or
    /// remote GoTo actions), are kept with `page: None`.
    ///
    /// Malformed trees are read defensively: cycles in the `/First` / `/Next`
    /// chains are cut, and nesting and item count are bounded.
    ///
    /// Only the outline already in the document is read. Bookmarks queued
    /// with [`add_bookmark`](Document::add_bookmark) appear once the document
    /// is saved and loaded again.
    ///
    /// Returns an empty list when the document has no outline.
    ///
    /// ```
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = harumi::Document::new((595.0, 842.0))?;
    /// doc.insert_blank_page(1, (595.0, 842.0))?;
    /// doc.add_outline_item("Chapter 1", 1, 800.0, 1)?;
    /// doc.add_outline_item("Section 1.1", 2, 400.0, 2)?;
    /// let doc = harumi::Document::from_bytes(&doc.save_to_bytes()?)?;
    ///
    /// let outline = doc.outline()?;
    /// assert_eq!(outline[0].title, "Chapter 1");
    /// assert_eq!(outline[0].children[0].page, Some(2));
    /// # Ok(())
    /// # }
    /// ```
    pub fn outline(&self) -> Result<Vec<OutlineItem>> {
        let doc = &self.inner;
        let catalog = doc.catalog().ok();
        let Some(root) = catalog
            .and_then(|c| c.get(b"Outlines").ok())
            .and_then(|o| deref_dict(doc, o))
        else {
            return Ok(Vec::new());
        };
        let mut reader = OutlineReader {
            doc,
            dests: DestResolver::new(doc),
            visited: HashSet::new(),
            items: 0,
        };
        if let Some(Ok(Object::Reference(id))) = catalog.map(|c| c.get(b"Outlines")) {
            reader.visited.insert(*id);
        }
        Ok(reader.children(root, 0))
    }
}

impl<'a> OutlineReader<'a> {
    fn children(&mut self, parent: &'a Dictionary, depth: usize) -> Vec<OutlineItem> {
        let mut out = Vec::new();
        if depth >= MAX_OUTLINE_DEPTH {
            return out;
        }
        let mut next = parent.get(b"First").ok();
        while let Some(obj) = next {
            if self.items >= MAX_OUTLINE_ITEMS {
                break;
            }
            if let Object::Reference(id) = obj
                && !self.visited.insert(*id)
            {
                break;
            }
            let Some(dict) = deref_dict(self.doc, obj) else {
                break;
            };
            self.items += 1;
            let title = dict
                .get(b"Title")
                .ok()
                .and_then(|o| deref(self.doc, o))
                .and_then(|o| match o {
                    Object::String(bytes, _) => Some(decode_text_string(bytes)),
                    _ => None,
                })
                .unwrap_or_default();
            let (page, y) = self.target(dict).unwrap_or((None, None));
            let children = self.children(dict, depth + 1);
            out.push(OutlineItem {
                title,
                page,
                y,
                children,
            });
            next = dict.get(b"Next").ok();
        }
        out
    }

    /// (page, y) of an outline item's destination.
    fn target(&mut self, item: &'a Dictionary) -> Option<(Option<u32>, Option<f32>)> {
        match self.dests.item_target(item)? {
            ItemTarget::Dest(d) => Some((d.page, d.top)),
            _ => None,
        }
    }
}

/// Decode a PDF text string: UTF-16BE (BOM), UTF-8 (BOM, or valid UTF-8
/// as written by some producers), otherwise PDFDocEncoding.
pub(crate) fn decode_text_string(bytes: &[u8]) -> String {
    let s = if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        // Non-standard UTF-16LE seen in the wild.
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else if !bytes.is_ascii()
        && let Ok(s) = std::str::from_utf8(bytes)
    {
        s.to_owned()
    } else {
        bytes.iter().map(|&b| pdf_doc_char(b)).collect()
    };
    s.trim_end_matches('\0').to_owned()
}

/// One PDFDocEncoding byte as a char (undefined codes map to U+FFFD).
fn pdf_doc_char(b: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{2022}', '\u{2020}', '\u{2021}', '\u{2026}', '\u{2014}', '\u{2013}', '\u{0192}',
        '\u{2044}', '\u{2039}', '\u{203A}', '\u{2212}', '\u{2030}', '\u{201E}', '\u{201C}',
        '\u{201D}', '\u{2018}', '\u{2019}', '\u{201A}', '\u{2122}', '\u{FB01}', '\u{FB02}',
        '\u{0141}', '\u{0152}', '\u{0160}', '\u{0178}', '\u{017D}', '\u{0131}', '\u{0142}',
        '\u{0153}', '\u{0161}', '\u{017E}', '\u{FFFD}',
    ];
    const LOW: [char; 8] = [
        '\u{02D8}', '\u{02C7}', '\u{02C6}', '\u{02D9}', '\u{02DD}', '\u{02DB}', '\u{02DA}',
        '\u{02DC}',
    ];
    match b {
        0x18..=0x1F => LOW[(b - 0x18) as usize],
        0x80..=0x9F => HIGH[(b - 0x80) as usize],
        0xA0 => '\u{20AC}',
        0xAD => '\u{FFFD}',
        _ => b as char,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_text_strings() {
        assert_eq!(decode_text_string(b"Intro"), "Intro");
        assert_eq!(
            decode_text_string(&[0xFE, 0xFF, 0x65, 0xE5, 0x67, 0x2C]),
            "日本"
        );
        assert_eq!(decode_text_string("第1章".as_bytes()), "第1章");
        assert_eq!(decode_text_string(&[0x93, b'x', 0x84]), "\u{FB01}x\u{2014}");
        assert_eq!(decode_text_string(&[0xE9]), "é");
        assert_eq!(decode_text_string(b"A\0"), "A");
    }
}
