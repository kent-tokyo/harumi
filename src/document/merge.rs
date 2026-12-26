//! Combining and splitting documents.

use std::collections::HashSet;

use crate::error::{Error, Result};
use lopdf::{Dictionary, Object, ObjectId, Stream};

use super::helpers::{
    add_xobject_to_resources, append_to_contents, ensure_acroform, inherited_media_box_raw,
    inherited_resources, realize_page_inherited_attrs, root_pages_id, wrap_page_contents_in_q_q,
};

#[cfg(feature = "draw")]
use super::helpers::add_ext_gstate_to_resources;
use super::types::Document;
use super::*;

impl Document {
    /// Appends all pages from `other` to the end of this document.
    ///
    /// `other` must have no pending (unflushed) operations — use a freshly loaded
    /// document (`from_file` / `from_bytes`) or reload after `save_to_bytes()`.
    ///
    /// # What is preserved
    /// All page content, embedded fonts, images, and resources from `other`,
    /// including attributes its pages inherit from its page tree, and its
    /// form fields (added to this document's `/AcroForm`).
    ///
    /// # What is NOT preserved
    /// `other`'s Outlines/Bookmarks and `/Info` metadata (author, creation
    /// date, etc.). `other`'s catalog and root Pages object become
    /// unreferenced objects in the merged file; save with
    /// [`SaveOptions::prune_unused_objects`] to drop them.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// let mut base = Document::from_file("a.pdf")?;
    /// let appendix = Document::from_file("b.pdf")?;
    /// base.merge_from(appendix)?;
    /// base.save("merged.pdf")?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if this document has been finalized via
    /// [`save`](Document::save) or if `other` has unflushed pending operations.
    pub fn merge_from(&mut self, other: Document) -> Result<()> {
        let after = self.page_count();
        self.insert_pages_from(after, other)
    }

