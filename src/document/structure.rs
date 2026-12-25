//! Object-level PDF structure editing: raw `lopdf` access, save options
//! (pruning, compression, object streams), incremental updates, and
//! annotation listing, removal and flattening.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, LoadOptions, Object, ObjectId, Stream};

use super::dest::{deref, deref_dict};
use super::helpers::{append_to_contents, lopdf_string_to_rust, realize_page_inherited_attrs};
use super::types::Document;
use crate::error::{Error, Result};
use crate::extract::{PageGeometry, page_geometry, transform_page_point};

/// Most annotations read from one page.
const MAX_ANNOTS_PER_PAGE: usize = 100_000;

/// How [`Document::save_with_options`] and friends write the file.
///
/// The default writes the document the way [`Document::save`] does: every
/// object the document holds, uncompressed streams left as they are, and a
/// classic cross-reference table. [`SaveOptions::compact`] turns every size
/// optimization on.
///
/// ```
/// # fn main() -> harumi::Result<()> {
/// let mut doc = harumi::Document::new((595.0, 842.0))?;
/// let bytes = doc.save_to_bytes_with_options(harumi::SaveOptions::compact())?;
/// assert!(bytes.starts_with(b"%PDF-1.5"));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SaveOptions {
    /// Drop objects that nothing reachable from the trailer refers to, such
    /// as the pages and resources left behind by
    /// [`remove_page`](Document::remove_page) or the old catalog of a
    /// document merged with [`merge_from`](Document::merge_from).
    pub prune_unused_objects: bool,
    /// Flate-compress streams that are stored without a filter.
    pub compress_streams: bool,
    /// Pack non-stream objects into object streams and write a
    /// cross-reference stream (PDF 1.5). Skipped for encrypted output, which
    /// is written with a cross-reference stream only.
    pub object_streams: bool,
}

impl SaveOptions {
    /// The same output as [`Document::save`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Every size optimization: prune unused objects, compress streams and
    /// use object streams.
    pub fn compact() -> Self {
        Self {
            prune_unused_objects: true,
            compress_streams: true,
            object_streams: true,
        }
    }

    /// Sets [`prune_unused_objects`](Self::prune_unused_objects).
    pub fn with_prune_unused_objects(mut self, value: bool) -> Self {
        self.prune_unused_objects = value;
        self
    }

    /// Sets [`compress_streams`](Self::compress_streams).
    pub fn with_compress_streams(mut self, value: bool) -> Self {
        self.compress_streams = value;
        self
    }

    /// Sets [`object_streams`](Self::object_streams).
    pub fn with_object_streams(mut self, value: bool) -> Self {
        self.object_streams = value;
        self
    }
}

/// An annotation, as returned by [`Document::annotations`].
///
/// `rect` is page-local `[x, y, width, height]` in PDF points with a
/// bottom-left origin, after CropBox, `/UserUnit` and `/Rotate` are applied,
/// the same space as [`Link`](crate::Link) and text extraction.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Annotation {
    /// Position in the page's `/Annots` array (0-based).
    pub index: usize,
    /// `/Subtype` name, e.g. `"Link"`, `"Widget"`, `"Highlight"`, `"Text"`.
    pub subtype: String,
    /// Annotation area as page-local `[x, y, width, height]`.
    pub rect: [f32; 4],
    /// `/Contents` text, when present.
    pub contents: Option<String>,
    /// `/NM` unique name, when present.
    pub name: Option<String>,
    /// Fully qualified form field name of a widget (`/T` joined with `.`
    /// along `/Parent`), when the annotation is a form widget.
    pub field_name: Option<String>,
    /// `/F` annotation flags (bit 2 = Hidden, bit 3 = Print, bit 6 = NoView).
    pub flags: u32,
    /// Whether a normal appearance stream (`/AP /N`) is available, so that
    /// [`flatten_annotations`](Document::flatten_annotations) can draw it.
    pub has_appearance: bool,
    /// Indirect object number and generation of the annotation dictionary,
    /// for use with [`Document::as_lopdf`]. `None` for a direct dictionary.
    pub object_id: Option<(u32, u16)>,
}

/// Result of [`Document::flatten_annotations`] and [`Document::flatten_form`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct FlattenReport {
    /// Annotations whose appearance was drawn into the page content and
    /// that were then removed.
    pub flattened: usize,
    /// Hidden or `NoView` annotations that were removed without drawing.
    pub removed_hidden: usize,
    /// Annotations kept because they have no usable normal appearance
    /// (e.g. a form field relying on `/NeedAppearances`).
    pub skipped_no_appearance: usize,
}

/// Annotation flag bits (PDF 32000-1 Table 165).
const FLAG_HIDDEN: u32 = 1 << 1;
const FLAG_NO_VIEW: u32 = 1 << 5;

impl Document {
    /// Borrows the underlying [`lopdf::Document`] for object-level reads:
    /// any object, the trailer, the cross-reference type, the catalog.
    ///
    /// Edits queued on this `Document` (text, drawings, bookmarks) are not
    /// in it until [`save`](Document::save) or
    /// [`into_lopdf`](Document::into_lopdf).
    ///
    /// harumi re-exports the `lopdf` version it is built on as
    /// [`harumi::lopdf`](crate::lopdf); use that path so the types match.
    ///
    /// ```
    /// # fn main() -> harumi::Result<()> {
    /// let doc = harumi::Document::new((595.0, 842.0))?;
    /// let catalog = doc.as_lopdf().catalog()?;
    /// assert!(catalog.has(b"Pages"));
    /// # Ok(())
    /// # }
    /// ```
    pub fn as_lopdf(&self) -> &lopdf::Document {
        &self.inner
    }

