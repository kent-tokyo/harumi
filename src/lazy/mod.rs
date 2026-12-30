//! Opening large PDFs incrementally from a range-readable source.

mod parse;
mod source;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use lopdf::{Dictionary, Object, ObjectId};

use crate::Document;
use crate::error::{Error, Result};
use parse::{Parse, XrefEntry};

#[cfg(not(target_arch = "wasm32"))]
pub use source::FileSource;
pub use source::{ChunkedSource, RangeSource};

/// Bytes read from the end of the file to find `startxref`.
const TAIL: u64 = 2048;
/// Largest single object (or cross-reference section) read.
const MAX_OBJECT_BYTES: u64 = 512 * 1024 * 1024;
/// Most cross-reference sections followed through `/Prev`.
const MAX_XREF_SECTIONS: usize = 1024;
/// Most objects one load step fetches (guards against runaway graphs).
const MAX_OBJECTS_PER_LOAD: usize = 2_000_000;
/// Page attributes inherited from the page tree.
const INHERITED: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];

/// A PDF opened from a [`RangeSource`] that reads objects only when a page
/// (or the outline) needs them.
///
/// [`open`](Self::open) reads the trailer, the cross-reference sections and
/// the page tree's inner nodes. [`load_page`](Self::load_page) then fetches
/// just the objects page N uses (its content, resources, annotations), and
/// [`document`](Self::document) gives a [`Document`] for rendering,
/// extraction and links of the pages loaded so far, with page numbers as
/// in the full file. Linearized and ordinary files are both supported:
/// only the cross-reference data has to be read up front.
///
/// With a [`ChunkedSource`], each call may fail with
/// [`Error::RangeNotLoaded`] listing the byte ranges to fetch; add them and
/// call again. Work already done is kept, so each retry gets further.
///
/// Encrypted files are not supported; open them with
/// [`Document::from_bytes_with_password`].
///
/// ```
/// use harumi::LazyDocument;
///
/// # fn main() -> harumi::Result<()> {
/// # let mut doc = harumi::Document::new((595.0, 842.0))?;
/// # doc.insert_blank_page(1, (595.0, 842.0))?;
/// # let bytes = doc.save_to_bytes()?;
/// let mut lazy = LazyDocument::open(bytes)?;
/// assert_eq!(lazy.page_count(), 2);
/// lazy.load_page(2)?;
/// let runs = lazy.document().extract_text_runs(2)?;
/// # let _ = runs;
/// # Ok(())
/// # }
/// ```
pub struct LazyDocument<S: RangeSource> {
    src: S,
    xref: HashMap<u32, XrefEntry>,
    /// Sorted in-file object offsets (and the xref offsets), for sizing reads.
    offsets: Vec<u64>,
    obj_streams: HashMap<u32, Arc<BTreeMap<ObjectId, Object>>>,
    doc: Document,
    /// Page objects inserted as placeholders, not read from the file yet.
    stubs: HashSet<ObjectId>,
    /// Pages whose whole object graph is loaded.
    loaded_pages: HashSet<ObjectId>,
    outline_loaded: bool,
    bytes_read: u64,
    reads: u64,
}

impl<S: RangeSource> std::fmt::Debug for LazyDocument<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyDocument")
            .field("len", &self.src.byte_len())
            .field("objects", &self.xref.len())
            .field("loaded_pages", &self.loaded_pages.len())
            .field("bytes_read", &self.bytes_read)
            .finish()
    }
}

/// Failure while fetching one object: retryable missing ranges, or a hard
/// error.
enum Fetch {
    Missing(Vec<Range<u64>>),
    Fail(Error),
}

impl From<Error> for Fetch {
    fn from(e: Error) -> Self {
        match e {
            Error::RangeNotLoaded(r) => Fetch::Missing(r),
            other => Fetch::Fail(other),
        }
    }
}

impl From<Fetch> for Error {
    fn from(f: Fetch) -> Self {
        match f {
            Fetch::Missing(r) => Error::RangeNotLoaded(r),
            Fetch::Fail(e) => e,
        }
    }
}

type FResult<T> = std::result::Result<T, Fetch>;

fn invalid(msg: impl Into<String>) -> Fetch {
    Fetch::Fail(Error::InvalidInput(msg.into()))
}

