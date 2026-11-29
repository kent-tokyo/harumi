//! Reading the document outline (bookmarks) as a tree.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Object, ObjectId};

use super::types::Document;
use crate::error::Result;

/// Deepest outline nesting followed by [`Document::outline`].
const MAX_OUTLINE_DEPTH: usize = 64;
/// Most outline items read by [`Document::outline`].
const MAX_OUTLINE_ITEMS: usize = 100_000;
/// Deepest name-tree nesting followed when resolving named destinations.
const MAX_NAME_TREE_DEPTH: usize = 32;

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
    catalog: Option<&'a Dictionary>,
    pages: HashMap<ObjectId, u32>,
    page_count: u32,
    named: Option<HashMap<Vec<u8>, &'a Object>>,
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
        let pages = doc.get_pages();
        let mut reader = OutlineReader {
            doc,
            catalog,
            page_count: pages.len() as u32,
            pages: pages.into_iter().map(|(n, id)| (id, n)).collect(),
            named: None,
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
        if let Ok(dest) = item.get(b"Dest") {
            return self.dest(dest, 0);
        }
        let action = deref_dict(self.doc, item.get(b"A").ok()?)?;
        let kind = action.get(b"S").ok().and_then(|o| deref(self.doc, o))?;
        if !matches!(kind, Object::Name(n) if n == b"GoTo") {
            return None;
        }
        self.dest(action.get(b"D").ok()?, 0)
    }

    fn dest(&mut self, obj: &'a Object, hops: usize) -> Option<(Option<u32>, Option<f32>)> {
        if hops > 4 {
            return None;
        }
        match deref(self.doc, obj)? {
            Object::Array(arr) => Some(self.explicit_dest(arr)),
            Object::Name(name) | Object::String(name, _) => {
                let target = self.named_dest(name)?;
                self.dest(target, hops + 1)
            }
            // A named-destination value may be a dictionary holding /D.
            Object::Dictionary(d) => self.dest(d.get(b"D").ok()?, hops + 1),
            _ => None,
        }
    }

    fn explicit_dest(&self, arr: &[Object]) -> (Option<u32>, Option<f32>) {
        let page = match arr.first() {
            Some(Object::Reference(id)) => self.pages.get(id).copied(),
            // Some writers store a 0-based page index instead of a reference.
            Some(Object::Integer(i)) if *i >= 0 && (*i as u64) < self.page_count as u64 => {
                Some(*i as u32 + 1)
            }
            _ => None,
        };
        let kind = arr.get(1).and_then(|o| match deref(self.doc, o) {
            Some(Object::Name(n)) => Some(n.as_slice()),
            _ => None,
        });
        let top_index = match kind {
            Some(b"XYZ") => Some(3),
            Some(b"FitH") | Some(b"FitBH") => Some(2),
            Some(b"FitR") => Some(5),
            _ => None,
        };
        let y = top_index
            .and_then(|i| arr.get(i))
            .and_then(|o| deref(self.doc, o))
            .and_then(|o| match o {
                Object::Integer(i) => Some(*i as f32),
                Object::Real(r) => Some(*r),
                _ => None,
            })
            .filter(|y| y.is_finite());
        (page, y)
    }

    fn named_dest(&mut self, name: &[u8]) -> Option<&'a Object> {
        if self.named.is_none() {
            self.named = Some(self.collect_named());
        }
        self.named.as_ref()?.get(name).copied()
    }

    /// All named destinations: the PDF 1.1 `/Dests` dictionary, then the
    /// `/Names` → `/Dests` name tree (which wins on duplicates).
    fn collect_named(&self) -> HashMap<Vec<u8>, &'a Object> {
        let mut map = HashMap::new();
        let Some(catalog) = self.catalog else {
            return map;
        };
        if let Some(dests) = catalog
            .get(b"Dests")
            .ok()
            .and_then(|o| deref_dict(self.doc, o))
        {
            for (k, v) in dests.iter() {
                map.insert(k.clone(), v);
            }
        }
        if let Some(tree) = catalog
            .get(b"Names")
            .ok()
            .and_then(|o| deref_dict(self.doc, o))
            .and_then(|n| n.get(b"Dests").ok())
            .and_then(|o| deref_dict(self.doc, o))
        {
            let mut seen = HashSet::new();
            self.walk_name_tree(tree, 0, &mut seen, &mut map);
        }
        map
    }

    fn walk_name_tree(
        &self,
        node: &'a Dictionary,
        depth: usize,
        seen: &mut HashSet<ObjectId>,
        map: &mut HashMap<Vec<u8>, &'a Object>,
    ) {
        if depth > MAX_NAME_TREE_DEPTH {
            return;
        }
        if let Some(Object::Array(names)) = node.get(b"Names").ok().and_then(|o| deref(self.doc, o))
        {
            for pair in names.as_chunks::<2>().0 {
                if let Some(Object::String(key, _)) = deref(self.doc, &pair[0]) {
                    map.insert(key.clone(), &pair[1]);
                }
            }
        }
        if let Some(Object::Array(kids)) = node.get(b"Kids").ok().and_then(|o| deref(self.doc, o)) {
            for kid in kids {
                if let Object::Reference(id) = kid
                    && !seen.insert(*id)
                {
                    continue;
                }
                if let Some(d) = deref_dict(self.doc, kid) {
                    self.walk_name_tree(d, depth + 1, seen, map);
                }
            }
        }
    }
}

/// Follow references, bounded to survive cycles.
fn deref<'a>(doc: &'a lopdf::Document, mut obj: &'a Object) -> Option<&'a Object> {
    for _ in 0..16 {
        match obj {
            Object::Reference(id) => obj = doc.get_object(*id).ok()?,
            other => return Some(other),
        }
    }
    None
}

fn deref_dict<'a>(doc: &'a lopdf::Document, obj: &'a Object) -> Option<&'a Dictionary> {
    match deref(doc, obj)? {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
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