    /// Mutably borrows the underlying [`lopdf::Document`] to add, change or
    /// delete any object, including the page tree, catalog and trailer.
    ///
    /// harumi's own edits queued for a page keep pointing at that page's
    /// object, so they still apply at save time as long as the page object
    /// stays in the document.
    ///
    /// ```
    /// use harumi::lopdf::Object;
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = harumi::Document::new((595.0, 842.0))?;
    /// let raw = doc.as_lopdf_mut();
    /// raw.catalog_mut()?.set("PageLayout", Object::Name(b"TwoColumnLeft".to_vec()));
    /// let bytes = doc.save_to_bytes()?;
    /// let reloaded = harumi::Document::from_bytes(&bytes)?;
    /// assert!(reloaded.as_lopdf().catalog()?.has(b"PageLayout"));
    /// # Ok(())
    /// # }
    /// ```
    pub fn as_lopdf_mut(&mut self) -> &mut lopdf::Document {
        // The page tree may change behind harumi's back.
        self.page_id_cache = None;
        &mut self.inner
    }

    /// Wraps an existing [`lopdf::Document`], e.g. one built or repaired with
    /// lopdf directly.
    pub fn from_lopdf(document: lopdf::Document) -> Self {
        Self::from_inner(document)
    }

    /// Applies every queued edit (fonts, text, drawings, bookmarks and
    /// pending encryption, as [`save`](Document::save) does) and returns the
    /// underlying [`lopdf::Document`].
    ///
    /// # Errors
    /// Propagates font subsetting or PDF mutation errors.
    pub fn into_lopdf(mut self) -> Result<lopdf::Document> {
        self.finalize()?;
        self.apply_pending_encryption()?;
        Ok(self.inner)
    }

    /// Like [`save`](Document::save), with size optimizations from
    /// [`SaveOptions`].
    ///
    /// # Errors
    /// Propagates font subsetting, PDF mutation, or I/O errors.
    pub fn save_with_options(
        &mut self,
        path: impl AsRef<std::path::Path>,
        options: SaveOptions,
    ) -> Result<()> {
        let bytes = self.save_to_bytes_with_options(options)?;
        std::fs::write(path, bytes)?;
        Ok(())
    }

