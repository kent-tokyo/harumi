//! Removing hidden and active content, removing attachments, page labels.

use std::collections::HashSet;

use lopdf::{Dictionary, Object, ObjectId};

use super::helpers::{lopdf_string_to_rust, pdf_text_string};
use super::types::Document;
use crate::error::{Error, Result};

/// What [`Document::sanitize`] removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SanitizeReport {
    /// Scripts and launch actions (document, page, annotation and field), and
    /// XFA forms.
    pub actions: usize,
    /// Embedded files, including file attachment annotations.
    pub attachments: usize,
    /// Metadata entries: the information dictionary and XMP streams.
    pub metadata: usize,
}

/// Numbering style of a [`PageLabel`] range.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PageLabelStyle {
    /// 1, 2, 3
    #[default]
    Decimal,
    /// i, ii, iii
    LowerRoman,
    /// I, II, III
    UpperRoman,
    /// a, b, c
    LowerLetters,
    /// A, B, C
    UpperLetters,
    /// No number; only the prefix.
    None,
}

/// The labels viewers show from page `first_page` up to the next range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageLabel {
    /// First page of the range (1-based).
    pub first_page: u32,
    /// Numbering style.
    pub style: PageLabelStyle,
    /// Text before the number, such as `"A-"`.
    pub prefix: String,
    /// Number of the first page of the range (at least 1).
    pub start: u32,
}

fn catalog_id(doc: &lopdf::Document) -> Result<ObjectId> {
    Ok(doc.trailer.get(b"Root")?.as_reference()?)
}

fn resolve<'a>(doc: &'a lopdf::Document, object: &'a Object) -> Option<&'a Object> {
    doc.dereference(object).ok().map(|(_, o)| o)
}

/// Whether an action dictionary, or one it chains to, runs code or programs.
fn is_active_action(doc: &lopdf::Document, action: &Object) -> bool {
    let mut pending = vec![action];
    let mut seen = HashSet::new();
    while let Some(object) = pending.pop() {
        if let Object::Reference(id) = object
            && !seen.insert(*id)
        {
            continue;
        }
        match resolve(doc, object) {
            Some(Object::Array(a)) => pending.extend(a.iter()),
            Some(Object::Dictionary(d)) => {
                if matches!(
                    d.get(b"S").and_then(Object::as_name),
                    Ok(b"JavaScript" | b"Launch" | b"ImportData" | b"SubmitForm")
                ) || d.has(b"JS")
                {
                    return true;
                }
                if let Ok(next) = d.get(b"Next") {
                    pending.push(next);
                }
            }
            _ => {}
        }
    }
    false
}

/// Removes actions that run code from a dictionary (`/A`, `/AA`, `/OpenAction`).
fn strip_actions(doc: &lopdf::Document, dict: &mut Dictionary) -> usize {
    let mut removed = 0;
    for key in [b"A".as_slice(), b"OpenAction"] {
        if dict.get(key).is_ok_and(|a| is_active_action(doc, a)) {
            dict.remove(key);
            removed += 1;
        }
    }
    // Additional actions fire on their own; all of them go.
    if dict.remove(b"AA").is_some() {
        removed += 1;
    }
    removed
}

/// Strips actions from the direct dictionaries nested inside `object`
/// (outline items, fields and annotations written in place).
fn strip_nested(doc: &lopdf::Document, object: &mut Object, depth: usize) -> usize {
    if depth > 100 {
        return 0;
    }
    let mut removed = 0;
    match object {
        Object::Array(items) => {
            for item in items {
                removed += strip_nested(doc, item, depth + 1);
            }
        }
        Object::Dictionary(dict) => removed += strip_dict(doc, dict, depth + 1),
        _ => {}
    }
    removed
}

/// [`strip_nested`] for the values of `dict`, which is not itself at the top.
fn strip_dict(doc: &lopdf::Document, dict: &mut Dictionary, depth: usize) -> usize {
    let mut removed = 0;
    for key in [b"A".as_slice(), b"OpenAction"] {
        if dict.get(key).is_ok_and(|a| is_active_action(doc, a)) {
            dict.remove(key);
            removed += 1;
        }
    }
    // A resource may be named `AA`, so look for an action before removing.
    let active = dict
        .get(b"AA")
        .ok()
        .and_then(|o| resolve(doc, o))
        .and_then(|o| o.as_dict().ok())
        .is_some_and(|aa| aa.iter().any(|(_, a)| is_active_action(doc, a)));
    if active {
        dict.remove(b"AA");
        removed += 1;
    }
    for (_, value) in dict.iter_mut() {
        removed += strip_nested(doc, value, depth);
    }
    removed
}

