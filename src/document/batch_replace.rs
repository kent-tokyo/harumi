//! Document-wide text replacement.

use super::types::Document;
use crate::error::{Error, Result};

impl Document {
    /// Atomically replaces multiple text pairs on a single page, preserving the existing font.
    ///
    /// Validates all text pairs before queuing any replacements. If any pair fails
    /// validation, **no replacements are queued** and an error is returned. This
    /// atomic behavior is more robust than manually calling
    /// [`PageHandle::replace_text_preserve_font`](crate::PageHandle::replace_text_preserve_font) in a loop, which would queue
    /// replacements incrementally.
    ///
    /// Returns the total number of text matches found across all pairs.
    ///
    /// # Performance Note
    /// This method scans the page content twice: once during validation, once during
    /// replacement. This two-phase approach ensures atomicity (all-or-nothing semantics)
    /// but at the cost of redundant parsing. For single replacements, prefer
    /// [`PageHandle::replace_text_preserve_font`](crate::PageHandle::replace_text_preserve_font) directly.
    ///
    /// # Arguments
    /// * `page` — 1-indexed page number
    /// * `pairs` — slice of `(&str, &str)` tuples where the first string is the
    ///   text to find and the second is the replacement text
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if the page does not exist, or
    /// [`Error::FontCharNotMapped`] if any replacement text contains characters
    /// absent from the page's font. **No replacements are queued if validation fails.**
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// # let mut doc = Document::from_file("example.pdf")?;
    /// let pairs = vec![
    ///     ("Hello", "こんにちは"),
    ///     ("World", "世界"),
    /// ];
    /// let count = doc.batch_replace_text_preserve_font(1, &pairs)?;
    /// println!("Replaced {} total matches", count);
    /// # Ok(())
    /// # }
    /// ```
    pub fn batch_replace_text_preserve_font(
        &mut self,
        page: u32,
        pairs: &[(&str, &str)],
    ) -> Result<usize> {
        // SECURITY: Check finalized state before any operations.
        self.ensure_not_finalized("batch_replace_text_preserve_font called after save()")?;

        // Validate page exists once, upfront.
        let page_id = self
            .inner
            .get_pages()
            .get(&page)
            .copied()
            .ok_or(Error::PageNotFound(page))?;

        // Validation phase: check all pairs before queuing any.
        // Borrow self.inner immutably to validate.
        let mut pair_counts = Vec::with_capacity(pairs.len());
        let mut seen_old_texts = std::collections::HashSet::new();

        for &(old_text, new_text) in pairs {
            // SECURITY: Prevent double-counting with duplicate old_text.
            // Each search text can only be replaced once per batch.
            if !seen_old_texts.insert(old_text) {
                return Err(Error::InvalidInput(format!(
                    "duplicate search text in batch: '{}'",
                    old_text
                )));
            }

            let count = crate::replace::count_matches_in_page(
                &self.inner,
                page_id,
                old_text,
                Some(new_text),
            )?;
            pair_counts.push(count);
        }

        // Execution phase: all pairs are validated; now queue replacements.
        // Release the immutable borrow of self.inner before acquiring mutable borrow of page_handle.
        let mut page_handle = self.page(page)?;
        let mut total_count: usize = 0;

        for (count, &(old_text, new_text)) in pair_counts.iter().zip(pairs) {
            page_handle.replace_text_preserve_font(old_text, new_text)?;
            total_count = total_count.saturating_add(*count);
        }

        Ok(total_count)
    }
}