    /// Like [`save_to_bytes`](Document::save_to_bytes), with size
    /// optimizations from [`SaveOptions`].
    ///
    /// # Errors
    /// Propagates font subsetting or PDF mutation errors.
    pub fn save_to_bytes_with_options(&mut self, options: SaveOptions) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        self.save_to_writer_with_options(&mut buf, options)?;
        Ok(buf)
    }

    /// Like [`save_to_writer`](Document::save_to_writer), with size
    /// optimizations from [`SaveOptions`].
    ///
    /// # Errors
    /// Propagates font subsetting, PDF mutation, or I/O errors.
    pub fn save_to_writer_with_options(
        &mut self,
        writer: &mut impl std::io::Write,
        options: SaveOptions,
    ) -> Result<()> {
        self.finalize()?;
        if options.prune_unused_objects {
            prune_unreachable(&mut self.inner);
        }
        if options.compress_streams {
            compress_streams(&mut self.inner);
        }
        self.apply_pending_encryption()?;
        if options.object_streams {
            let opts = lopdf::SaveOptions::builder()
                .use_object_streams(true)
                .use_xref_streams(true)
                .build();
            self.inner.save_with_options(writer, opts)?;
        } else {
            self.inner.save_to(writer)?;
        }
        Ok(())
    }

    /// Writes the document as an incremental update of `original`, the bytes
    /// it was loaded from: `original` is kept byte for byte and only the
    /// objects that changed or were added are appended, followed by a new
    /// cross-reference section whose `/Prev` points at the old one
    /// (PDF 32000-1 §7.5.6).
    ///
    /// Existing digital signatures stay valid because the bytes they cover
    /// are untouched, and saving a small edit to a large file is fast and
    /// small. Encrypted originals are re-encrypted with their own key.
    ///
    /// ```
    /// # fn main() -> harumi::Result<()> {
    /// let original = harumi::Document::new((595.0, 842.0))?.save_to_bytes()?;
    /// let mut doc = harumi::Document::from_bytes(&original)?;
    /// doc.page(1)?.add_sticky_note([72.0, 700.0], "Reviewed")?;
    /// let updated = doc.save_incremental(&original)?;
    /// assert!(updated.starts_with(&original));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if encryption settings were changed
    /// with [`set_encryption`](Document::set_encryption) (a new key needs a
    /// full rewrite) or if `original` is encrypted with a non-empty user
    /// password (use
    /// [`save_incremental_with_password`](Document::save_incremental_with_password)),
    /// and propagates parse, font subsetting or PDF mutation errors.
    pub fn save_incremental(&mut self, original: &[u8]) -> Result<Vec<u8>> {
        self.save_incremental_impl(original, None)
    }

    /// [`save_incremental`](Document::save_incremental) for an original that
    /// needs `password` to open.
    ///
    /// # Errors
    /// As for [`save_incremental`](Document::save_incremental).
    pub fn save_incremental_with_password(
        &mut self,
        original: &[u8],
        password: &str,
    ) -> Result<Vec<u8>> {
        self.save_incremental_impl(original, Some(password))
    }

    fn save_incremental_impl(
        &mut self,
        original: &[u8],
        password: Option<&str>,
    ) -> Result<Vec<u8>> {
        if self.pending_encryption.is_some() {
            return Err(Error::InvalidInput(
                "save_incremental() cannot change encryption; use save() for a full rewrite".into(),
            ));
        }
        if self.redacted {
            return Err(Error::InvalidInput(
                "save_incremental() keeps the original bytes, including redacted content; use save()"
                    .into(),
            ));
        }
        self.finalize()?;
        let options = match password {
            Some(pw) => LoadOptions::with_password(pw),
            None => LoadOptions::default(),
        };
        let prev = lopdf::Document::load_from_with_options(original, options)
            .map_err(super::helpers::map_lopdf_password_err)?;
        if prev.is_encrypted() {
            return Err(Error::InvalidInput(
                "original is encrypted; use save_incremental_with_password()".into(),
            ));
        }
        let changed = changed_objects(&prev, &self.inner);
        let mut trailer_changes = Vec::new();
        for key in [b"Root".as_slice(), b"Info"] {
            let now = self.inner.trailer.get(key).ok();
            if now.is_some() && now != prev.trailer.get(key).ok() {
                trailer_changes.push((key.to_vec(), now.cloned().unwrap_or(Object::Null)));
            }
        }
        if changed.is_empty() && trailer_changes.is_empty() {
            return Ok(original.to_vec());
        }
        let max_id = self.inner.max_id.max(prev.max_id);
        let mut inc = lopdf::IncrementalDocument::create_from(original.to_vec(), prev);
        for id in changed {
            if let Some(obj) = self.inner.objects.get(&id) {
                inc.new_document.objects.insert(id, obj.clone());
            }
        }
        for (key, value) in trailer_changes {
            inc.new_document.trailer.set(key, value);
        }
        inc.new_document.max_id = max_id;
        let mut out = Vec::with_capacity(original.len() + 4096);
        inc.save_to(&mut out)?;
        Ok(out)
    }

    /// Lists the annotations of a page (1-based), in `/Annots` order.
    ///
    /// ```
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = harumi::Document::new((595.0, 842.0))?;
    /// doc.page(1)?.add_sticky_note([72.0, 700.0], "Check this")?;
    /// let annots = doc.annotations(1)?;
    /// assert_eq!(annots[0].subtype, "Text");
    /// assert_eq!(annots[0].contents.as_deref(), Some("Check this"));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    pub fn annotations(&self, page: u32) -> Result<Vec<Annotation>> {
        let page_id = self.page_object_id(page)?;
        Ok(read_annotations(&self.inner, page_id))
    }

    /// Removes the annotations of a page (1-based) for which `predicate`
    /// returns `true`, and returns how many were removed.
    ///
    /// A removed annotation's `/Popup` goes with it, and a removed form
    /// widget is also taken out of the `/AcroForm` field tree (a field left
    /// with no widgets is removed too).
    ///
    /// ```
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = harumi::Document::new((595.0, 842.0))?;
    /// doc.page(1)?.add_sticky_note([72.0, 700.0], "draft")?;
    /// doc.page(1)?.add_link_url([72.0, 650.0, 80.0, 12.0], "https://example.com")?;
    /// let removed = doc.remove_annotations(1, |a| a.subtype == "Text")?;
    /// assert_eq!(removed, 1);
    /// assert_eq!(doc.annotations(1)?.len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    pub fn remove_annotations<F>(&mut self, page: u32, mut predicate: F) -> Result<usize>
    where
        F: FnMut(&Annotation) -> bool,
    {
        let page_id = self.page_object_id(page)?;
        let annots = read_annotations(&self.inner, page_id);
        let remove: HashSet<usize> = annots
            .iter()
            .filter(|a| predicate(a))
            .map(|a| a.index)
            .collect();
        if remove.is_empty() {
            return Ok(0);
        }
        Ok(remove_annotation_indices(&mut self.inner, page_id, &remove))
    }

    /// Draws the normal appearance of every visible annotation on `page`
    /// (1-based) into the page content and removes the annotation, so the
    /// page looks the same but is no longer interactive. `None` flattens
    /// every page.
    ///
    /// Hidden and `NoView` annotations are removed without drawing.
    /// Annotations without a normal appearance stream (common for form
    /// fields that rely on `/NeedAppearances`) are kept and counted in
    /// [`FlattenReport::skipped_no_appearance`]. When no form widget is
    /// left, `/AcroForm` is removed from the catalog.
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    pub fn flatten_annotations(&mut self, page: Option<u32>) -> Result<FlattenReport> {
        self.flatten_impl(page, false)
    }

    /// Like [`flatten_annotations`](Document::flatten_annotations) for form
    /// widgets only, on every page: field values become static page content
    /// and the form is removed when no widget is left. Other annotations are
    /// kept.
    ///
    /// # Errors
    /// Propagates PDF mutation errors.
    pub fn flatten_form(&mut self) -> Result<FlattenReport> {
        self.flatten_impl(None, true)
    }

    fn flatten_impl(&mut self, page: Option<u32>, widgets_only: bool) -> Result<FlattenReport> {
        self.ensure_not_finalized_structure()?;
        let page_ids: Vec<ObjectId> = match page {
            Some(n) => vec![self.page_object_id(n)?],
            None => self.inner.get_pages().into_values().collect(),
        };
        let mut report = FlattenReport::default();
        let mut name_counter = 0usize;
        let mut font_cache = HashMap::new();
        for page_id in page_ids {
            flatten_page(
                &mut self.inner,
                page_id,
                widgets_only,
                &mut report,
                &mut name_counter,
                &mut font_cache,
            )?;
        }
        drop_empty_acroform(&mut self.inner);
        Ok(report)
    }

    fn ensure_not_finalized_structure(&self) -> Result<()> {
        if self.finalized {
            return Err(Error::InvalidInput(
                "annotation editing after save() is not supported; create a new Document".into(),
            ));
        }
        Ok(())
    }

    fn page_object_id(&self, page: u32) -> Result<ObjectId> {
        self.inner
            .get_pages()
            .get(&page)
            .copied()
            .ok_or(Error::PageNotFound(page))
    }
}