/// Every name and value of a name tree.
fn name_tree(doc: &lopdf::Document, node: &Object) -> Vec<(Object, Object)> {
    let mut out = Vec::new();
    let mut pending = vec![node.clone()];
    let mut seen = HashSet::new();
    while let Some(node) = pending.pop() {
        if let Object::Reference(id) = node
            && !seen.insert(id)
        {
            continue;
        }
        let Some(dict) = resolve(doc, &node).and_then(|o| o.as_dict().ok()) else {
            continue;
        };
        if let Some(Object::Array(names)) = dict.get(b"Names").ok().and_then(|o| resolve(doc, o)) {
            for pair in names.as_chunks::<2>().0 {
                out.push((pair[0].clone(), pair[1].clone()));
            }
        }
        if let Some(Object::Array(kids)) = dict.get(b"Kids").ok().and_then(|o| resolve(doc, o)) {
            pending.extend(kids.iter().rev().cloned());
        }
    }
    out
}

/// The catalog's `/Names` dictionary as an owned value.
fn names_dict(doc: &lopdf::Document, catalog: ObjectId) -> Option<Dictionary> {
    let catalog = doc.get_dictionary(catalog).ok()?;
    let names = resolve(doc, catalog.get(b"Names").ok()?)?;
    names.as_dict().ok().cloned()
}

impl Document {
    /// Removes what a reader of the file cannot see but can recover or
    /// trigger: scripts and launch actions, embedded files, the information
    /// dictionary and XMP metadata, page thumbnails and private application
    /// data. The next [`save`](Document::save) discards the old objects, and
    /// [`save_incremental`](Document::save_incremental) is refused.
    ///
    /// Page content, annotations other than file attachments, form values,
    /// bookmarks and links to pages are kept. Use
    /// [`PageHandle::redact_content`](crate::PageHandle::redact_content) to
    /// remove content from pages.
    ///
    /// # Errors
    /// Returns [`Error::Pdf`] if the catalog cannot be read.
    pub fn sanitize(&mut self) -> Result<SanitizeReport> {
        let mut report = SanitizeReport::default();
        let catalog = catalog_id(&self.inner)?;

        if let Some(mut names) = names_dict(&self.inner, catalog) {
            if let Ok(tree) = names.get(b"JavaScript") {
                report.actions += name_tree(&self.inner, tree).len();
                names.remove(b"JavaScript");
            }
            if let Ok(tree) = names.get(b"EmbeddedFiles") {
                report.attachments += name_tree(&self.inner, tree).len();
                names.remove(b"EmbeddedFiles");
            }
            self.inner
                .get_object_mut(catalog)?
                .as_dict_mut()?
                .set("Names", Object::Dictionary(names));
        }

        // File attachment annotations hold embedded files too.
        for (number, _) in self.inner.get_pages() {
            report.attachments +=
                self.remove_annotations(number, |a| a.subtype == "FileAttachment")?;
        }

        // XFA forms carry their own scripts.
        if super::redact::remove_xfa(&mut self.inner) {
            report.actions += 1;
        }

        let ids: Vec<ObjectId> = self.inner.objects.keys().copied().collect();
        for id in ids {
            let Some(mut object) = self.inner.objects.get(&id).cloned() else {
                continue;
            };
            let dict = match &mut object {
                Object::Dictionary(d) => d,
                Object::Stream(s) => &mut s.dict,
                _ => continue,
            };
            let before = dict.clone();
            report.actions += strip_actions(&self.inner, dict);
            // Annotations, outline items and fields are often direct
            // dictionaries.
            for (_, value) in dict.iter_mut() {
                report.actions += strip_nested(&self.inner, value, 0);
            }
            if dict.remove(b"Metadata").is_some() {
                report.metadata += 1;
            }
            dict.remove(b"PieceInfo");
            dict.remove(b"Thumb");
            // Associated files (PDF 2.0).
            dict.remove(b"AF");
            if *dict != before {
                self.inner.objects.insert(id, object);
            }
        }

        if self.inner.trailer.remove(b"Info").is_some() {
            report.metadata += 1;
        }
        self.redacted = true;
        Ok(report)
    }

    /// Removes every attached file named `filename`, returning how many were
    /// removed. The file's bytes are discarded by the next
    /// [`save`](Document::save).
    ///
    /// # Errors
    /// Returns [`Error::Pdf`] if the catalog cannot be read.
    pub fn remove_attachment(&mut self, filename: &str) -> Result<usize> {
        let catalog = catalog_id(&self.inner)?;
        let Some(mut names) = names_dict(&self.inner, catalog) else {
            return Ok(0);
        };
        let Ok(tree) = names.get(b"EmbeddedFiles") else {
            return Ok(0);
        };
        let entries = name_tree(&self.inner, tree);
        let total = entries.len();
        let kept: Vec<Object> = entries
            .into_iter()
            .filter(|(key, spec)| {
                let spec = resolve(&self.inner, spec).and_then(|o| o.as_dict().ok());
                let stored = spec.and_then(|d| {
                    d.get(b"UF")
                        .or_else(|_| d.get(b"F"))
                        .ok()
                        .and_then(lopdf_string_to_rust)
                });
                stored.or_else(|| lopdf_string_to_rust(key)).as_deref() != Some(filename)
            })
            .flat_map(|(key, value)| [key, value])
            .collect();
        let removed = total - kept.len() / 2;
        if removed > 0 {
            let mut tree = Dictionary::new();
            tree.set("Names", Object::Array(kept));
            names.set("EmbeddedFiles", Object::Dictionary(tree));
            self.inner
                .get_object_mut(catalog)?
                .as_dict_mut()?
                .set("Names", Object::Dictionary(names));
            self.redacted = true;
        }
        Ok(removed)
    }

