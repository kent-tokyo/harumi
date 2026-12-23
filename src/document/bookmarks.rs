//! Bookmarks queued for the document outline.

use crate::error::{Error, Result};
use lopdf::{Dictionary, Object, ObjectId};

use super::helpers::pdf_text_string;
use super::types::Document;
use super::types::PendingBookmark;

impl Document {
    /// Appends a named bookmark (PDF document outline entry) pointing to a
    /// specific position on a page.
    ///
    /// Bookmarks appear in the "Bookmarks" or "Outline" panel of most PDF
    /// viewers. Multiple calls build a flat list in the order they are added.
    /// Nested bookmarks are not yet supported.
    ///
    /// `title` — display label shown in the bookmarks panel.
    /// `page`  — 1-indexed destination page number.
    /// `y`     — PDF y coordinate (points, bottom-left origin) to scroll to on
    ///           the destination page. Pass `page_height` to land at the very
    ///           top of the page.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = Document::from_file("report.pdf")?;
    /// let (_, h) = doc.page(1)?.size()?;
    /// doc.add_bookmark("Chapter 1 — Introduction", 1, h)?;
    /// doc.add_bookmark("Chapter 2 — Results",      3, h)?;
    /// doc.save("report_with_bookmarks.pdf")?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is 0 or exceeds the page count,
    /// or [`Error::InvalidInput`] if [`save`](Document::save) has already been called.
    pub fn add_bookmark(&mut self, title: &str, page: u32, y: f32) -> Result<()> {
        self.ensure_not_finalized(
            "add_bookmark after save() is not supported; create a new Document",
        )?;
        let count = self.page_count();
        if page == 0 || page > count {
            return Err(Error::PageNotFound(page));
        }
        self.pending_bookmarks.push(PendingBookmark {
            title: title.to_owned(),
            page,
            y,
            level: 0,
        });
        Ok(())
    }

    /// Adds an outline item (bookmark) with explicit hierarchy level.
    ///
    /// `level` is the nesting depth (1 = top-level, 2 = subsection, etc.).
    /// Levels are automatically clamped to 1–6. When creating outlines programmatically,
    /// use consecutive levels (1, 2, 2, 3, 2, ...) for proper nesting.
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is 0 or exceeds the page count,
    /// or [`Error::InvalidInput`] if [`save`](Document::save) has already been called.
    pub fn add_outline_item(&mut self, title: &str, page: u32, y: f32, level: u8) -> Result<()> {
        self.ensure_not_finalized(
            "add_outline_item after save() is not supported; create a new Document",
        )?;
        let count = self.page_count();
        if page == 0 || page > count {
            return Err(Error::PageNotFound(page));
        }
        let level = level.clamp(1, 6);
        self.pending_bookmarks.push(PendingBookmark {
            title: title.to_owned(),
            page,
            y,
            level,
        });
        Ok(())
    }

    /// Removes all bookmarks (table of contents) from the document.
    ///
    /// Clears both:
    /// - Pending bookmarks queued with [`add_bookmark`](Document::add_bookmark) or
    ///   [`add_outline_item`](Document::add_outline_item) that have not yet been saved.
    /// - Any `/Outlines` tree already present in a loaded PDF.
    ///
    /// # Errors
    /// Returns [`Error::Pdf`] if the document's catalog is structurally malformed.
    pub fn clear_outline(&mut self) -> Result<()> {
        self.pending_bookmarks.clear();
        let root_ref = self.inner.trailer.get(b"Root")?.as_reference()?;
        let catalog = self.inner.get_object_mut(root_ref)?.as_dict_mut()?;
        catalog.remove(b"Outlines");
        Ok(())
    }