    /// Inserts all pages from `other` after page `after` of this document
    /// (`0` prepends, [`page_count`](Document::page_count) appends, which is
    /// what [`merge_from`](Document::merge_from) does).
    ///
    /// Attributes the pages of `other` inherit from its page tree
    /// (`/Resources`, `/MediaBox`, `/CropBox`, `/Rotate`) are copied onto the
    /// pages, and `other`'s form fields are added to this document's
    /// `/AcroForm` so they stay fillable. Its outline, `/Info` and other
    /// catalog entries are not carried over.
    ///
    /// ```
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = harumi::Document::new((595.0, 842.0))?;
    /// doc.insert_blank_page(1, (595.0, 842.0))?;
    /// let cover = harumi::Document::new((300.0, 300.0))?;
    /// doc.insert_pages_from(0, cover)?;
    /// assert_eq!(doc.page_count(), 3);
    /// assert_eq!(doc.page_size(1)?, (300.0, 300.0));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if `after > page_count()`, this
    /// document has been finalized via [`save`](Document::save), or `other`
    /// has unflushed pending operations.
    pub fn insert_pages_from(&mut self, after: u32, other: Document) -> Result<()> {
        self.page_id_cache = None;
        self.ensure_not_finalized(
            "merge_from after save() is not supported; create a new Document",
        )?;
        if !other.pending.is_empty() {
            return Err(Error::InvalidInput(
                "other has unflushed pending operations; call save_to_bytes()+from_bytes() first"
                    .into(),
            ));
        }
        let count = self.page_count();
        if after > count {
            return Err(Error::InvalidInput(format!(
                "after={after} exceeds page_count={count}"
            )));
        }

        // Removed content must not travel along as unreferenced objects.
        let mut other = other;
        if other.redacted {
            other.scrub_redacted();
        }
        // Renumber other's object IDs so they don't collide with self's.
        let mut other_inner = other.inner;
        other_inner.renumber_objects_with(self.inner.max_id + 1);

        // Collect other's page IDs (already renumbered) before we consume other_inner.
        let other_page_ids: Vec<ObjectId> = other_inner.get_pages().into_values().collect();
        // The pages leave other's page tree: copy what they inherit from it.
        for &pid in &other_page_ids {
            realize_page_inherited_attrs(&mut other_inner, pid)?;
        }
        let other_af = helpers::acroform_dict(&other_inner);
        let other_fields: Vec<Object> = other_af
            .and_then(|af| af.get(b"Fields").ok())
            .and_then(|f| match f {
                Object::Reference(id) => other_inner.get_object(*id).ok(),
                o => Some(o),
            })
            .and_then(|f| f.as_array().ok())
            .cloned()
            .unwrap_or_default();
        let other_dr: Option<Object> = other_af.and_then(|af| af.get(b"DR").ok()).cloned();

        // Merge all of other's objects into self.
        // other's /Catalog and /Pages root become orphan objects (dropped by
        // `SaveOptions::prune_unused_objects`).
        self.inner.objects.extend(other_inner.objects);
        self.inner.max_id = self.inner.max_id.max(other_inner.max_id);

        // Get self's pages root and current ordered page list.
        let pages_root = root_pages_id(&self.inner)?;
        let mut self_page_ids: Vec<ObjectId> = self.inner.get_pages().into_values().collect();
        // Self's pages are re-parented to the root too when inserting in the middle.
        for &pid in &self_page_ids {
            if helpers::page_parent(&self.inner, pid) != Some(pages_root) {
                realize_page_inherited_attrs(&mut self.inner, pid)?;
                let d = self.inner.get_object_mut(pid)?.as_dict_mut()?;
                d.set("Parent", Object::Reference(pages_root));
            }
        }

        // Re-parent each of other's pages to self's /Pages root.
        for &pid in &other_page_ids {
            let d = self.inner.get_object_mut(pid)?.as_dict_mut()?;
            d.set("Parent", Object::Reference(pages_root));
        }

        // The page tree can hold fewer pages than `page_count` reported.
        let tail = self_page_ids.split_off((after as usize).min(self_page_ids.len()));
        let combined: Vec<ObjectId> = self_page_ids
            .into_iter()
            .chain(other_page_ids)
            .chain(tail)
            .collect();
        let count = combined.len();
        let new_kids: Vec<Object> = combined.into_iter().map(Object::Reference).collect();
        let pages_dict = self.inner.get_object_mut(pages_root)?.as_dict_mut()?;
        pages_dict.set("Kids", Object::Array(new_kids));
        pages_dict.set("Count", Object::Integer(count as i64));

        if !other_fields.is_empty() {
            self.merge_acroform_fields(other_fields, other_dr)?;
        }
        Ok(())
    }

