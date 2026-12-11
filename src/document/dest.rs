//! Resolving PDF destinations and link actions, shared by the outline and
//! link-annotation readers.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Object, ObjectId};

/// Deepest name-tree nesting followed when resolving named destinations.
const MAX_NAME_TREE_DEPTH: usize = 32;

/// A resolved explicit destination, in default user space of the target page.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResolvedDest {
    /// Target page, 1-based.
    pub(crate) page: Option<u32>,
    /// Left edge, when the destination gives one.
    pub(crate) left: Option<f32>,
    /// Top edge, when the destination gives one.
    pub(crate) top: Option<f32>,
    /// Zoom factor (`XYZ` only; `None` or 0 means "keep current").
    pub(crate) zoom: Option<f32>,
}

/// What clicking an outline item or link annotation does.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ItemTarget {
    /// Go to a place in this document (`/Dest`, or `/A` GoTo).
    Dest(ResolvedDest),
    /// A named or explicit destination that could not be resolved.
    UnresolvedDest,
    /// `/A` URI action.
    Uri(String),
    /// `/A` GoToR (remote) or GoToE action.
    Remote {
        file: Option<String>,
        dest: Option<String>,
    },
    /// `/A` Launch action.
    Launch { file: Option<String> },
    /// `/A` Named action (e.g. `NextPage`).
    Named(String),
    /// Any other action type, by its `/S` name.
    Other(String),
}

pub(crate) struct DestResolver<'a> {
    doc: &'a lopdf::Document,
    catalog: Option<&'a Dictionary>,
    pages: HashMap<ObjectId, u32>,
    page_count: u32,
    named: Option<HashMap<Vec<u8>, &'a Object>>,
}

impl<'a> DestResolver<'a> {
    pub(crate) fn new(doc: &'a lopdf::Document) -> Self {
        let pages = doc.get_pages();
        Self {
            doc,
            catalog: doc.catalog().ok(),
            page_count: pages.len() as u32,
            pages: pages.into_iter().map(|(n, id)| (id, n)).collect(),
            named: None,
        }
    }

    /// Target of a dictionary carrying `/Dest` or `/A` (outline item or link
    /// annotation). `None` when it has neither.
    pub(crate) fn item_target(&mut self, item: &'a Dictionary) -> Option<ItemTarget> {
        if let Ok(dest) = item.get(b"Dest") {
            return Some(self.dest_target(dest));
        }
        let action = deref_dict(self.doc, item.get(b"A").ok()?)?;
        Some(self.action_target(action))
    }

    fn dest_target(&mut self, dest: &'a Object) -> ItemTarget {
        match self.dest(dest, 0) {
            Some(d) => ItemTarget::Dest(d),
            None => ItemTarget::UnresolvedDest,
        }
    }

    fn action_target(&mut self, action: &'a Dictionary) -> ItemTarget {
        let kind = match action.get(b"S").ok().and_then(|o| deref(self.doc, o)) {
            Some(Object::Name(n)) => n.clone(),
            _ => Vec::new(),
        };
        let string = |key: &[u8]| -> Option<String> {
            match action.get(key).ok().and_then(|o| deref(self.doc, o))? {
                Object::String(bytes, _) => Some(super::outline::decode_text_string(bytes)),
                Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
                _ => None,
            }
        };
        match kind.as_slice() {
            b"GoTo" => match action.get(b"D") {
                Ok(d) => self.dest_target(d),
                Err(_) => ItemTarget::UnresolvedDest,
            },
            b"URI" => {
                // URIs are 7-bit ASCII per spec; keep raw bytes rather than
                // PDFDocEncoding-decoding them.
                let uri = match action.get(b"URI").ok().and_then(|o| deref(self.doc, o)) {
                    Some(Object::String(bytes, _)) => String::from_utf8_lossy(bytes).into_owned(),
                    _ => String::new(),
                };
                ItemTarget::Uri(uri)
            }
            b"GoToR" | b"GoToE" => ItemTarget::Remote {
                file: self.file_spec(action.get(b"F").ok()),
                dest: string(b"D"),
            },
            b"Launch" => ItemTarget::Launch {
                file: self.file_spec(action.get(b"F").ok()),
            },
            b"Named" => ItemTarget::Named(string(b"N").unwrap_or_default()),
            other => ItemTarget::Other(String::from_utf8_lossy(other).into_owned()),
        }
    }

    /// File name of a file specification (string or dictionary).
    fn file_spec(&self, obj: Option<&'a Object>) -> Option<String> {
        match deref(self.doc, obj?)? {
            Object::String(bytes, _) => Some(super::outline::decode_text_string(bytes)),
            Object::Dictionary(d) => {
                [&b"UF"[..], b"F", b"Unix", b"DOS", b"Mac"]
                    .iter()
                    .find_map(|k| match d.get(k).ok().and_then(|o| deref(self.doc, o)) {
                        Some(Object::String(bytes, _)) => {
                            Some(super::outline::decode_text_string(bytes))
                        }
                        _ => None,
                    })
            }
            _ => None,
        }
    }

    fn dest(&mut self, obj: &'a Object, hops: usize) -> Option<ResolvedDest> {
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

    fn explicit_dest(&self, arr: &[Object]) -> ResolvedDest {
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
        // Indices of (left, top, zoom) in the destination array.
        let (left, top, zoom) = match kind {
            Some(b"XYZ") => (Some(2), Some(3), Some(4)),
            Some(b"FitH") | Some(b"FitBH") => (None, Some(2), None),
            Some(b"FitV") | Some(b"FitBV") => (Some(2), None, None),
            Some(b"FitR") => (Some(2), Some(5), None),
            _ => (None, None, None),
        };
        let num = |i: Option<usize>| {
            i.and_then(|i| arr.get(i))
                .and_then(|o| deref(self.doc, o))
                .and_then(|o| match o {
                    Object::Integer(i) => Some(*i as f32),
                    Object::Real(r) => Some(*r as f32),
                    _ => None,
                })
                .filter(|v| v.is_finite())
        };
        ResolvedDest {
            page,
            left: num(left),
            top: num(top),
            zoom: num(zoom).filter(|z| *z > 0.0),
        }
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
pub(crate) fn deref<'a>(doc: &'a lopdf::Document, mut obj: &'a Object) -> Option<&'a Object> {
    for _ in 0..16 {
        match obj {
            Object::Reference(id) => obj = doc.get_object(*id).ok()?,
            other => return Some(other),
        }
    }
    None
}

pub(crate) fn deref_dict<'a>(doc: &'a lopdf::Document, obj: &'a Object) -> Option<&'a Dictionary> {
    match deref(doc, obj)? {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}