/// Collects missing ranges across several fetches, so one retry can fetch
/// them all.
#[derive(Default)]
struct Missing(Vec<Range<u64>>);

impl Missing {
    fn note<T>(&mut self, r: FResult<T>) -> Result<Option<T>> {
        match r {
            Ok(v) => Ok(Some(v)),
            Err(Fetch::Missing(r)) => {
                self.0.extend(r);
                Ok(None)
            }
            Err(Fetch::Fail(e)) => Err(e),
        }
    }

    fn finish(mut self) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        self.0.sort_by_key(|r| r.start);
        Err(Error::RangeNotLoaded(merge_ranges(self.0)))
    }
}

/// Merges ranges that overlap or touch. `sorted` is ordered by start.
///
/// Proved in `formal/lean/Ranges.lean`.
fn merge_ranges(sorted: Vec<Range<u64>>) -> Vec<Range<u64>> {
    let mut out: Vec<Range<u64>> = Vec::new();
    for r in sorted {
        match out.last_mut() {
            Some(last) if last.end >= r.start => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

/// The next, larger read length after `n` bytes were too few, or `None` when
/// nothing larger is allowed: the file has no more bytes or the object limit
/// is reached. Every `Some` is longer than `n`, so read loops end.
///
/// Model-checked in `formal/tla/ObjectRead.tla`.
fn grow_window(n: u64, remaining: u64) -> Option<u64> {
    let next = n.saturating_mul(4).min(remaining).min(MAX_OBJECT_BYTES);
    (next > n).then_some(next)
}

impl<S: RangeSource> LazyDocument<S> {
    /// Read the cross-reference data, trailer, catalog and page tree.
    ///
    /// # Errors
    /// [`Error::RangeNotLoaded`] when the source still lacks bytes;
    /// [`Error::InvalidInput`] for a file that is not a readable,
    /// unencrypted PDF.
    pub fn open(src: S) -> Result<Self> {
        let mut lazy = Self {
            src,
            xref: HashMap::new(),
            offsets: Vec::new(),
            obj_streams: HashMap::new(),
            doc: Document::from_inner(lopdf::Document::with_version("1.7")),
            stubs: HashSet::new(),
            loaded_pages: HashSet::new(),
            outline_loaded: false,
            bytes_read: 0,
            reads: 0,
        };
        lazy.read_structure()?;
        Ok(lazy)
    }

    /// Number of pages, from the page tree read by [`open`](Self::open).
    pub fn page_count(&self) -> u32 {
        self.doc.page_count()
    }

    /// Bytes read from the source so far.
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// Range reads issued to the source so far.
    pub fn read_count(&self) -> u64 {
        self.reads
    }

    /// The pages and outline loaded so far, as a [`Document`]. Pages not
    /// yet passed to [`load_page`](Self::load_page) are empty placeholders.
    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// The loaded part as an owned [`Document`].
    pub fn into_document(self) -> Document {
        self.doc
    }

    /// Fetch every object page `page` (1-based) needs: the page dictionary,
    /// inherited attributes, content streams, resources and annotations.
    /// Other pages it references (link targets) stay placeholders.
    ///
    /// # Errors
    /// [`Error::PageNotFound`], [`Error::RangeNotLoaded`], or
    /// [`Error::InvalidInput`] for unreadable objects.
    pub fn load_page(&mut self, page: u32) -> Result<()> {
        let id = self.page_dict(page)?;
        if self.loaded_pages.contains(&id) {
            return Ok(());
        }
        let mut roots = Vec::new();
        if let Some(Object::Dictionary(d)) = self.doc.inner.objects.get(&id) {
            for (k, v) in d.iter() {
                if k != b"Parent" {
                    roots.push(v.clone());
                }
            }
        }
        roots.extend(self.inherited_values(id, &INHERITED));
        self.load_closure(roots)?;
        self.loaded_pages.insert(id);
        Ok(())
    }

    /// Size of page `page` as [`Document::page_size`] reports it, reading
    /// only its page dictionary and box entries.
    ///
    /// # Errors
    /// As [`load_page`](Self::load_page).
    pub fn page_size(&mut self, page: u32) -> Result<(f32, f32)> {
        let id = self.page_dict(page)?;
        let keys: [&[u8]; 4] = [b"MediaBox", b"CropBox", b"Rotate", b"UserUnit"];
        let mut roots = Vec::new();
        if let Some(Object::Dictionary(d)) = self.doc.inner.objects.get(&id) {
            roots.extend(keys.iter().filter_map(|k| d.get(k).ok().cloned()));
        }
        roots.extend(self.inherited_values(id, &keys));
        self.load_closure(roots)?;
        self.doc.page_size(page)
    }

    /// Fetch the outline and named destinations, so
    /// [`Document::outline`] works on [`document`](Self::document).
    ///
    /// # Errors
    /// [`Error::RangeNotLoaded`] or [`Error::InvalidInput`].
    pub fn load_outline(&mut self) -> Result<()> {
        if self.outline_loaded {
            return Ok(());
        }
        let mut roots = Vec::new();
        if let Ok(catalog) = self.doc.inner.catalog() {
            roots.extend(catalog.get(b"Outlines").ok().cloned());
            roots.extend(catalog.get(b"Dests").ok().cloned());
            let names = catalog.get(b"Names").ok().cloned();
            if let Some(names) = names {
                // Only the /Dests name tree, not embedded files or scripts.
                self.load_shallow(std::slice::from_ref(&names))?;
                if let Some(Object::Dictionary(d)) = self.resolve_loaded(&names) {
                    roots.extend(d.get(b"Dests").ok().cloned());
                }
            }
        }
        self.load_closure(roots)?;
        self.outline_loaded = true;
        Ok(())
    }

    // -------------------------------------------------------------------
    // Structure
    // -------------------------------------------------------------------

    fn read_structure(&mut self) -> Result<()> {
        let len = self.src.byte_len();
        if len < 8 {
            return Err(Error::InvalidInput(
                "source is too short to be a PDF".into(),
            ));
        }
        let mut missing = Missing::default();
        let head_len = len.min(1024) as usize;
        let head = missing.note(self.read(0, head_len))?;
        let tail_start = len.saturating_sub(TAIL);
        let tail = missing.note(self.read(tail_start, (len - tail_start) as usize))?;
        missing.finish()?;
        let (head, tail) = (head.unwrap_or_default(), tail.unwrap_or_default());
        if let Some(v) = head.strip_prefix(b"%PDF-").or_else(|| {
            head.windows(5)
                .position(|w| w == b"%PDF-")
                .map(|p| &head[p + 5..])
        }) {
            let version: String = v
                .iter()
                .take_while(|b| b.is_ascii_digit() || **b == b'.')
                .map(|&b| b as char)
                .collect();
            if !version.is_empty() {
                self.doc.inner.version = version;
            }
        }
        let start = parse::startxref(&tail).ok_or_else(|| {
            Error::InvalidInput("no startxref found at the end of the file".into())
        })?;
        let trailer = self.read_xref_chain(start)?;
        if trailer.get(b"Encrypt").is_ok() {
            return Err(Error::InvalidInput(
                "LazyDocument does not support encrypted PDFs".into(),
            ));
        }
        let mut offsets: Vec<u64> = self
            .xref
            .values()
            .filter_map(|e| match e {
                XrefEntry::InFile { offset, .. } => Some(*offset),
                _ => None,
            })
            .collect();
        offsets.push(start);
        offsets.push(len);
        offsets.sort_unstable();
        offsets.dedup();
        self.offsets = offsets;

        let mut t = Dictionary::new();
        for key in [&b"Root"[..], b"Info", b"ID"] {
            if let Ok(v) = trailer.get(key) {
                t.set(key, v.clone());
            }
        }
        t.set(
            "Size",
            Object::Integer(self.xref.keys().max().map_or(0, |m| *m as i64 + 1)),
        );
        self.doc.inner.trailer = t;
        self.doc.inner.max_id = self.xref.keys().copied().max().unwrap_or(0);

        let root = trailer
            .get(b"Root")
            .ok()
            .cloned()
            .ok_or_else(|| Error::InvalidInput("trailer has no /Root".into()))?;
        self.load_shallow(std::slice::from_ref(&root))?;
        let pages = match self.resolve_loaded(&root) {
            Some(Object::Dictionary(c)) => c.get(b"Pages").ok().cloned(),
            _ => None,
        }
        .ok_or_else(|| Error::InvalidInput("catalog has no /Pages".into()))?;
        let Object::Reference(pages_id) = pages else {
            return Err(Error::InvalidInput("/Pages is not a reference".into()));
        };
        self.load_page_tree(pages_id)
    }

    /// Follow `startxref` and `/Prev` / `/XRefStm`, newest entries first.
    /// Returns the newest trailer.
    fn read_xref_chain(&mut self, start: u64) -> Result<Dictionary> {
        let mut newest: Option<Dictionary> = None;
        let mut queue = VecDeque::from([start]);
        let mut seen = HashSet::new();
        while let Some(at) = queue.pop_front() {
            if !seen.insert(at) || seen.len() > MAX_XREF_SECTIONS {
                continue;
            }
            let (entries, trailer) = self.read_xref_section(at)?;
            for (num, entry) in entries {
                self.xref.entry(num).or_insert(entry);
            }
            // Hybrid files: the /XRefStm entries belong to this revision and
            // take precedence over the older /Prev sections.
            if let Some(x) = trailer.get(b"XRefStm").ok().and_then(|o| o.as_i64().ok()) {
                queue.push_front(x as u64);
            }
            if let Some(p) = trailer.get(b"Prev").ok().and_then(|o| o.as_i64().ok()) {
                queue.push_back(p as u64);
            }
            if newest.is_none() {
                newest = Some(trailer);
            }
        }
        newest.ok_or_else(|| Error::InvalidInput("no cross-reference section".into()))
    }

    fn read_xref_section(&mut self, at: u64) -> Result<(Vec<(u32, XrefEntry)>, Dictionary)> {
        let len = self.src.byte_len();
        if at >= len {
            return Err(Error::InvalidInput(format!(
                "xref offset {at} is past the end"
            )));
        }
        let mut window = 64 * 1024u64;
        loop {
            let n = window.min(len - at);
            let buf = self.read(at, n as usize).map_err(Error::from)?;
            let mut p = parse::Parser::new(&buf);
            p.skip_ws();
            let rest = &buf[p.pos..];
            let parsed = if rest.starts_with(b"xref") {
                parse::xref_table(rest).map(Some)
            } else {
                match parse::indirect_head(rest) {
                    Ok(h) => {
                        let Object::Dictionary(dict) = h.value else {
                            return Err(Error::InvalidInput("xref stream is not a stream".into()));
                        };
                        let Some(data_at) = h.stream_data else {
                            return Err(Error::InvalidInput("xref stream has no data".into()));
                        };
                        let length = dict
                            .get(b"Length")
                            .ok()
                            .and_then(|o| o.as_i64().ok())
                            .filter(|l| *l >= 0)
                            .ok_or_else(|| Error::InvalidInput("xref stream /Length".into()))?
                            as usize;
                        match rest.get(data_at..data_at + length) {
                            Some(data) => {
                                let stream = lopdf::Stream::new(dict.clone(), data.to_vec());
                                let plain = stream
                                    .decompressed_content_with_limit(
                                        crate::limits::MAX_DECODED_BYTES,
                                    )
                                    .unwrap_or(stream.content);
                                let entries = parse::xref_stream_entries(&dict, &plain)
                                    .ok_or_else(|| Error::InvalidInput("bad xref stream".into()))?;
                                Ok(Some((entries, dict)))
                            }
                            None => Err(Parse::Incomplete),
                        }
                    }
                    Err(e) => Err(e),
                }
            };
            match parsed {
                Ok(Some(v)) => return Ok(v),
                Ok(None) => unreachable!(),
                Err(Parse::Incomplete) if n < len - at && window < MAX_OBJECT_BYTES => {
                    window *= 4;
                }
                Err(_) => {
                    return Err(Error::InvalidInput(format!(
                        "unreadable cross-reference section at {at}"
                    )));
                }
            }
        }
    }

    /// Read the inner nodes of the page tree; leaves become placeholders
    /// when a node's `/Count` shows all its kids are pages.
    fn load_page_tree(&mut self, root: ObjectId) -> Result<()> {
        let mut queue = vec![root];
        let mut seen = HashSet::new();
        while !queue.is_empty() {
            let mut missing = Missing::default();
            let mut next = Vec::new();
            for id in std::mem::take(&mut queue) {
                if !seen.insert(id) {
                    continue;
                }
                let Some(obj) = missing.note(self.fetch(id))? else {
                    seen.remove(&id);
                    next.push(id);
                    continue;
                };
                let Object::Dictionary(node) = obj else {
                    continue;
                };
                let kids: Vec<ObjectId> = match node.get(b"Kids") {
                    Ok(Object::Array(a)) => {
                        a.iter().filter_map(|o| o.as_reference().ok()).collect()
                    }
                    Ok(Object::Reference(r)) => match missing.note(self.fetch(*r))? {
                        Some(Object::Array(a)) => {
                            self.doc.inner.objects.insert(*r, Object::Array(a.clone()));
                            a.iter().filter_map(|o| o.as_reference().ok()).collect()
                        }
                        Some(_) => Vec::new(),
                        None => {
                            seen.remove(&id);
                            next.push(id);
                            continue;
                        }
                    },
                    _ => Vec::new(),
                };
                let count = node.get(b"Count").ok().and_then(|o| o.as_i64().ok());
                let is_pages = node.get(b"Type").ok().and_then(|o| o.as_name().ok())
                    == Some(b"Pages")
                    || node.get(b"Kids").is_ok();
                self.doc.inner.objects.insert(id, Object::Dictionary(node));
                if !is_pages {
                    continue;
                }
                if count == Some(kids.len() as i64) {
                    for kid in kids {
                        if !self.doc.inner.objects.contains_key(&kid) {
                            self.insert_stub(kid, id);
                        }
                    }
                } else {
                    queue.extend(kids.into_iter().filter(|k| !seen.contains(k)));
                }
            }
            queue.extend(next);
            missing.finish()?;
        }
        Ok(())
    }

    fn insert_stub(&mut self, id: ObjectId, parent: ObjectId) {
        let mut d = Dictionary::new();
        d.set("Type", Object::Name(b"Page".to_vec()));
        d.set("Parent", Object::Reference(parent));
        self.doc.inner.objects.insert(id, Object::Dictionary(d));
        self.stubs.insert(id);
    }

    /// The object id of page `page` with its real dictionary loaded.
    fn page_dict(&mut self, page: u32) -> Result<ObjectId> {
        for _ in 0..64 {
            let id = *self
                .doc
                .inner
                .get_pages()
                .get(&page)
                .ok_or(Error::PageNotFound(page))?;
            if !self.stubs.contains(&id) {
                return Ok(id);
            }
            let parent = match self.doc.inner.objects.get(&id) {
                Some(Object::Dictionary(d)) => {
                    d.get(b"Parent").ok().and_then(|o| o.as_reference().ok())
                }
                _ => None,
            };
            let obj = self.fetch(id).map_err(Error::from)?;
            self.stubs.remove(&id);
            let is_pages = matches!(&obj, Object::Dictionary(d)
                if d.get(b"Type").ok().and_then(|o| o.as_name().ok()) == Some(b"Pages"));
            self.doc.inner.objects.insert(id, obj);
            if is_pages {
                // The /Count shortcut was wrong for this node: read it as a
                // subtree and look the page up again.
                if let Err(e) = self.load_page_tree(id) {
                    // Keep the placeholder so a retry starts over cleanly.
                    if let Some(p) = parent {
                        self.insert_stub(id, p);
                    }
                    return Err(e);
                }
            }
        }
        Err(Error::InvalidInput("page tree too deep".into()))
    }

    /// Values of `keys` inherited from the ancestors of `page_id`, for keys
    /// the page itself lacks.
    fn inherited_values(&self, page_id: ObjectId, keys: &[&[u8]]) -> Vec<Object> {
        let objects = &self.doc.inner.objects;
        let Some(Object::Dictionary(page)) = objects.get(&page_id) else {
            return Vec::new();
        };
        let mut wanted: Vec<&[u8]> = keys
            .iter()
            .copied()
            .filter(|k| page.get(k).is_err())
            .collect();
        let mut out = Vec::new();
        let mut parent = page.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
        let mut hops = 0;
        while let Some(pid) = parent {
            hops += 1;
            if hops > 64 || wanted.is_empty() {
                break;
            }
            let Some(Object::Dictionary(node)) = objects.get(&pid) else {
                break;
            };
            wanted.retain(|k| match node.get(k) {
                Ok(v) => {
                    out.push(v.clone());
                    false
                }
                Err(_) => true,
            });
            parent = node.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
        }
        out
    }

    // -------------------------------------------------------------------
    // Object graph
    // -------------------------------------------------------------------

    /// Load the objects `roots` reference, without following them further.
    fn load_shallow(&mut self, roots: &[Object]) -> Result<()> {
        let mut missing = Missing::default();
        for r in roots {
            if let Object::Reference(id) = r
                && !self.doc.inner.objects.contains_key(id)
                && let Some(obj) = missing.note(self.fetch(*id))?
            {
                self.doc.inner.objects.insert(*id, obj);
            }
        }
        missing.finish()
    }

    /// Load everything reachable from `roots`, except through `/Parent`
    /// and into other pages.
    fn load_closure(&mut self, roots: Vec<Object>) -> Result<()> {
        let mut frontier: Vec<ObjectId> = Vec::new();
        let mut seen = HashSet::new();
        for r in &roots {
            collect_refs(r, &mut frontier);
        }
        let mut loaded = 0usize;
        let mut missing = Missing::default();
        while !frontier.is_empty() {
            let mut next = Vec::new();
            for id in std::mem::take(&mut frontier) {
                if !seen.insert(id) {
                    continue;
                }
                if let Some(existing) = self.doc.inner.objects.get(&id) {
                    // Already loaded (or another page's placeholder): its own
                    // references may still be missing after an earlier retry.
                    if !self.stubs.contains(&id) && !is_page(existing) {
                        collect_refs(existing, &mut next);
                    }
                    continue;
                }
                if !self.xref.contains_key(&id.0) {
                    continue; // dangling reference
                }
                loaded += 1;
                if loaded > MAX_OBJECTS_PER_LOAD {
                    return Err(Error::InvalidInput("too many objects for one page".into()));
                }
                let Some(obj) = missing.note(self.fetch(id))? else {
                    continue;
                };
                if !is_page(&obj) {
                    collect_refs(&obj, &mut next);
                }
                self.doc.inner.objects.insert(id, obj);
            }
            frontier = next;
        }
        missing.finish()
    }

    /// Resolve `obj` through objects already loaded.
    fn resolve_loaded(&self, obj: &Object) -> Option<Object> {
        match obj {
            Object::Reference(id) => self.doc.inner.objects.get(id).cloned(),
            other => Some(other.clone()),
        }
    }

    fn read(&mut self, offset: u64, len: usize) -> FResult<Vec<u8>> {
        let buf = self.src.read_range(offset, len)?;
        self.bytes_read += buf.len() as u64;
        self.reads += 1;
        Ok(buf)
    }

    /// Parse object `id` from the file (not from the loaded document).
    fn fetch(&mut self, id: ObjectId) -> FResult<Object> {
        self.fetch_depth(id, 0)
    }

    fn fetch_depth(&mut self, id: ObjectId, depth: usize) -> FResult<Object> {
        if depth > 8 {
            return Err(invalid("object references nest too deeply"));
        }
        match self.xref.get(&id.0).copied() {
            Some(XrefEntry::InFile { offset, .. }) => self.fetch_in_file(id, offset, depth),
            Some(XrefEntry::InStream { stream, index }) => {
                let objects = self.object_stream(stream, depth)?;
                objects
                    .get(&(id.0, 0))
                    .or_else(|| objects.values().nth(index as usize))
                    .cloned()
                    .ok_or_else(|| invalid(format!("object {} missing from its stream", id.0)))
            }
            Some(XrefEntry::Free) | None => Ok(Object::Null),
        }
    }

    fn object_stream(
        &mut self,
        num: u32,
        depth: usize,
    ) -> FResult<Arc<BTreeMap<ObjectId, Object>>> {
        if let Some(s) = self.obj_streams.get(&num) {
            return Ok(s.clone());
        }
        let Object::Stream(stream) = self.fetch_depth((num, 0), depth + 1)? else {
            return Err(invalid(format!("object stream {num} is not a stream")));
        };
        let parsed = lopdf::ObjectStream::new_with_limit(&stream, Some(MAX_OBJECT_BYTES as usize))
            .map_err(|e| Fetch::Fail(Error::Pdf(e)))?;
        let objects = Arc::new(parsed.objects);
        self.obj_streams.insert(num, objects.clone());
        Ok(objects)
    }

    fn fetch_in_file(&mut self, id: ObjectId, offset: u64, depth: usize) -> FResult<Object> {
        let len = self.src.byte_len();
        if offset >= len {
            return Err(invalid(format!("object {} offset is past the end", id.0)));
        }
        // Read up to the next known object; grow if that was too little.
        let i = self.offsets.partition_point(|&o| o <= offset);
        let next = self.offsets.get(i).copied().unwrap_or(len);
        let mut n = (next - offset)
            .clamp(64, MAX_OBJECT_BYTES)
            .min(len - offset);
        loop {
            let buf = self.read(offset, n as usize)?;
            match parse::indirect_head(&buf) {
                Ok(head) if head.id.0 != id.0 => {
                    return Err(invalid(format!(
                        "xref offset of object {} points at object {}",
                        id.0, head.id.0
                    )));
                }
                Ok(head) => {
                    let Some(data_at) = head.stream_data else {
                        return Ok(head.value);
                    };
                    let Object::Dictionary(dict) = head.value else {
                        unreachable!("stream_data is only set for dictionaries");
                    };
                    let length = match dict.get(b"Length") {
                        Ok(Object::Integer(l)) => Some(*l),
                        Ok(Object::Reference(r)) => match self.fetch_depth(*r, depth + 1)? {
                            Object::Integer(l) => Some(l),
                            _ => None,
                        },
                        _ => None,
                    }
                    .filter(|l| *l >= 0)
                    .map(|l| l as u64);
                    let end = match length {
                        Some(l) => data_at as u64 + l,
                        // No usable /Length: scan for `endstream`.
                        None => match find(&buf[data_at..], b"endstream") {
                            Some(p) => (data_at + p) as u64,
                            None => match grow_window(n, len - offset) {
                                Some(larger) => {
                                    n = larger;
                                    continue;
                                }
                                None => buf.len() as u64,
                            },
                        },
                    };
                    if end > MAX_OBJECT_BYTES {
                        return Err(invalid(format!("object {} is too large", id.0)));
                    }
                    if end as usize > buf.len() {
                        if offset + end > len {
                            return Err(invalid(format!("object {} runs past the end", id.0)));
                        }
                        n = end;
                        continue;
                    }
                    let data = buf[data_at..end as usize].to_vec();
                    let mut stream = lopdf::Stream::new(dict, data);
                    stream.allows_compression = false;
                    return Ok(Object::Stream(stream));
                }
                Err(e) => match grow_window(n, len - offset) {
                    Some(larger) if e == Parse::Incomplete => n = larger,
                    _ => {
                        return Err(invalid(format!(
                            "object {} at {offset} is unreadable",
                            id.0
                        )));
                    }
                },
            }
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn is_page(obj: &Object) -> bool {
    matches!(obj, Object::Dictionary(d)
        if d.get(b"Type").ok().and_then(|o| o.as_name().ok()) == Some(b"Page"))
}

/// References inside `obj`, skipping `/Parent` back-links.
fn collect_refs(obj: &Object, out: &mut Vec<ObjectId>) {
    match obj {
        Object::Reference(id) => out.push(*id),
        Object::Array(a) => a.iter().for_each(|o| collect_refs(o, out)),
        Object::Dictionary(d) => {
            for (k, v) in d.iter() {
                if k != b"Parent" {
                    collect_refs(v, out);
                }
            }
        }
        Object::Stream(s) => {
            for (k, v) in s.dict.iter() {
                if k != b"Parent" {
                    collect_refs(v, out);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_window_stops_at_the_object_limit() {
        let remaining = 2 * MAX_OBJECT_BYTES;
        let mut n = 64;
        let mut steps = 0;
        while let Some(next) = grow_window(n, remaining) {
            assert!(next > n);
            n = next;
            steps += 1;
            assert!(steps < 64, "read window never stops growing");
        }
        assert_eq!(n, MAX_OBJECT_BYTES);
    }

    #[test]
    fn merged_ranges_match_the_lean_model() {
        for case in crate::formal_cases("ranges.txt") {
            // count, then count pairs of input, then the expected pairs.
            let count = case[0] as usize;
            let pairs = |v: &[i64]| -> Vec<Range<u64>> {
                v.chunks(2).map(|c| c[0] as u64..c[1] as u64).collect()
            };
            let input = pairs(&case[1..1 + 2 * count]);
            assert_eq!(
                merge_ranges(input),
                pairs(&case[1 + 2 * count..]),
                "{case:?}"
            );
        }
    }
}