    /// Appends `fields` (already renumbered into this document) to
    /// `/AcroForm /Fields`, and copies `/DR` font entries this form lacks.
    pub(super) fn merge_acroform_fields(
        &mut self,
        fields: Vec<Object>,
        dr: Option<Object>,
    ) -> Result<()> {
        let af_id = ensure_acroform(&mut self.inner)?;
        let fields_ref = match self.inner.get_dictionary(af_id)?.get(b"Fields") {
            Ok(Object::Reference(id)) => Some(*id),
            _ => None,
        };
        match fields_ref {
            Some(id) => self
                .inner
                .get_object_mut(id)?
                .as_array_mut()?
                .extend(fields),
            None => {
                let af = self.inner.get_dictionary_mut(af_id)?;
                match af.get_mut(b"Fields") {
                    Ok(Object::Array(arr)) => arr.extend(fields),
                    _ => af.set("Fields", Object::Array(fields)),
                }
            }
        }
        // Default resources: fonts the merged fields' /DA strings name.
        let other_fonts: Option<Dictionary> = dr
            .as_ref()
            .and_then(|o| match o {
                Object::Reference(id) => self.inner.get_dictionary(*id).ok(),
                Object::Dictionary(d) => Some(d),
                _ => None,
            })
            .and_then(|d| d.get(b"Font").ok())
            .and_then(|o| match o {
                Object::Reference(id) => self.inner.get_dictionary(*id).ok(),
                Object::Dictionary(d) => Some(d),
                _ => None,
            })
            .cloned();
        let Some(other_fonts) = other_fonts else {
            return Ok(());
        };
        let af = self.inner.get_dictionary(af_id)?;
        let dr_ref = match af.get(b"DR") {
            Ok(Object::Reference(id)) => Some(*id),
            _ => None,
        };
        let dr_dict: &mut Dictionary = match dr_ref {
            Some(id) => self.inner.get_dictionary_mut(id)?,
            None => {
                let af = self.inner.get_dictionary_mut(af_id)?;
                if !matches!(af.get(b"DR"), Ok(Object::Dictionary(_))) {
                    af.set("DR", Object::Dictionary(Dictionary::new()));
                }
                af.get_mut(b"DR")?.as_dict_mut()?
            }
        };
        let font_ref = match dr_dict.get(b"Font") {
            Ok(Object::Reference(id)) => Some(*id),
            _ => None,
        };
        let font_dict: &mut Dictionary = match font_ref {
            Some(id) => self.inner.get_dictionary_mut(id)?,
            None => {
                if !matches!(dr_dict.get(b"Font"), Ok(Object::Dictionary(_))) {
                    dr_dict.set("Font", Object::Dictionary(Dictionary::new()));
                }
                dr_dict.get_mut(b"Font")?.as_dict_mut()?
            }
        };
        for (k, v) in other_fonts.iter() {
            if !font_dict.has(k) {
                font_dict.set(k.clone(), v.clone());
            }
        }
        Ok(())
    }

    /// Overlays each page of `other` on top of the corresponding page of `self`.
    ///
    /// Each page of `other` is embedded as a PDF Form XObject and rendered on top
    /// of the matching page in `self` via the `Do` operator. Pages in `self` with
    /// no corresponding `other` page are left untouched.
    ///
    /// The overlay is appended at the end of each base page's content stream, so it
    /// renders on top of existing content. The base page's coordinate system is
    /// preserved; if the base page uses an unbalanced `cm` without `q/Q`, the overlay
    /// position may be affected.
    ///
    /// # What is preserved from `other`
    /// Page content, embedded fonts, images, ExtGState (opacity), and other resources.
    ///
    /// # What is NOT preserved from `other`
    /// Outlines/Bookmarks, AcroForm, /Names, /PageLabels, /OpenAction, /StructTreeRoot.
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if called after [`save`](Document::save) or if
    /// `other` has unflushed pending operations (call `save_to_bytes()+from_bytes()` first).
    pub fn overlay_from(&mut self, other: Document) -> Result<()> {
        self.overlay_from_internal(other, None)
    }

    /// Overlays a document through an isolated PDF transparency group.
    ///
    /// This is crate-private because it is used by the SVG converter to model
    /// SVG group opacity. The group's children are composited first, then the
    /// resulting group is blended once with the destination page.
    #[cfg(feature = "svg")]
    pub(crate) fn overlay_from_with_opacity(
        &mut self,
        other: Document,
        opacity: f32,
    ) -> Result<()> {
        self.overlay_from_internal(other, Some(opacity))
    }