/// Removes every object that is not reachable from the trailer.
///
/// [`lopdf::Document::compress`], with the streams compressed on rayon's
/// threads when there is enough to share out. Each stream is compressed on its
/// own, so the bytes are the same.
fn compress_streams(doc: &mut lopdf::Document) {
    use rayon::prelude::*;
    /// Waking other threads only pays off for this many bytes outside the
    /// largest stream.
    const PARALLEL_BYTES: usize = 64 * 1024;
    let streams: Vec<&mut lopdf::Stream> = doc
        .objects
        .values_mut()
        .filter_map(|object| match object {
            lopdf::Object::Stream(stream)
                if stream.allows_compression && !stream.dict.has(b"Filter") =>
            {
                Some(stream)
            }
            _ => None,
        })
        .collect();
    let total: usize = streams.iter().map(|s| s.content.len()).sum();
    let largest = streams.iter().map(|s| s.content.len()).max().unwrap_or(0);
    // As in lopdf, a stream that fails to compress is left as it is.
    let compress = |stream: &mut lopdf::Stream| {
        let _ = stream.compress();
    };
    if total - largest >= PARALLEL_BYTES {
        streams.into_par_iter().for_each(compress);
    } else {
        streams.into_iter().for_each(compress);
    }
}

/// `lopdf::Document::prune_objects` scans a `Vec` for each reference, which
/// is quadratic in the object count; this uses a hash set.
pub(super) fn prune_unreachable(doc: &mut lopdf::Document) -> usize {
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut stack: Vec<ObjectId> = Vec::new();
    fn collect(obj: &Object, seen: &mut HashSet<ObjectId>, stack: &mut Vec<ObjectId>) {
        match obj {
            Object::Reference(id) => {
                if seen.insert(*id) {
                    stack.push(*id);
                }
            }
            Object::Array(a) => a.iter().for_each(|o| collect(o, seen, stack)),
            Object::Dictionary(d) => d.iter().for_each(|(_, o)| collect(o, seen, stack)),
            Object::Stream(s) => s.dict.iter().for_each(|(_, o)| collect(o, seen, stack)),
            _ => {}
        }
    }
    for (_, v) in doc.trailer.iter() {
        collect(v, &mut seen, &mut stack);
    }
    while let Some(id) = stack.pop() {
        if let Some(obj) = doc.objects.get(&id) {
            collect(obj, &mut seen, &mut stack);
        }
    }
    let before = doc.objects.len();
    doc.objects.retain(|id, _| seen.contains(id));
    before - doc.objects.len()
}

/// Ids of objects in `now` that are new or differ from `prev`.
fn changed_objects(prev: &lopdf::Document, now: &lopdf::Document) -> Vec<ObjectId> {
    now.objects
        .iter()
        .filter(|(_, obj)| !is_regenerated(obj))
        .filter(|(id, obj)| prev.objects.get(id) != Some(obj))
        .map(|(id, _)| *id)
        .collect()
}

fn is_regenerated(obj: &Object) -> bool {
    matches!(obj.type_name(), Ok(n) if n == b"ObjStm" || n == b"XRef")
}

pub(super) fn read_annotations(doc: &lopdf::Document, page_id: ObjectId) -> Vec<Annotation> {
    let Some(annots) = page_annots(doc, page_id) else {
        return Vec::new();
    };
    let geometry = page_geometry(doc, page_id);
    let mut out = Vec::new();
    for (index, entry) in annots.iter().enumerate().take(MAX_ANNOTS_PER_PAGE) {
        let Some(dict) = deref_dict(doc, entry) else {
            continue;
        };
        let subtype = match dict.get(b"Subtype").ok().and_then(|o| deref(doc, o)) {
            Some(Object::Name(n)) => String::from_utf8_lossy(n).into_owned(),
            _ => String::new(),
        };
        let rect = numbers(doc, dict.get(b"Rect").ok())
            .filter(|v| v.len() >= 4)
            .map(|r| page_rect(geometry, &r[..4]))
            .unwrap_or([0.0; 4]);
        let text = |key: &[u8]| {
            dict.get(key)
                .ok()
                .and_then(|o| deref(doc, o))
                .and_then(lopdf_string_to_rust)
        };
        let flags = match dict.get(b"F").ok().and_then(|o| deref(doc, o)) {
            Some(Object::Integer(i)) => *i as u32,
            _ => 0,
        };
        let field_name = if subtype == "Widget" {
            widget_field_name(doc, dict)
        } else {
            None
        };
        out.push(Annotation {
            index,
            has_appearance: normal_appearance(doc, dict).is_some(),
            subtype,
            rect,
            contents: text(b"Contents"),
            name: text(b"NM"),
            field_name,
            flags,
            object_id: entry.as_reference().ok(),
        });
    }
    out
}

/// The page's `/Annots` array, resolved.
pub(crate) fn page_annots(doc: &lopdf::Document, page_id: ObjectId) -> Option<Vec<Object>> {
    let page = doc.get_object(page_id).ok()?.as_dict().ok()?;
    match deref(doc, page.get(b"Annots").ok()?)? {
        Object::Array(a) => Some(a.clone()),
        _ => None,
    }
}