    /// Builds the PDF `/Outlines` tree from `pending_bookmarks` and links it into the `/Catalog`.
    ///
    /// If the document already has an `/Outlines` tree (e.g. loaded from an existing PDF), the
    /// new items are **appended** to the existing flat list rather than replacing it.
    ///
    /// **Limitation:** `/Count` merging is only accurate for flat (non-nested) outline trees.
    /// For PDFs whose existing outlines have nested children, the count may be imprecise, but
    /// the linked-list structure remains navigable.
    #[allow(clippy::type_complexity)]
    pub(super) fn build_outlines_from_bookmarks(&mut self) -> Result<()> {
        if self.pending_bookmarks.is_empty() {
            return Ok(());
        }

        let page_ids = self.inner.get_pages();
        let bookmarks = std::mem::take(&mut self.pending_bookmarks);
        let n = bookmarks.len();

        // Check if all items are flat (level == 0): use existing algorithm.
        let all_flat = bookmarks.iter().all(|b| b.level == 0);
        if all_flat {
            return self.build_outlines_flat(page_ids, bookmarks, n);
        }

        // Hierarchical outline: normalize levels to 1..=6 if any item has level 0 mixed in.
        let levels: Vec<u8> = bookmarks.iter().map(|b| b.level.max(1)).collect();

        // Pre-allocate object IDs for all items.
        let item_ids: Vec<ObjectId> = (0..n).map(|_| self.inner.new_object_id()).collect();

        // Get or create root outline object.
        let root_ref = self.inner.trailer.get(b"Root")?.as_reference()?;
        let existing_outline_id: Option<ObjectId> = self
            .inner
            .get_object(root_ref)?
            .as_dict()?
            .get(b"Outlines")
            .and_then(|o| o.as_reference())
            .ok();
        let outline_root_id = existing_outline_id.unwrap_or_else(|| self.inner.new_object_id());

        // Build outline item objects with parent/sibling links.
        // Stack: (level, item_idx, first_child_idx, last_child_idx, child_count)
        let mut stack: Vec<(u8, usize, Option<usize>, Option<usize>, u32)> =
            vec![(0, usize::MAX, None, None, 0)];

        for i in 0..n {
            let curr_level = levels[i];

            // Pop items deeper than current level, closing their children.
            while stack.len() > 1 && stack.last().unwrap().0 >= curr_level {
                let (_, popped_idx, first_child, last_child, child_count) = stack.pop().unwrap();
                if popped_idx != usize::MAX && child_count > 0 {
                    let popped_dict = self
                        .inner
                        .get_object_mut(item_ids[popped_idx])?
                        .as_dict_mut()?;
                    if let Some(first) = first_child {
                        popped_dict.set("First", Object::Reference(item_ids[first]));
                    }
                    if let Some(last) = last_child {
                        popped_dict.set("Last", Object::Reference(item_ids[last]));
                    }
                    popped_dict.set("Count", Object::Integer(child_count as i64));
                }
            }

            let page_id = page_ids
                .get(&bookmarks[i].page)
                .copied()
                .ok_or(Error::PageNotFound(bookmarks[i].page))?;

            let mut d = Dictionary::new();
            d.set("Title", pdf_text_string(&bookmarks[i].title));
            d.set(
                "Dest",
                Object::Array(vec![
                    Object::Reference(page_id),
                    Object::Name(b"XYZ".to_vec()),
                    Object::Null,
                    crate::pdf_real(bookmarks[i].y),
                    Object::Null,
                ]),
            );

            // Determine parent: the top of the stack.
            let parent_idx = if stack.last().unwrap().0 == 0 {
                outline_root_id // Root outline object.
            } else {
                item_ids[stack.last().unwrap().1]
            };
            d.set("Parent", Object::Reference(parent_idx));

            // Sibling links: the previous child of the same parent, which
            // may be separated from this item by its own descendants.
            if let Some(prev) = stack.last().unwrap().3 {
                d.set("Prev", Object::Reference(item_ids[prev]));
                self.inner
                    .get_object_mut(item_ids[prev])?
                    .as_dict_mut()?
                    .set("Next", Object::Reference(item_ids[i]));
            }

            self.inner
                .objects
                .insert(item_ids[i], Object::Dictionary(d));

            // Update parent on the stack: record this as a child.
            let top = stack.last_mut().unwrap();
            if top.2.is_none() {
                top.2 = Some(i);
            }
            top.3 = Some(i);
            top.4 += 1;

            // Push a new stack frame for the current item (may have children).
            stack.push((curr_level, i, None, None, 0));
        }

        // Close any remaining open items on the stack.
        while stack.len() > 1 {
            let (_, popped_idx, first_child, last_child, child_count) = stack.pop().unwrap();
            if popped_idx != usize::MAX && child_count > 0 {
                let popped_dict = self
                    .inner
                    .get_object_mut(item_ids[popped_idx])?
                    .as_dict_mut()?;
                if let Some(first) = first_child {
                    popped_dict.set("First", Object::Reference(item_ids[first]));
                }
                if let Some(last) = last_child {
                    popped_dict.set("Last", Object::Reference(item_ids[last]));
                }
                popped_dict.set("Count", Object::Integer(child_count as i64));
            }
        }

        // Write /Outlines root. Collect top-level items to link as root's direct children.
        let top_level_items: Vec<usize> = (0..n).filter(|i| levels[*i] == 1).collect();
        if !top_level_items.is_empty() {
            let first_top = top_level_items[0];
            let last_top = top_level_items[top_level_items.len() - 1];

            // The root /Count includes ALL items (both top-level and nested).
            // Per PDF spec, this is the number of outline items and their descendants visible when expanded.
            let new_count = n as i64;

            if let Some(oid) = existing_outline_id {
                let root_d = self.inner.get_object_mut(oid)?.as_dict_mut()?;
                root_d.set("First", Object::Reference(item_ids[first_top]));
                root_d.set("Last", Object::Reference(item_ids[last_top]));
                let existing_count = root_d.get(b"Count").and_then(|o| o.as_i64()).unwrap_or(0);
                root_d.set("Count", Object::Integer(existing_count + new_count));
            } else {
                let mut root_dict = Dictionary::new();
                root_dict.set("Type", Object::Name(b"Outlines".to_vec()));
                root_dict.set("First", Object::Reference(item_ids[first_top]));
                root_dict.set("Last", Object::Reference(item_ids[last_top]));
                root_dict.set("Count", Object::Integer(new_count));
                self.inner
                    .objects
                    .insert(outline_root_id, Object::Dictionary(root_dict));

                let catalog = self.inner.get_object_mut(root_ref)?.as_dict_mut()?;
                catalog.set("Outlines", Object::Reference(outline_root_id));
            }
        }

        Ok(())
    }