    pub(super) fn overlay_from_internal(
        &mut self,
        other: Document,
        opacity: Option<f32>,
    ) -> Result<()> {
        self.ensure_not_finalized(
            "overlay_from after save() is not supported; create a new Document",
        )?;
        if !other.pending.is_empty() {
            return Err(Error::InvalidInput(
                "other has unflushed pending operations; call save_to_bytes()+from_bytes() first"
                    .into(),
            ));
        }

        // Removed content must not travel along as unreferenced objects.
        let mut other = other;
        if other.redacted {
            other.scrub_redacted();
        }
        // Renumber other's object IDs to avoid collision with self.
        let mut other_inner = other.inner;
        other_inner.renumber_objects_with(self.inner.max_id + 1);

        // Collect ordered page IDs from both documents.
        let other_pages: Vec<ObjectId> = other_inner.get_pages().into_values().collect();
        let self_pages: Vec<ObjectId> = self.inner.get_pages().into_values().collect();

        // Merge all of other's objects into self (other's /Catalog and /Pages become orphans).
        self.inner.objects.extend(other_inner.objects);
        self.inner.max_id = other_inner.max_id;

        let page_count = self_pages.len().min(other_pages.len());
        for i in 0..page_count {
            let self_page_id = self_pages[i];
            let other_page_id = other_pages[i];

            // Get the other page's MediaBox in [x1, y1, x2, y2] for the Form XObject BBox.
            let bbox = inherited_media_box_raw(&self.inner, other_page_id);

            // Get the other page's /Resources (with parent-chain inheritance).
            let resources_dict =
                inherited_resources(&self.inner, other_page_id).unwrap_or_default();

            // Decode and concatenate all of the other page's content streams.
            let content_streams = crate::extract::page_content_streams(&self.inner, other_page_id);
            let content_bytes: Vec<u8> = {
                let mut all: Vec<u8> = Vec::new();
                for (j, bytes) in content_streams.into_iter().enumerate() {
                    if j > 0 {
                        all.push(b'\n');
                    }
                    all.extend_from_slice(&bytes);
                }
                all
            };

            // Build a Form XObject from the other page's content and resources.
            let mut form_dict = Dictionary::new();
            form_dict.set("Type", Object::Name(b"XObject".to_vec()));
            form_dict.set("Subtype", Object::Name(b"Form".to_vec()));
            form_dict.set(
                "BBox",
                Object::Array(vec![
                    crate::pdf_real(bbox[0]),
                    crate::pdf_real(bbox[1]),
                    crate::pdf_real(bbox[2]),
                    crate::pdf_real(bbox[3]),
                ]),
            );
            form_dict.set("Resources", Object::Dictionary(resources_dict));
            if opacity.is_some() {
                let mut group = Dictionary::new();
                group.set("S", Object::Name(b"Transparency".to_vec()));
                group.set("I", Object::Boolean(true));
                group.set("CS", Object::Name(b"DeviceRGB".to_vec()));
                form_dict.set("Group", Object::Dictionary(group));
            }
            let form_stream = Stream::new(form_dict, content_bytes);
            let form_id = self.inner.add_object(Object::Stream(form_stream));

            // Register the Form XObject in the base page's /Resources /XObject dict.
            let xobj_name = format!("OVRL{i}");
            add_xobject_to_resources(&mut self.inner, self_page_id, xobj_name.as_bytes(), form_id)?;

            // Isolate the existing page CTM before adding the overlay, so any
            // unbalanced `cm` in the existing content doesn't affect the overlay.
            wrap_page_contents_in_q_q(&mut self.inner, self_page_id)?;

            // Append the Do operator to invoke the overlay.
            #[cfg(feature = "draw")]
            let overlay_gs = opacity.map(|value| {
                let mut registry = crate::draw::ExtGStateRegistry::new();
                let name = registry.register(value);
                (name, registry)
            });
            #[cfg(feature = "draw")]
            let do_bytes = if let Some((ref gs_name, _)) = overlay_gs {
                format!("q\n/{gs_name} gs\n/{xobj_name} Do\nQ\n").into_bytes()
            } else {
                format!("/{xobj_name} Do\n").into_bytes()
            };
            #[cfg(not(feature = "draw"))]
            let do_bytes = format!("/{xobj_name} Do\n").into_bytes();
            let do_stream_id = self
                .inner
                .add_object(Object::Stream(Stream::new(Dictionary::new(), do_bytes)));
            append_to_contents(&mut self.inner, self_page_id, do_stream_id)?;

            #[cfg(feature = "draw")]
            if let Some((_, registry)) = overlay_gs {
                add_ext_gstate_to_resources(&mut self.inner, self_page_id, registry)?;
            }
        }

        Ok(())
    }