fn set_page_annots(doc: &mut lopdf::Document, page_id: ObjectId, annots: Vec<Object>) {
    let indirect = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Annots").ok())
        .and_then(|o| o.as_reference().ok());
    if let Some(id) = indirect
        && let Ok(obj) = doc.get_object_mut(id)
        && matches!(obj, Object::Array(_))
    {
        if annots.is_empty() {
            if let Ok(page) = doc.get_object_mut(page_id).and_then(|o| o.as_dict_mut()) {
                page.remove(b"Annots");
            }
        } else {
            *obj = Object::Array(annots);
        }
        return;
    }
    if let Ok(page) = doc.get_object_mut(page_id).and_then(|o| o.as_dict_mut()) {
        if annots.is_empty() {
            page.remove(b"Annots");
        } else {
            page.set("Annots", Object::Array(annots));
        }
    }
}

/// Removes the `/Annots` entries at `indices` (plus their popups and form
/// field entries) and returns how many annotations were removed.
pub(super) fn remove_annotation_indices(
    doc: &mut lopdf::Document,
    page_id: ObjectId,
    indices: &HashSet<usize>,
) -> usize {
    let Some(annots) = page_annots(doc, page_id) else {
        return 0;
    };
    let mut removed_ids: HashSet<ObjectId> = HashSet::new();
    let mut removed = 0usize;
    for (i, entry) in annots.iter().enumerate() {
        if !indices.contains(&i) {
            continue;
        }
        removed += 1;
        if let Ok(id) = entry.as_reference() {
            removed_ids.insert(id);
        }
        if let Some(dict) = deref_dict(doc, entry)
            && let Ok(Object::Reference(popup)) = dict.get(b"Popup")
        {
            removed_ids.insert(*popup);
        }
    }
    let kept: Vec<Object> = annots
        .into_iter()
        .enumerate()
        .filter(|(i, entry)| {
            if indices.contains(i) {
                return false;
            }
            // Drop popups whose parent annotation goes, and popups removed
            // through their parent's `/Popup` link.
            if let Ok(id) = entry.as_reference()
                && removed_ids.contains(&id)
            {
                return false;
            }
            !deref_dict(doc, entry).is_some_and(|d| {
                matches!(d.get(b"Parent"), Ok(Object::Reference(p)) if removed_ids.contains(p))
                    && matches!(d.get(b"Subtype"), Ok(Object::Name(n)) if n == b"Popup")
            })
        })
        .map(|(_, o)| o)
        .collect();
    set_page_annots(doc, page_id, kept);
    remove_from_field_tree(doc, &removed_ids);
    removed
}

/// Takes `removed` widgets out of the AcroForm field tree. Non-terminal
/// fields whose `/Kids` become empty are removed as well.
fn remove_from_field_tree(doc: &mut lopdf::Document, removed: &HashSet<ObjectId>) {
    if removed.is_empty() {
        return;
    }
    let Some(acroform_id) = super::helpers::acroform_id(doc) else {
        return;
    };
    let Some(fields_holder) = array_holder(doc, acroform_id, b"Fields") else {
        return;
    };
    let mut visited = HashSet::new();
    prune_kids(doc, fields_holder, removed, &mut visited);
}

