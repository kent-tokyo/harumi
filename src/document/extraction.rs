//! Reading text, images and rules from pages.

use super::types::Document;
use super::*;
use crate::error::{Error, Result};

impl Document {
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    pub fn extract_text_runs(&self, page: u32) -> Result<Vec<crate::extract::TextFragment>> {
        let all_pages = self.inner.get_pages();
        let page_id = all_pages
            .get(&page)
            .copied()
            .ok_or(Error::PageNotFound(page))?;
        crate::extract::extract_text_runs_from_page(&self.inner, page_id)
    }

    /// Extracts one [`TextChar`](crate::TextChar) per glyph of a page
    /// (1-based), each with its own origin, advance and box, for
    /// text-selection layers and precise search highlights.
    ///
    /// Boxes are in the same page-local space as
    /// [`extract_text_runs`](Document::extract_text_runs) and follow the PDF
    /// text model glyph by glyph (font widths, `Tc`, `Tw`, `Tz`, `TJ`, `Ts`,
    /// vertical `/W2` metrics). Each glyph's `fragment` is the index of the
    /// run it belongs to in `extract_text_runs(page)`. Glyphs whose code has
    /// no Unicode mapping are skipped but still advance the position.
    ///
    /// ```
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = harumi::Document::new((595.0, 842.0))?;
    /// let font = doc.embed_font(include_bytes!("../../tests/fixtures/NotoSansJP-Regular.ttf"))?;
    /// doc.page(1)?.add_text("Hi 日本", font, [72.0, 700.0], 12.0, [0.0, 0.0, 0.0])?;
    /// let doc = harumi::Document::from_bytes(&doc.save_to_bytes()?)?;
    ///
    /// let chars = doc.extract_text_chars(1)?;
    /// let text: String = chars.iter().map(|c| c.text.as_str()).collect();
    /// assert_eq!(text, "Hi 日本");
    /// assert!(chars.windows(2).all(|w| w[0].bbox[0] < w[1].bbox[0]));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    pub fn extract_text_chars(&self, page: u32) -> Result<Vec<crate::extract::TextChar>> {
        let page_id = self
            .inner
            .get_pages()
            .get(&page)
            .copied()
            .ok_or(Error::PageNotFound(page))?;
        crate::extract::extract_text_chars_from_page(&self.inner, page_id)
    }

    /// Size `(width, height)` in points of a page (1-based) as displayed:
    /// its CropBox (or MediaBox) scaled by `/UserUnit`, with width and
    /// height swapped for `/Rotate` 90 or 270. This is the page-local space
    /// of text extraction and [`links`](Document::links).
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    pub fn page_size(&self, page: u32) -> Result<(f32, f32)> {
        let page_id = self
            .inner
            .get_pages()
            .get(&page)
            .copied()
            .ok_or(Error::PageNotFound(page))?;
        let g = crate::extract::page_geometry(&self.inner, page_id);
        let [x0, y0, x1, y1] = g.crop_box;
        let (w, h) = ((x1 - x0).abs() * g.user_unit, (y1 - y0).abs() * g.user_unit);
        Ok(if g.rotate.rem_euclid(180) == 90 {
            (h, w)
        } else {
            (w, h)
        })
    }

    /// Like [`extract_text_runs`](Document::extract_text_runs) but also returns
    /// [`ExtractionWarning`](crate::ExtractionWarning)s for content streams or Form XObjects
    /// that could not be decompressed.
    ///
    /// A non-empty warning list typically means some text was extracted from a raw
    /// (undecompressed) fallback and may be incomplete.  Use it to diagnose why a
    /// page returns fewer fragments than expected (e.g. AES-256 encrypted PDFs).
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    pub fn extract_text_runs_verbose(
        &self,
        page: u32,
    ) -> Result<(
        Vec<crate::extract::TextFragment>,
        Vec<crate::extract::ExtractionWarning>,
    )> {
        let all_pages = self.inner.get_pages();
        let page_id = all_pages
            .get(&page)
            .copied()
            .ok_or(Error::PageNotFound(page))?;
        crate::extract::extract_text_runs_from_page_verbose(&self.inner, page_id)
    }

    /// Extracts the decoded text from a single page as a plain string.
    ///
    /// This is a convenience wrapper over [`extract_text_runs`](Document::extract_text_runs).
    /// The text is returned in content-stream order, concatenated without adding spacing.
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    pub fn extract_text(&self, page: u32) -> Result<String> {
        let fragments = self.extract_text_runs(page)?;
        Ok(fragments
            .into_iter()
            .map(|frag| frag.text)
            .collect::<Vec<_>>()
            .join(""))
    }

    /// Extracts text runs from all pages, returning a flat vector of
    /// `(page_number, TextFragment)` tuples.
    ///
    /// Pages are numbered starting from 1. This is a convenience method
    /// combining the results of [`extract_text_runs`](Document::extract_text_runs)
    /// across all pages in reading order.
    ///
    /// # Errors
    /// Returns an error if any page cannot be read.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// # let doc = Document::from_file("example.pdf")?;
    /// let all_runs = doc.extract_all_text_runs()?;
    /// for (page_num, fragment) in all_runs {
    ///     println!("Page {}: {} at ({}, {})", page_num, fragment.text, fragment.x, fragment.y);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn extract_all_text_runs(&self) -> Result<Vec<(u32, crate::extract::TextFragment)>> {
        // SECURITY: Prevent unbounded memory allocation from malicious PDFs.
        const MAX_PAGES_SAFE: u32 = 1_000_000;
        // Resolve the page tree once.  Calling `extract_text_runs` for every
        // page would rebuild lopdf's page map for every iteration.
        let page_ids = self.inner.get_pages();
        let page_count = page_ids.len() as u32;
        if page_count > MAX_PAGES_SAFE {
            return Err(Error::InvalidInput(format!(
                "PDF has {} pages, exceeds safe limit of {}",
                page_count, MAX_PAGES_SAFE
            )));
        }

        let page_count_usize = page_count as usize;
        let mut result = Vec::with_capacity(page_count_usize);
        for page_num in 1..=page_count {
            let page_id = page_ids
                .get(&page_num)
                .copied()
                .ok_or(Error::PageNotFound(page_num))?;
            let fragments = crate::extract::extract_text_runs_from_page(&self.inner, page_id)?;
            result.extend(fragments.into_iter().map(|frag| (page_num, frag)));
        }
        Ok(result)
    }

    /// Extracts text and page-local diagnostics from every page.
    ///
    /// Unlike [`extract_all_text_runs`](Document::extract_all_text_runs), this
    /// grouped form keeps warnings attached to the page that produced them and
    /// includes empty pages. It is intended for bulk readers and resumable ETL
    /// pipelines that need to persist page-level success and warning state.
    ///
    /// # Errors
    /// Returns an error if any page cannot be read or if the document exceeds
    /// the safe page-count limit used by bulk extraction.
    pub fn extract_all_text_runs_verbose(
        &self,
    ) -> Result<Vec<crate::document::PageTextExtraction>> {
        const MAX_PAGES_SAFE: u32 = 1_000_000;
        let page_count = self.page_count();
        if page_count > MAX_PAGES_SAFE {
            return Err(Error::InvalidInput(format!(
                "PDF has {} pages, exceeds safe limit of {}",
                page_count, MAX_PAGES_SAFE
            )));
        }

        if page_count == 0 {
            return Ok(Vec::new());
        }
        self.extract_text_runs_verbose_page_range(1, page_count)
    }

    /// Extracts a bounded page range with page-local diagnostics.
    ///
    /// `start_page` and `end_page` are inclusive and 1-based. Callers can
    /// resume after a failed batch by advancing `start_page`; no pages outside
    /// the requested range are read.
    pub fn extract_text_runs_verbose_page_range(
        &self,
        start_page: u32,
        end_page: u32,
    ) -> Result<Vec<crate::document::PageTextExtraction>> {
        const MAX_PAGES_SAFE: u32 = 1_000_000;
        let page_count = self.page_count();
        if page_count > MAX_PAGES_SAFE {
            return Err(Error::InvalidInput(format!(
                "PDF has {} pages, exceeds safe limit of {}",
                page_count, MAX_PAGES_SAFE
            )));
        }
        if start_page == 0 || end_page == 0 || start_page > end_page || end_page > page_count {
            return Err(Error::InvalidInput(format!(
                "invalid page range {}..={} for {}-page PDF",
                start_page, end_page, page_count
            )));
        }

        let page_ids = self.inner.get_pages();
        Ok((start_page..=end_page)
            .map(|page| match page_ids.get(&page).copied() {
                Some(page_id) => {
                    match crate::extract::extract_text_runs_from_page_verbose(&self.inner, page_id)
                    {
                        Ok((runs, warnings)) => crate::document::PageTextExtraction {
                            page,
                            runs,
                            warnings,
                            error: None,
                        },
                        Err(error) => crate::document::PageTextExtraction {
                            page,
                            runs: Vec::new(),
                            warnings: Vec::new(),
                            error: Some(error.to_string()),
                        },
                    }
                }
                None => crate::document::PageTextExtraction {
                    page,
                    runs: Vec::new(),
                    warnings: Vec::new(),
                    error: Some(Error::PageNotFound(page).to_string()),
                },
            })
            .collect())
    }

    /// Streams verbose extraction in bounded page batches.
    ///
    /// The callback receives a borrowed batch and may persist or transform it
    /// before the next batch is extracted. Returning an error stops immediately, so a
    /// caller can record the last successful page and resume with
    /// [`extract_text_runs_verbose_page_range`](Document::extract_text_runs_verbose_page_range).
    /// Page failures are recorded in the page's `error` field and do not abort
    /// the remaining pages.
    pub fn for_each_text_runs_verbose_batch<F>(
        &self,
        start_page: u32,
        end_page: u32,
        batch_size: usize,
        mut callback: F,
    ) -> Result<()>
    where
        F: FnMut(&[crate::document::PageTextExtraction]) -> Result<()>,
    {
        if batch_size == 0 {
            return Err(Error::InvalidInput(
                "batch_size must be greater than zero".into(),
            ));
        }

        let page_ids = self.inner.get_pages();
        let page_count = page_ids.len() as u32;
        if start_page == 0 || end_page == 0 || start_page > end_page || end_page > page_count {
            return Err(Error::InvalidInput(format!(
                "invalid page range {}..={} for {}-page PDF",
                start_page, end_page, page_count
            )));
        }

        let mut batch = Vec::with_capacity(batch_size);
        for page in start_page..=end_page {
            let extraction = match page_ids.get(&page).copied() {
                Some(page_id) => {
                    match crate::extract::extract_text_runs_from_page_verbose(&self.inner, page_id)
                    {
                        Ok((runs, warnings)) => crate::document::PageTextExtraction {
                            page,
                            runs,
                            warnings,
                            error: None,
                        },
                        Err(error) => crate::document::PageTextExtraction {
                            page,
                            runs: Vec::new(),
                            warnings: Vec::new(),
                            error: Some(error.to_string()),
                        },
                    }
                }
                None => crate::document::PageTextExtraction {
                    page,
                    runs: Vec::new(),
                    warnings: Vec::new(),
                    error: Some(Error::PageNotFound(page).to_string()),
                },
            };
            batch.push(extraction);
            if batch.len() == batch_size {
                callback(&batch)?;
                batch.clear();
            }
        }
        if !batch.is_empty() {
            callback(&batch)?;
        }
        Ok(())
    }

    /// Extracts all page text and diagnostics as a versioned JSON envelope.
    ///
    /// The output has the shape `{ "schema": "harumi-extraction-v1", "pages": [...] }`.
    /// Each page record contains `page`, `fragments`, and `warnings`; empty pages
    /// are retained. This method requires the optional `json` feature.
    #[cfg(feature = "json")]
    pub fn extract_all_text_runs_json(&self) -> Result<String> {
        #[derive(serde::Serialize)]
        struct ExtractionEnvelope {
            schema: &'static str,
            pages: Vec<crate::document::PageTextExtraction>,
        }

        serde_json::to_string(&ExtractionEnvelope {
            schema: "harumi-extraction-v1",
            pages: self.extract_all_text_runs_verbose()?,
        })
        .map_err(|error| Error::InvalidInput(format!("JSON serialization failed: {error}")))
    }

    /// Extracts the largest raster image embedded on the given page (1-indexed).
    ///
    /// Designed for **scanned PDFs** where each page is a single Image XObject.
    /// JPEG (DCTDecode) images are returned as-is; other formats are decoded and
    /// re-encoded as PNG. When a page contains multiple images the one with the
    /// greatest `width × height` area is returned.
    ///
    /// This method does **not** rasterize the page — it only retrieves an already-embedded
    /// image. Text and vector pages will return [`Error::InvalidInput`].
    ///
    /// Requires the **`image`** feature.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// let doc = Document::from_file("scanned.pdf")?;
    /// let img = doc.extract_page_image(1)?;
    /// std::fs::write("page1.jpg", &img.bytes)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// - [`Error::PageNotFound`] if `page_number` is zero or exceeds the page count.
    /// - [`Error::InvalidInput`] if the page contains no Image XObject or the image
    ///   uses an unsupported filter (`CCITTFaxDecode`, `JBIG2Decode`, etc.).
    #[cfg(feature = "image")]
    pub fn extract_page_image(&self, page_number: u32) -> Result<crate::extract_image::PageImage> {
        let page_ids = self.inner.get_pages();
        let page_id = page_ids
            .get(&page_number)
            .copied()
            .ok_or(Error::PageNotFound(page_number))?;
        crate::extract_image::extract_largest_image_on_page(&self.inner, page_id)
    }

    /// Returns bounding boxes `[x, y, width, height]` in PDF points for every
    /// axis-aligned Image XObject on `page_number` (1-indexed).
    ///
    /// The coordinates use the PDF bottom-left origin.  Use the bounding boxes to
    /// detect image regions and avoid covering them with white rectangles during
    /// overlay translation.
    ///
    /// Returns an empty `Vec` for pages with no images, or when image placement
    /// uses a rotated/sheared matrix (uncommon in standard documents).
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page_number` is zero or exceeds page count.
    pub fn page_image_bboxes(&self, page_number: u32) -> Result<Vec<[f32; 4]>> {
        let page_ids = self.inner.get_pages();
        let page_id = page_ids
            .get(&page_number)
            .copied()
            .ok_or(Error::PageNotFound(page_number))?;
        Ok(crate::extract::extract_image_bboxes_from_page(
            &self.inner,
            page_id,
        ))
    }

    /// Extract ruling lines and table/box borders from a page's vector graphics.
    ///
    /// Analyses the raw content stream for stroked line segments and thin filled
    /// rectangles (`re` operators where `min(width, height) ≤ 3 pt`), which are the
    /// two most common forms for table and section borders in business PDFs.
    ///
    /// The current transformation matrix (`cm`, `q`/`Q`) is tracked so rules drawn in
    /// scaled/translated coordinates are returned in page (MediaBox) coordinates.
    ///
    /// **Limitation**: rules drawn exclusively inside Form XObjects are not returned.
    ///
    /// # Errors
    /// - [`Error::PageNotFound`] if `page_number` is zero or exceeds the page count.
    pub fn extract_vector_rules(&self, page_number: u32) -> Result<Vec<crate::VectorRule>> {
        let page_ids = self.inner.get_pages();
        let page_id = page_ids
            .get(&page_number)
            .copied()
            .ok_or(Error::PageNotFound(page_number))?;
        let media_box = helpers::inherited_media_box_raw(&self.inner, page_id);
        let page_height = media_box[3] - media_box[1];
        let content_streams = crate::extract::page_content_streams(&self.inner, page_id);
        let rules = content_streams
            .iter()
            .flat_map(|c| crate::extract::extract_vector_rules(c, page_height))
            .collect();
        Ok(rules)
    }

    /// Extracts all raster images embedded on the given page (1-indexed).
    ///
    /// Designed for **scanned PDFs** where a page may contain multiple Image XObjects.
    /// JPEG (DCTDecode) images are returned as-is; other formats are decoded and
    /// re-encoded as PNG. The returned vector preserves the order of XObjects in
    /// the page's `/Resources /XObject` dictionary.
    ///
    /// This method does **not** rasterize the page — it only retrieves already-embedded
    /// images. Text and vector pages will return [`Error::InvalidInput`].
    ///
    /// Requires the **`image`** feature.
    ///
    /// # Example
    /// ```no_run
    /// # use harumi::Document;
    /// # fn main() -> harumi::Result<()> {
    /// let doc = Document::from_file("scanned.pdf")?;
    /// let images = doc.extract_page_images(1)?;
    /// for (i, img) in images.iter().enumerate() {
    ///     std::fs::write(format!("page1_image{}.png", i), &img.bytes)?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// - [`Error::PageNotFound`] if `page_number` is zero or exceeds the page count.
    /// - [`Error::InvalidInput`] if the page contains no Image XObject or all images
    ///   fail extraction (due to unsupported filters like `CCITTFaxDecode`).
    #[cfg(feature = "image")]
    pub fn extract_page_images(
        &self,
        page_number: u32,
    ) -> Result<Vec<crate::extract_image::PageImage>> {
        let page_ids = self.inner.get_pages();
        let page_id = page_ids
            .get(&page_number)
            .copied()
            .ok_or(Error::PageNotFound(page_number))?;
        crate::extract_image::extract_all_images_on_page(&self.inner, page_id)
    }
}
