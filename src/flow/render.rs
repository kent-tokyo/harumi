//! Finishing the document.

use super::*;

impl FlowDocument {
    /// Finalizes the document and returns the PDF as a byte vector.
    ///
    /// Headers, footers, and bookmarks accumulated during content-push calls are
    /// written to the document at this point.
    pub fn render(mut self) -> Result<Vec<u8>> {
        let total_pages = self.inner.page_count();
        let body_font = self.body_font;

        // Parse the face once for text-width measurement in header/footer.
        let font_bytes_owned = self.body_font_bytes.clone();
        let face: Option<Face<'_>> = Face::parse(&font_bytes_owned, 0).ok();

        for pg in 1..=total_pages {
            let (header, footer, margins) = self
                .page_templates
                .get(pg as usize - 1)
                .cloned()
                .unwrap_or((
                    self.options.header.clone(),
                    self.options.footer.clone(),
                    self.options.margins,
                ));
            if let Some(ref hdr) = header {
                render_hf_on_page(
                    &mut self.inner,
                    pg,
                    hdr,
                    total_pages,
                    true,
                    body_font,
                    self.options.page_size,
                    margins,
                    face.as_ref(),
                )?;
            }
            if let Some(ref ftr) = footer {
                render_hf_on_page(
                    &mut self.inner,
                    pg,
                    ftr,
                    total_pages,
                    false,
                    body_font,
                    self.options.page_size,
                    margins,
                    face.as_ref(),
                )?;
            }
            if let Some(notes) = self.footnotes.get(pg as usize - 1)
                && !notes.is_empty()
            {
                render_footnotes_on_page(
                    &mut self.inner,
                    pg,
                    notes,
                    self.options.page_size,
                    margins,
                    header.as_ref(),
                    footer.as_ref(),
                    body_font,
                    self.options.body_font_size,
                )?;
            }
        }

        // Register bookmarks gathered from push_heading.
        for (title, page, y, level) in self.outline_entries.drain(..) {
            self.inner.add_outline_item(&title, page, y, level)?;
        }

        self.inner.save_to_bytes()
    }
}