/// Where an array lives: directly under `key` of `owner`, or in its own
/// indirect object.
#[derive(Clone, Copy)]
enum ArrayHolder {
    Direct(ObjectId, &'static [u8]),
    Indirect(ObjectId),
}

fn array_holder(doc: &lopdf::Document, owner: ObjectId, key: &'static [u8]) -> Option<ArrayHolder> {
    let dict = doc.get_object(owner).ok()?.as_dict().ok()?;
    match dict.get(key).ok()? {
        Object::Array(_) => Some(ArrayHolder::Direct(owner, key)),
        Object::Reference(id) if matches!(doc.get_object(*id), Ok(Object::Array(_))) => {
            Some(ArrayHolder::Indirect(*id))
        }
        _ => None,
    }
}

fn holder_array_mut(doc: &mut lopdf::Document, holder: ArrayHolder) -> Option<&mut Vec<Object>> {
    match holder {
        ArrayHolder::Direct(owner, key) => doc
            .get_object_mut(owner)
            .ok()?
            .as_dict_mut()
            .ok()?
            .get_mut(key)
            .ok()?
            .as_array_mut()
            .ok(),
        ArrayHolder::Indirect(id) => doc.get_object_mut(id).ok()?.as_array_mut().ok(),
    }
}

/// Removes `removed` refs from the array at `holder`, recursing into kids.
/// Returns whether the array ended up empty.
fn prune_kids(
    doc: &mut lopdf::Document,
    holder: ArrayHolder,
    removed: &HashSet<ObjectId>,
    visited: &mut HashSet<ObjectId>,
) -> bool {
    let Some(arr) = holder_array_mut(doc, holder) else {
        return false;
    };
    arr.retain(|o| !matches!(o, Object::Reference(id) if removed.contains(id)));
    let children: Vec<ObjectId> = arr.iter().filter_map(|o| o.as_reference().ok()).collect();
    let mut emptied: HashSet<ObjectId> = HashSet::new();
    for child in children {
        if !visited.insert(child) {
            continue;
        }
        if let Some(kids) = array_holder(doc, child, b"Kids")
            && prune_kids(doc, kids, removed, visited)
        {
            emptied.insert(child);
        }
    }
    let Some(arr) = holder_array_mut(doc, holder) else {
        return false;
    };
    if !emptied.is_empty() {
        arr.retain(|o| !matches!(o, Object::Reference(id) if emptied.contains(id)));
    }
    arr.is_empty()
}

/// Removes `/AcroForm` when its field tree has no fields left.
fn drop_empty_acroform(doc: &mut lopdf::Document) {
    let Some(acroform_id) = super::helpers::acroform_id(doc) else {
        return;
    };
    let empty = match array_holder(doc, acroform_id, b"Fields") {
        Some(ArrayHolder::Direct(owner, key)) => doc
            .get_object(owner)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .and_then(|d| d.get(key).ok())
            .and_then(|o| o.as_array().ok())
            .is_some_and(|a| a.is_empty()),
        Some(ArrayHolder::Indirect(id)) => doc
            .get_object(id)
            .ok()
            .and_then(|o| o.as_array().ok())
            .is_some_and(|a| a.is_empty()),
        None => true,
    };
    if empty && let Ok(catalog) = doc.catalog_mut() {
        catalog.remove(b"AcroForm");
    }
}

fn widget_field_name(doc: &lopdf::Document, dict: &Dictionary) -> Option<String> {
    let mut parts = Vec::new();
    let mut current = Some(dict);
    for _ in 0..64 {
        let Some(d) = current else { break };
        if let Some(t) = d
            .get(b"T")
            .ok()
            .and_then(|o| deref(doc, o))
            .and_then(lopdf_string_to_rust)
        {
            parts.push(t);
        }
        current = d.get(b"Parent").ok().and_then(|p| deref_dict(doc, p));
    }
    if parts.is_empty() {
        return None;
    }
    parts.reverse();
    Some(parts.join("."))
}

/// The normal appearance stream id, following `/AS` for state dictionaries.
pub(crate) fn normal_appearance(doc: &lopdf::Document, annot: &Dictionary) -> Option<ObjectId> {
    let ap = annot.get(b"AP").ok().and_then(|o| deref_dict(doc, o))?;
    let n = ap.get(b"N").ok()?;
    let id = n.as_reference().ok()?;
    match doc.get_object(id).ok()? {
        Object::Stream(_) => Some(id),
        Object::Dictionary(states) => {
            let state = match annot.get(b"AS").ok().and_then(|o| deref(doc, o)) {
                Some(Object::Name(n)) => n.clone(),
                _ if states.len() == 1 => states.iter().next()?.0.clone(),
                _ => return None,
            };
            let sid = states.get(&state).ok()?.as_reference().ok()?;
            matches!(doc.get_object(sid).ok()?, Object::Stream(_)).then_some(sid)
        }
        _ => None,
    }
}

fn flatten_page(
    doc: &mut lopdf::Document,
    page_id: ObjectId,
    widgets_only: bool,
    report: &mut FlattenReport,
    name_counter: &mut usize,
    font_cache: &mut HashMap<String, ObjectId>,
) -> Result<()> {
    let Some(annots) = page_annots(doc, page_id) else {
        return Ok(());
    };
    let mut draws: Vec<(ApSource, [f32; 6])> = Vec::new();
    let mut pending_streams: Vec<Stream> = Vec::new();
    let mut remove: HashSet<usize> = HashSet::new();
    for (index, entry) in annots.iter().enumerate() {
        let Some(dict) = deref_dict(doc, entry) else {
            continue;
        };
        let subtype = match dict.get(b"Subtype").ok().and_then(|o| deref(doc, o)) {
            Some(Object::Name(n)) => n.clone(),
            _ => Vec::new(),
        };
        if subtype == b"Popup" {
            // Removed together with its parent, kept otherwise.
            continue;
        }
        if widgets_only && subtype != b"Widget" {
            continue;
        }
        let flags = match dict.get(b"F").ok().and_then(|o| deref(doc, o)) {
            Some(Object::Integer(i)) => *i as u32,
            _ => 0,
        };
        if flags & (FLAG_HIDDEN | FLAG_NO_VIEW) != 0 {
            remove.insert(index);
            report.removed_hidden += 1;
            continue;
        }
        let existing = normal_appearance(doc, dict).filter(|_| !stale_widget(doc, dict));
        let ap_id = match existing {
            Some(id) => ApSource::Existing(id),
            None => match generated_appearance(doc, dict) {
                Some(stream) => doc_add_stream(&mut pending_streams, stream),
                None => {
                    report.skipped_no_appearance += 1;
                    continue;
                }
            },
        };
        let Some(rect) = numbers(doc, dict.get(b"Rect").ok()).filter(|v| v.len() >= 4) else {
            report.skipped_no_appearance += 1;
            continue;
        };
        let placement = match ap_id {
            ApSource::Existing(id) => match doc.get_object(id) {
                Ok(Object::Stream(s)) => appearance_placement(doc, &s.dict, &rect[..4]),
                _ => None,
            },
            ApSource::Generated(i) => {
                appearance_placement(doc, &pending_streams[i].dict, &rect[..4])
            }
        };
        let Some(matrix) = placement else {
            // Degenerate appearance box: nothing visible to draw.
            remove.insert(index);
            report.flattened += 1;
            continue;
        };
        draws.push((ap_id, matrix));
        remove.insert(index);
        report.flattened += 1;
    }
    if remove.is_empty() {
        return Ok(());
    }
    if !draws.is_empty() {
        realize_page_inherited_attrs(doc, page_id)?;
        let mut content = String::new();
        let mut names: Vec<(Vec<u8>, ObjectId)> = Vec::new();
        let mut generated: Vec<Option<Stream>> = pending_streams.into_iter().map(Some).collect();
        for (source, m) in draws {
            let ap_id = match source {
                ApSource::Existing(id) => id,
                ApSource::Generated(i) => match generated[i].take() {
                    Some(mut stream) => {
                        make_fonts_indirect(doc, &mut stream.dict, font_cache);
                        doc.add_object(Object::Stream(stream))
                    }
                    None => continue,
                },
            };
            if let Ok(Object::Stream(s)) = doc.get_object_mut(ap_id) {
                s.dict.set("Type", Object::Name(b"XObject".to_vec()));
                s.dict.set("Subtype", Object::Name(b"Form".to_vec()));
            }
            let name = next_xobject_name(doc, page_id, name_counter);
            content.push_str(&format!(
                "q {} {} {} {} {} {} cm /{} Do Q\n",
                fmt_num(m[0]),
                fmt_num(m[1]),
                fmt_num(m[2]),
                fmt_num(m[3]),
                fmt_num(m[4]),
                fmt_num(m[5]),
                String::from_utf8_lossy(&name)
            ));
            names.push((name, ap_id));
        }
        add_xobjects(doc, page_id, &names)?;
        super::helpers::wrap_page_contents_in_q_q(doc, page_id)?;
        let stream_id = doc.add_object(Object::Stream(Stream::new(
            Dictionary::new(),
            content.into_bytes(),
        )));
        append_to_contents(doc, page_id, stream_id)?;
    }
    remove_annotation_indices(doc, page_id, &remove);
    Ok(())
}

/// Where a flattened appearance comes from.
#[derive(Clone, Copy)]
enum ApSource {
    /// The annotation's own `/AP /N` stream.
    Existing(ObjectId),
    /// An appearance built from the annotation dictionary (index into the
    /// page's pending streams).
    Generated(usize),
}

fn doc_add_stream(pending: &mut Vec<Stream>, stream: Stream) -> ApSource {
    pending.push(stream);
    ApSource::Generated(pending.len() - 1)
}

#[cfg(feature = "render")]
fn acroform_dict(doc: &lopdf::Document) -> Option<&Dictionary> {
    let catalog = doc.catalog().ok()?;
    deref_dict(doc, catalog.get(b"AcroForm").ok()?)
}

/// A text or choice widget whose appearance the form asks viewers to
/// rebuild (`/NeedAppearances`), e.g. after
/// [`fill_form`](Document::fill_form). Needs the `render` feature to
/// rebuild it.
#[cfg(feature = "render")]
fn stale_widget(doc: &lopdf::Document, annot: &Dictionary) -> bool {
    let res = crate::render::obj::Res::new(doc);
    crate::render::annot_ap::needs_rebuild(&res, annot, acroform_dict(doc))
}

#[cfg(not(feature = "render"))]
fn stale_widget(_doc: &lopdf::Document, _annot: &Dictionary) -> bool {
    false
}

/// An appearance stream built from the annotation's dictionary, the way
/// viewers do for annotations without `/AP` (shapes, markup, notes, free
/// text, form field values). Needs the `render` feature.
#[cfg(feature = "render")]
fn generated_appearance(doc: &lopdf::Document, annot: &Dictionary) -> Option<Stream> {
    let res = crate::render::obj::Res::new(doc);
    let g = crate::render::annot_ap::generate(&res, annot, acroform_dict(doc))?;
    let rect = numbers(doc, annot.get(b"Rect").ok()).filter(|v| v.len() >= 4)?;
    let (x0, x1) = (rect[0].min(rect[2]), rect[0].max(rect[2]));
    let (y0, y1) = (rect[1].min(rect[3]), rect[1].max(rect[3]));
    let mut resources = g.resources.clone();
    let mut content = g.content;
    let multiply = g.blend == tiny_skia::BlendMode::Multiply;
    if g.alpha < 1.0 || multiply {
        let mut gs = Dictionary::new();
        gs.set("Type", Object::Name(b"ExtGState".to_vec()));
        gs.set("CA", crate::pdf_real(g.alpha));
        gs.set("ca", crate::pdf_real(g.alpha));
        if multiply {
            gs.set("BM", Object::Name(b"Multiply".to_vec()));
        }
        let mut states = Dictionary::new();
        states.set("HrmGS", Object::Dictionary(gs));
        resources.set("ExtGState", Object::Dictionary(states));
        content = format!("/HrmGS gs\n{content}");
    }
    let mut dict = Dictionary::new();
    dict.set("Type", Object::Name(b"XObject".to_vec()));
    dict.set("Subtype", Object::Name(b"Form".to_vec()));
    // The generated content is in default user space: BBox = Rect.
    dict.set(
        "BBox",
        Object::Array(vec![
            crate::pdf_real(x0),
            crate::pdf_real(y0),
            crate::pdf_real(x1),
            crate::pdf_real(y1),
        ]),
    );
    dict.set("Resources", Object::Dictionary(resources));
    Some(Stream::new(dict, content.into_bytes()))
}

#[cfg(not(feature = "render"))]
fn generated_appearance(_doc: &lopdf::Document, _annot: &Dictionary) -> Option<Stream> {
    None
}

/// Moves direct font dictionaries in a generated appearance's
/// `/Resources /Font` into shared indirect objects, the form most readers
/// (and harumi's text extraction) expect.
fn make_fonts_indirect(
    doc: &mut lopdf::Document,
    xobject: &mut Dictionary,
    cache: &mut HashMap<String, ObjectId>,
) {
    let Ok(Object::Dictionary(res)) = xobject.get_mut(b"Resources") else {
        return;
    };
    let Ok(Object::Dictionary(fonts)) = res.get_mut(b"Font") else {
        return;
    };
    for (_, entry) in fonts.iter_mut() {
        if let Object::Dictionary(font) = entry {
            let key = format!("{font:?}");
            let id = *cache
                .entry(key)
                .or_insert_with(|| doc.add_object(Object::Dictionary(font.clone())));
            *entry = Object::Reference(id);
        }
    }
}

/// The `cm` matrix that maps the appearance's transformed BBox onto `rect`
/// (PDF 32000-1 §12.5.5). The form's own `/Matrix` is applied by `Do`.
pub(crate) fn appearance_placement(
    doc: &lopdf::Document,
    ap: &Dictionary,
    rect: &[f32],
) -> Option<[f32; 6]> {
    let bbox = numbers(doc, ap.get(b"BBox").ok()).filter(|v| v.len() >= 4)?;
    let m = numbers(doc, ap.get(b"Matrix").ok())
        .filter(|v| v.len() >= 6)
        .unwrap_or_else(|| vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let corners = [
        (bbox[0], bbox[1]),
        (bbox[2], bbox[1]),
        (bbox[0], bbox[3]),
        (bbox[2], bbox[3]),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        let tx = m[0] * x + m[2] * y + m[4];
        let ty = m[1] * x + m[3] * y + m[5];
        x0 = x0.min(tx);
        y0 = y0.min(ty);
        x1 = x1.max(tx);
        y1 = y1.max(ty);
    }
    let (rx0, rx1) = (rect[0].min(rect[2]), rect[0].max(rect[2]));
    let (ry0, ry1) = (rect[1].min(rect[3]), rect[1].max(rect[3]));
    let (bw, bh) = (x1 - x0, y1 - y0);
    if !(bw > 1e-6 && bh > 1e-6) {
        return None;
    }
    let sx = (rx1 - rx0) / bw;
    let sy = (ry1 - ry0) / bh;
    let out = [sx, 0.0, 0.0, sy, rx0 - x0 * sx, ry0 - y0 * sy];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

fn fmt_num(v: f32) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

/// The page's `/Resources /XObject` dictionary as a map, resolved.
fn page_xobject_names(doc: &lopdf::Document, page_id: ObjectId) -> HashSet<Vec<u8>> {
    let res = doc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Resources").ok())
        .and_then(|o| deref_dict(doc, o));
    let xobj = res
        .and_then(|r| r.get(b"XObject").ok())
        .and_then(|o| deref_dict(doc, o));
    xobj.map(|d| d.iter().map(|(k, _)| k.clone()).collect())
        .unwrap_or_default()
}

fn next_xobject_name(doc: &lopdf::Document, page_id: ObjectId, counter: &mut usize) -> Vec<u8> {
    let existing = page_xobject_names(doc, page_id);
    loop {
        *counter += 1;
        let name = format!("HrmFlat{counter}").into_bytes();
        if !existing.contains(&name) {
            return name;
        }
    }
}

/// Adds `names` to the page's `/Resources /XObject`, following indirect
/// resource and XObject dictionaries.
fn add_xobjects(
    doc: &mut lopdf::Document,
    page_id: ObjectId,
    names: &[(Vec<u8>, ObjectId)],
) -> Result<()> {
    // Resolve where the Resources dictionary lives.
    let res_ref = {
        let page = doc.get_object(page_id)?.as_dict()?;
        match page.get(b"Resources") {
            Ok(Object::Reference(id)) => Some(*id),
            Ok(Object::Dictionary(_)) => None,
            _ => {
                let page = doc.get_object_mut(page_id)?.as_dict_mut()?;
                page.set("Resources", Object::Dictionary(Dictionary::new()));
                None
            }
        }
    };
    let xobj_ref = {
        let res = match res_ref {
            Some(id) => doc.get_object(id)?.as_dict()?,
            None => doc
                .get_object(page_id)?
                .as_dict()?
                .get(b"Resources")?
                .as_dict()?,
        };
        match res.get(b"XObject") {
            Ok(Object::Reference(id)) => Some(*id),
            _ => None,
        }
    };
    if let Some(id) = xobj_ref
        && let Ok(d) = doc.get_object_mut(id).and_then(|o| o.as_dict_mut())
    {
        for (name, ap) in names {
            d.set(name.clone(), Object::Reference(*ap));
        }
        return Ok(());
    }
    let res = match res_ref {
        Some(id) => doc.get_object_mut(id)?.as_dict_mut()?,
        None => doc
            .get_object_mut(page_id)?
            .as_dict_mut()?
            .get_mut(b"Resources")?
            .as_dict_mut()?,
    };
    if !matches!(res.get(b"XObject"), Ok(Object::Dictionary(_))) {
        res.set("XObject", Object::Dictionary(Dictionary::new()));
    }
    let xobj = res.get_mut(b"XObject")?.as_dict_mut()?;
    for (name, ap) in names {
        xobj.set(name.clone(), Object::Reference(*ap));
    }
    Ok(())
}

/// `[x0, y0, x1, y1]` in default user space → page-local `[x, y, w, h]`.
fn page_rect(geometry: PageGeometry, r: &[f32]) -> [f32; 4] {
    let (ax, ay) = transform_page_point(geometry, r[0], r[1]);
    let (bx, by) = transform_page_point(geometry, r[2], r[3]);
    let (x0, x1) = (ax.min(bx), ax.max(bx));
    let (y0, y1) = (ay.min(by), ay.max(by));
    [x0, y0, x1 - x0, y1 - y0]
}

fn numbers(doc: &lopdf::Document, obj: Option<&Object>) -> Option<Vec<f32>> {
    let Object::Array(arr) = deref(doc, obj?)? else {
        return None;
    };
    arr.iter()
        .map(|o| match deref(doc, o)? {
            Object::Integer(i) => Some(*i as f32),
            Object::Real(r) if r.is_finite() => Some(*r as f32),
            _ => None,
        })
        .collect()
}