    /// Build a flat outline tree (backward compatibility when all levels == 0).
    pub(super) fn build_outlines_flat(
        &mut self,
        page_ids: std::collections::BTreeMap<u32, ObjectId>,
        bookmarks: Vec<PendingBookmark>,
        n: usize,
    ) -> Result<()> {
        let item_ids: Vec<ObjectId> = (0..n).map(|_| self.inner.new_object_id()).collect();

        let root_ref = self.inner.trailer.get(b"Root")?.as_reference()?;
        let existing_outline_id: Option<ObjectId> = self
            .inner
            .get_object(root_ref)?
            .as_dict()?
            .get(b"Outlines")
            .and_then(|o| o.as_reference())
            .ok();

        let (outline_root_id, prev_last_opt, existing_count) = match existing_outline_id {
            Some(oid) => {
                let root_d = self.inner.get_object(oid)?.as_dict()?;
                let last_id = root_d.get(b"Last")?.as_reference().ok();
                let count = root_d.get(b"Count").and_then(|o| o.as_i64()).unwrap_or(0);
                (oid, last_id, count)
            }
            None => (self.inner.new_object_id(), None, 0),
        };

        for (i, bm) in bookmarks.iter().enumerate() {
            let page_id = page_ids
                .get(&bm.page)
                .copied()
                .ok_or(Error::PageNotFound(bm.page))?;

            let mut d = Dictionary::new();
            d.set("Title", pdf_text_string(&bm.title));
            d.set(
                "Dest",
                Object::Array(vec![
                    Object::Reference(page_id),
                    Object::Name(b"XYZ".to_vec()),
                    Object::Null,
                    crate::pdf_real(bm.y),
                    Object::Null,
                ]),
            );
            d.set("Parent", Object::Reference(outline_root_id));

            let prev_id = if i == 0 {
                prev_last_opt
            } else {
                Some(item_ids[i - 1])
            };
            if let Some(pid) = prev_id {
                d.set("Prev", Object::Reference(pid));
            }
            if i + 1 < n {
                d.set("Next", Object::Reference(item_ids[i + 1]));
            }
            self.inner
                .objects
                .insert(item_ids[i], Object::Dictionary(d));
        }

        let new_total = existing_count + n as i64;

        if let Some(oid) = existing_outline_id {
            if let Some(old_last) = prev_last_opt {
                self.inner
                    .get_object_mut(old_last)?
                    .as_dict_mut()?
                    .set("Next", Object::Reference(item_ids[0]));
            }
            let root_d = self.inner.get_object_mut(oid)?.as_dict_mut()?;
            root_d.set("Last", Object::Reference(item_ids[n - 1]));
            root_d.set("Count", Object::Integer(new_total));
        } else {
            let mut root_dict = Dictionary::new();
            root_dict.set("Type", Object::Name(b"Outlines".to_vec()));
            root_dict.set("First", Object::Reference(item_ids[0]));
            root_dict.set("Last", Object::Reference(item_ids[n - 1]));
            root_dict.set("Count", Object::Integer(new_total));
            self.inner
                .objects
                .insert(outline_root_id, Object::Dictionary(root_dict));

            let catalog = self.inner.get_object_mut(root_ref)?.as_dict_mut()?;
            catalog.set("Outlines", Object::Reference(outline_root_id));
        }

        Ok(())
    }
}