    /// Sets the page labels viewers show (such as `i, ii, 1, 2, A-1`). An
    /// empty slice removes them. Ranges may be given in any order; pages
    /// before the first range are numbered 1, 2, 3.
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if a range starts outside the document,
    /// two start on the same page, or `start` is 0.
    pub fn set_page_labels(&mut self, labels: &[PageLabel]) -> Result<()> {
        let pages = self.page_count();
        let mut sorted: Vec<&PageLabel> = labels.iter().collect();
        sorted.sort_by_key(|l| l.first_page);
        let invalid = sorted
            .iter()
            .any(|l| l.first_page == 0 || l.first_page > pages || l.start == 0)
            || sorted
                .windows(2)
                .any(|w| w[0].first_page == w[1].first_page);
        if invalid {
            return Err(Error::InvalidInput(
                "set_page_labels(): ranges need distinct existing pages and a start of at least 1"
                    .into(),
            ));
        }
        let catalog = catalog_id(&self.inner)?;
        let catalog = self.inner.get_object_mut(catalog)?.as_dict_mut()?;
        if sorted.is_empty() {
            catalog.remove(b"PageLabels");
            return Ok(());
        }
        let mut nums = Vec::new();
        // The number tree must describe the first page.
        if sorted[0].first_page != 1 {
            let mut entry = Dictionary::new();
            entry.set("S", Object::Name(b"D".to_vec()));
            nums.push(Object::Integer(0));
            nums.push(Object::Dictionary(entry));
        }
        for label in sorted {
            let mut entry = Dictionary::new();
            let style = match label.style {
                PageLabelStyle::Decimal => Some("D"),
                PageLabelStyle::LowerRoman => Some("r"),
                PageLabelStyle::UpperRoman => Some("R"),
                PageLabelStyle::LowerLetters => Some("a"),
                PageLabelStyle::UpperLetters => Some("A"),
                PageLabelStyle::None => None,
            };
            if let Some(style) = style {
                entry.set("S", Object::Name(style.as_bytes().to_vec()));
            }
            if !label.prefix.is_empty() {
                entry.set("P", pdf_text_string(&label.prefix));
            }
            if label.start != 1 {
                entry.set("St", Object::Integer(i64::from(label.start)));
            }
            nums.push(Object::Integer(i64::from(label.first_page - 1)));
            nums.push(Object::Dictionary(entry));
        }
        let mut tree = Dictionary::new();
        tree.set("Nums", Object::Array(nums));
        catalog.set("PageLabels", Object::Dictionary(tree));
        Ok(())
    }

    /// The page label ranges of the document, in page order. Empty when it
    /// has none.
    ///
    /// # Errors
    /// Returns [`Error::Pdf`] if the catalog cannot be read.
    pub fn page_labels(&self) -> Result<Vec<PageLabel>> {
        let catalog = self.inner.get_dictionary(catalog_id(&self.inner)?)?;
        let Ok(root) = catalog.get(b"PageLabels") else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        let mut pending = vec![root];
        let mut seen = HashSet::new();
        while let Some(node) = pending.pop() {
            if let Object::Reference(id) = node
                && !seen.insert(*id)
            {
                continue;
            }
            let Some(dict) = resolve(&self.inner, node).and_then(|o| o.as_dict().ok()) else {
                continue;
            };
            if let Some(Object::Array(kids)) =
                dict.get(b"Kids").ok().and_then(|o| resolve(&self.inner, o))
            {
                pending.extend(kids.iter());
            }
            let Some(Object::Array(nums)) =
                dict.get(b"Nums").ok().and_then(|o| resolve(&self.inner, o))
            else {
                continue;
            };
            for pair in nums.as_chunks::<2>().0 {
                let (Ok(index), Some(Ok(entry))) = (
                    pair[0].as_i64(),
                    resolve(&self.inner, &pair[1]).map(Object::as_dict),
                ) else {
                    continue;
                };
                let style = match entry.get(b"S").and_then(Object::as_name) {
                    Ok(b"D") => PageLabelStyle::Decimal,
                    Ok(b"r") => PageLabelStyle::LowerRoman,
                    Ok(b"R") => PageLabelStyle::UpperRoman,
                    Ok(b"a") => PageLabelStyle::LowerLetters,
                    Ok(b"A") => PageLabelStyle::UpperLetters,
                    _ => PageLabelStyle::None,
                };
                out.push(PageLabel {
                    first_page: u32::try_from(index).unwrap_or(0).saturating_add(1),
                    style,
                    prefix: entry
                        .get(b"P")
                        .ok()
                        .and_then(lopdf_string_to_rust)
                        .unwrap_or_default(),
                    start: entry
                        .get(b"St")
                        .and_then(Object::as_i64)
                        .ok()
                        .and_then(|v| u32::try_from(v).ok())
                        .unwrap_or(1),
                });
            }
        }
        out.sort_by_key(|l| l.first_page);
        Ok(out)
    }
}