    /// Extracts the specified pages into a new document.
    ///
    /// `page_numbers` is 1-indexed and controls the order of pages in the result —
    /// e.g. `&[3, 1]` puts original page 3 first.
    ///
    /// # What is preserved
    /// Page content, embedded fonts, images, and resources.
    ///
    /// # What is NOT preserved
    /// Outlines/Bookmarks, AcroForm, /Names, /PageLabels, /OpenAction,
    /// /StructTreeRoot, and any pending (unflushed) text/draw operations.
    /// Page properties (MediaBox, Rotate, Resources) inherited from intermediate
    /// `/Pages` nodes in the source document are not preserved — pages that rely
    /// on such inheritance should have those properties set directly on the page
    /// dict before extraction.
    ///
    /// Objects only the removed pages used are not written to the output.
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if `page_numbers` is empty or contains duplicates.
    /// Returns [`Error::PageNotFound`] if any number is out of range.
    pub fn extract_pages(&self, page_numbers: &[u32]) -> Result<Document> {
        if page_numbers.is_empty() {
            return Err(Error::InvalidInput("page_numbers must not be empty".into()));
        }

        let all_pages = self.inner.get_pages();
        let mut seen = vec![false; all_pages.len() + 1]; // 1-indexed guard
        let mut keep_ids: Vec<ObjectId> = Vec::with_capacity(page_numbers.len());

        for &n in page_numbers {
            let id = all_pages.get(&n).copied().ok_or(Error::PageNotFound(n))?;
            // n is already validated to be in 1..=all_pages.len(), so seen[n as usize] is in bounds.
            let idx = n as usize;
            if seen[idx] {
                return Err(Error::InvalidInput(format!("duplicate page number: {n}")));
            }
            seen[idx] = true;
            keep_ids.push(id);
        }

        let mut new_inner = self.inner.clone();

        // Rebuild /Kids to only contain the requested pages in the requested order.
        let pages_root = root_pages_id(&new_inner)?;
        for &pid in &keep_ids {
            let d = new_inner.get_object_mut(pid)?.as_dict_mut()?;
            d.set("Parent", Object::Reference(pages_root));
        }
        let new_kids: Vec<Object> = keep_ids.iter().map(|&id| Object::Reference(id)).collect();
        let pages_dict = new_inner.get_object_mut(pages_root)?.as_dict_mut()?;
        pages_dict.set("Kids", Object::Array(new_kids));
        pages_dict.set("Count", Object::Integer(keep_ids.len() as i64));

        // Remove page dict objects that are not in the extracted set.
        let keep_set: HashSet<ObjectId> = keep_ids.iter().copied().collect();
        for &id in all_pages.values() {
            if !keep_set.contains(&id) {
                new_inner.objects.remove(&id);
            }
        }

        // Strip catalog entries that may reference deleted page objects.
        let root_ref = new_inner.trailer.get(b"Root")?.as_reference()?;
        let catalog = new_inner.get_object_mut(root_ref)?.as_dict_mut()?;
        catalog.remove(b"Outlines");
        catalog.remove(b"AcroForm");
        catalog.remove(b"Names");
        catalog.remove(b"PageLabels");
        catalog.remove(b"OpenAction");
        catalog.remove(b"StructTreeRoot");

        // Drop the other pages' content, and what redaction removed.
        super::redact::scrub(
            &mut new_inner,
            &self.redacted_originals,
            &self.redacted_texts,
        );
        let mut out = Document::from_inner(new_inner);
        out.redacted = self.redacted;
        Ok(out)
    }
}
