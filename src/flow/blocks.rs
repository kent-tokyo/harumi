//! Headings, paragraphs, lists, figures and other text blocks.

use super::*;

impl FlowDocument {
    /// Appends a heading at the given level (1–6) to the document.
    ///
    /// The heading is kept on a single page whenever it fits. Font size is scaled
    /// by [`FlowOptions::heading_size_scale`] relative to the body font size.
    pub fn push_heading(&mut self, text: &str, level: u8) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }

        let level = level.clamp(1, 6) as usize;
        let font_size = self.options.body_font_size * self.options.heading_size_scale[level - 1];
        let geometry = self.geometry();
        let line_h = geometry.line_height(font_size);
        // Own the selected bytes across `ensure_space`, which mutates the
        // document and may switch the active page template.
        let font_bytes = self
            .heading_font_bytes
            .clone()
            .unwrap_or_else(|| self.body_font_bytes.clone());
        let mut lines = self.measure_lines(text, font_size, geometry.content_width(), &font_bytes);

        // Keep pre-heading spacing + the full block together on one page when it fits.
        // An unusually tall heading still needs to be split rather than overflowing
        // below the page when its wrapped text exceeds the content area.
        // Compute spacing BEFORE ensure_space so that the heading is not orphaned at the
        // bottom of a page with only its spacing above it.
        let block_h = lines.len() as f32 * line_h;
        let pre_spacing = if self.content_y > 0.0 {
            self.options.paragraph_spacing * 1.5
        } else {
            0.0
        };
        let keep_together = pre_spacing + block_h <= geometry.content_height() + 0.1;
        let keep_with_next = self.options.keep_headings_with_next
            && keep_together
            && pre_spacing + block_h + line_h <= geometry.content_height() + 0.1;
        let page_before_ensure = self.current_page;
        if keep_with_next {
            self.ensure_space(pre_spacing + block_h + line_h)?;
        } else if keep_together {
            self.ensure_space(pre_spacing + block_h)?;
        } else {
            self.ensure_space(pre_spacing + line_h)?;
        }
        // After a potential page break content_y resets to 0; only add spacing when still
        // on the same page (content_y > 0 means we didn't just start a fresh page).
        if self.content_y > 0.0 {
            self.content_y += pre_spacing;
        }

        // A first/odd/even template may change the available body width when
        // ensure_space moves the heading to another page. Re-measure there so
        // both line placement and the bookmark anchor use the same geometry.
        let geometry = self.geometry();
        if self.current_page != page_before_ensure {
            lines = self.measure_lines(text, font_size, geometry.content_width(), &font_bytes);
        }

        // Record a bookmark anchored at the top of this heading block (before rendering).
        if self.options.auto_bookmarks {
            let bm_y = geometry.top_y(self.content_y);
            let bm_page = self.current_page;
            self.outline_entries
                .push((text.to_owned(), bm_page, bm_y, level as u8));
        }

        let x = self.active_margins.left;
        let font = self.heading_font.unwrap_or(self.body_font);
        for line in &lines {
            self.ensure_space(line_h)?;
            let current_page = self.current_page;
            let y = geometry.baseline_y(self.content_y, font_size);
            self.inner.page(current_page)?.add_text(
                line,
                font,
                [x, y],
                font_size,
                [0.0, 0.0, 0.0],
            )?;
            self.content_y += line_h;
        }

        self.content_y += self.options.paragraph_spacing;
        Ok(())
    }

    /// Adds a named bookmark at the current flow position.
    ///
    /// The bookmark is resolved to the current page and PDF Y coordinate when
    /// called, after any pagination performed by the preceding block. This is
    /// useful for generated tables of contents or application-defined anchors.
    /// `level` is clamped to the supported outline range `1..=6`.
    pub fn push_bookmark(&mut self, title: &str, level: u8) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err(crate::Error::InvalidInput(
                "bookmark title must not be empty".into(),
            ));
        }
        let geometry = self.geometry();
        self.outline_entries.push((
            title.to_owned(),
            self.current_page,
            geometry.top_y(self.content_y),
            level.clamp(1, 6),
        ));
        Ok(())
    }

    /// Reserves page space for a numbered footnote and queues it for rendering
    /// at the bottom of the current page.
    ///
    /// The returned number can be used by the caller as a reference marker in
    /// body text. The footnote is deliberately attached to the current page;
    /// adding one after the body has consumed its available space returns an
    /// error instead of allowing overlap. Automatic reference insertion and
    /// endnotes remain outside this contract.
    pub fn push_footnote(&mut self, text: &str) -> Result<u32> {
        let text = text.trim();
        if text.is_empty() {
            return Err(crate::Error::InvalidInput(
                "footnote text must not be empty".into(),
            ));
        }
        let geometry = self.geometry();
        let number = self
            .footnotes
            .iter()
            .map(Vec::len)
            .sum::<usize>()
            .saturating_add(1) as u32;
        let prefixed = format!("[{number}] {text}");
        let layout = self.measure_paragraph(
            &prefixed,
            self.options.body_font_size,
            geometry.content_width(),
            &self.body_font_bytes,
        );
        let extra = layout.lines.len() as f32 * layout.line_height + 6.0;
        if self.content_y + extra > geometry.content_height() + 0.1 {
            return Err(crate::Error::InvalidInput(
                "footnote reservation would overlap body content".into(),
            ));
        }
        let page_index = self.current_page.saturating_sub(1) as usize;
        self.footnotes
            .get_mut(page_index)
            .ok_or_else(|| crate::Error::InvalidInput("current footnote page is missing".into()))?
            .push(FootnoteEntry {
                lines: layout.lines,
            });
        self.footnote_reserves[page_index] += extra;
        Ok(number)
    }

    /// Appends a generated table of contents for bookmarks collected so far.
    ///
    /// The TOC is emitted on a new trailing page when the current page already
    /// has content, so destinations recorded for preceding blocks remain
    /// stable. Call this after pushing the document body; bookmarks added
    /// later are intentionally not included in this snapshot.
    pub fn push_table_of_contents(&mut self, title: &str) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err(crate::Error::InvalidInput(
                "table of contents title must not be empty".into(),
            ));
        }
        let entries = self.outline_entries.clone();
        if entries.is_empty() {
            return Ok(());
        }
        if self.content_y > 0.0 {
            self.push_page_break()?;
        }
        self.push_heading(title, 1)?;
        for (entry_title, page, _y, level) in entries {
            let indent = "  ".repeat(level.saturating_sub(1) as usize);
            self.push_paragraph(&format!("{indent}{entry_title} ...... {page}"))?;
        }
        Ok(())
    }

    /// Appends a centered raster figure as a flow block.
    ///
    /// `width` and `height` are PDF points. PNG and JPEG bytes are accepted.
    /// When [`FlowOptions::keep_figures_with_next`] is enabled, the figure is
    /// moved to the next page if reserving one following body line would
    /// otherwise split the figure from its context.
    pub fn push_figure(&mut self, image_bytes: &[u8], width: f32, height: f32) -> Result<()> {
        if image_bytes.is_empty() {
            return Err(crate::Error::InvalidInput(
                "figure image bytes must not be empty".into(),
            ));
        }
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err(crate::Error::InvalidInput(
                "figure dimensions must be finite and positive".into(),
            ));
        }

        let geometry = self.geometry();
        if width > geometry.content_width() + 0.1 {
            return Err(crate::Error::InvalidInput(
                "figure width exceeds the flow content width".into(),
            ));
        }
        if height > geometry.content_height() + 0.1 {
            return Err(crate::Error::InvalidInput(
                "figure height exceeds the flow content height".into(),
            ));
        }

        let pre_spacing = if self.content_y > 0.0 {
            self.options.paragraph_spacing
        } else {
            0.0
        };
        let following_line = geometry.line_height(self.options.body_font_size);
        let keep_with_next = self.options.keep_figures_with_next;
        let reservation = if keep_with_next { following_line } else { 0.0 };
        let required = pre_spacing + height + self.options.paragraph_spacing + reservation;
        if required <= geometry.content_height() + 0.1 {
            self.ensure_space(required)?;
        } else {
            self.ensure_space(pre_spacing + height + self.options.paragraph_spacing)?;
        }
        let geometry = self.geometry();
        if self.content_y > 0.0 {
            self.content_y += pre_spacing;
        }

        let x = self.active_margins.left + (geometry.content_width() - width) * 0.5;
        let y = geometry.top_y(self.content_y) - height;
        self.inner
            .page(self.current_page)?
            .add_image(image_bytes, [x, y, width, height])?;
        self.content_y += height + self.options.paragraph_spacing;
        Ok(())
    }

    /// Appends a body-text paragraph to the document, with automatic word wrapping.
    ///
    /// CJK text breaks at any character; Latin text breaks at word boundaries.
    /// Newlines (`\n`) in `text` produce explicit line breaks.
    pub fn push_paragraph(&mut self, text: &str) -> Result<()> {
        self.push_paragraph_with_spacing(text, self.options.paragraph_spacing)
    }

    /// Appends a paragraph as one block when it fits on a single page.
    ///
    /// If the paragraph is taller than one page, normal line pagination is
    /// retained. This is an opt-in convenience for report sections that should
    /// not start at the bottom of a page when the complete paragraph fits.
    pub fn push_paragraph_keep_together(&mut self, text: &str) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        let geometry = self.geometry();
        let layout = self.measure_paragraph(
            text,
            self.options.body_font_size,
            geometry.content_width(),
            &self.body_font_bytes,
        );
        let total_height =
            layout.lines.len().max(1) as f32 * layout.line_height + self.options.paragraph_spacing;
        let pre_spacing = if self.content_y > 0.0 {
            self.options.paragraph_spacing
        } else {
            0.0
        };
        if total_height + pre_spacing <= geometry.content_height() + 0.1 {
            self.ensure_space(total_height + pre_spacing)?;
        }
        self.push_paragraph(text)
    }

    /// Appends a body-text paragraph with explicit trailing spacing in points.
    ///
    /// This overrides [`FlowOptions::paragraph_spacing`] for this paragraph only.
    /// The value must be finite and non-negative.
    pub fn push_paragraph_with_spacing(&mut self, text: &str, spacing: f32) -> Result<()> {
        if !spacing.is_finite() || spacing < 0.0 {
            return Err(crate::Error::InvalidInput(
                "paragraph spacing must be finite and non-negative".into(),
            ));
        }
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }

        let font_size = self.options.body_font_size;
        let mut geometry = self.geometry();
        let mut layout = self.measure_paragraph(
            text,
            font_size,
            geometry.content_width(),
            &self.body_font_bytes,
        );
        let mut line_h = layout.line_height;

        // Keep a configurable minimum number of lines together. This prevents a
        // paragraph from leaving a short orphan at the bottom of a page.
        let keep_lines = self
            .options
            .paragraph_min_lines
            .max(1)
            .min(layout.lines.len());
        let page_before_keep = self.current_page;
        if layout.lines.len() >= keep_lines && self.content_y > 0.0 {
            self.ensure_space(line_h * keep_lines as f32)?;
        }

        if self.current_page != page_before_keep {
            geometry = self.geometry();
            layout = self.measure_paragraph(
                text,
                font_size,
                geometry.content_width(),
                &self.body_font_bytes,
            );
            line_h = layout.line_height;
        }

        for (line_index, line) in layout.lines.iter().enumerate() {
            let remaining = layout.lines.len() - line_index;
            if line_index > 0
                && remaining <= keep_lines
                && self.content_y > 0.0
                && self.content_y + remaining as f32 * line_h > geometry.content_height() + 0.1
            {
                self.push_page_break()?;
                geometry = self.geometry();
            }
            let page_before_line = self.current_page;
            self.ensure_space(line_h)?;
            if self.current_page != page_before_line {
                geometry = self.geometry();
            }
            let current_page = self.current_page;
            let y = geometry.baseline_y(self.content_y, font_size);
            let x = self.body_text_x(line, font_size);
            self.add_body_text_with_fallback(current_page, line, [x, y], font_size)?;
            self.content_y += line_h;
        }

        self.content_y += spacing;
        Ok(())
    }

    /// Appends a paragraph with mixed inline styling (bold, italic, color) to the document.
    ///
    /// Each [`InlineSpan`] runs inline on the same line as the previous one. Word wrapping
    /// is performed across the full concatenated text so visual line breaks are natural.
    ///
    /// # Example
    /// ```no_run
    /// # #[cfg(feature = "flow")]
    /// # fn main() -> harumi::Result<()> {
    /// use harumi::{FlowDocument, FlowOptions, InlineSpan};
    /// let font = include_bytes!("../../tests/fixtures/NotoSansJP-Regular.ttf");
    /// let mut doc = FlowDocument::new(font.as_ref(), FlowOptions::default())?;
    /// doc.push_paragraph_styled(&[
    ///     InlineSpan::plain("Normal "),
    ///     InlineSpan::bold("bold "),
    ///     InlineSpan::colored("red", [0.8, 0.0, 0.0]),
    /// ])?;
    /// # Ok(()) }
    /// ```
    pub fn push_paragraph_styled(&mut self, spans: &[InlineSpan]) -> Result<()> {
        let alignment = self.options.body_alignment;
        self.push_paragraph_styled_with_spacing_and_alignment(
            spans,
            alignment,
            self.options.paragraph_spacing,
            false,
        )
    }

    /// Appends a styled paragraph with explicit trailing spacing in points.
    ///
    /// This overrides [`FlowOptions::paragraph_spacing`] for this paragraph only.
    /// The value must be finite and non-negative.
    pub fn push_paragraph_styled_with_spacing(
        &mut self,
        spans: &[InlineSpan],
        spacing: f32,
    ) -> Result<()> {
        self.push_paragraph_styled_with_spacing_and_alignment(
            spans,
            self.options.body_alignment,
            spacing,
            false,
        )
    }

    /// Appends a styled paragraph using an explicit horizontal alignment.
    pub fn push_paragraph_styled_with_alignment(
        &mut self,
        spans: &[InlineSpan],
        alignment: FlowTextAlignment,
    ) -> Result<()> {
        self.push_paragraph_styled_with_spacing_and_alignment(
            spans,
            alignment,
            self.options.paragraph_spacing,
            false,
        )
    }

    #[cfg(feature = "html")]
    pub(crate) fn push_paragraph_styled_keep_together_with_alignment(
        &mut self,
        spans: &[InlineSpan],
        alignment: FlowTextAlignment,
    ) -> Result<()> {
        self.push_paragraph_styled_with_spacing_and_alignment(
            spans,
            alignment,
            self.options.paragraph_spacing,
            true,
        )
    }

    pub(super) fn push_paragraph_styled_with_spacing_and_alignment(
        &mut self,
        spans: &[InlineSpan],
        alignment: FlowTextAlignment,
        spacing: f32,
        keep_together: bool,
    ) -> Result<()> {
        if !spacing.is_finite() || spacing < 0.0 {
            return Err(crate::Error::InvalidInput(
                "paragraph spacing must be finite and non-negative".into(),
            ));
        }
        let non_empty: Vec<&InlineSpan> = spans.iter().filter(|s| !s.text.is_empty()).collect();
        if non_empty.is_empty() {
            return Ok(());
        }

        let font_size = self.options.body_font_size;
        let mut geometry = self.geometry();
        let mut line_h = geometry.line_height(font_size);
        let content_w = geometry.content_width();
        // Clone font bytes so the borrow doesn't conflict with ensure_space's &mut self.
        let font_bytes_owned = self.body_font_bytes.clone();
        let face: Option<Face<'_>> = Face::parse(&font_bytes_owned, 0).ok();
        let fallback_bytes_owned = self.fallback_font_bytes.clone().unwrap_or_default();
        let fallback_face: Option<Face<'_>> = Face::parse(&fallback_bytes_owned, 0).ok();
        let font = self.body_font;

        // Build flat (char, span_index) list.
        let mut char_spans: Vec<(char, usize)> = Vec::new();
        for (i, span) in non_empty.iter().enumerate() {
            for ch in span.text.chars() {
                char_spans.push((ch, i));
            }
        }

        // Wrap the full text.
        let full_text: String = char_spans.iter().map(|(ch, _)| ch).collect();
        let mut line_strings = self
            .measure_paragraph(&full_text, font_size, content_w, &font_bytes_owned)
            .lines;

        let keep_lines = self
            .options
            .paragraph_min_lines
            .max(1)
            .min(line_strings.len());
        let page_before_keep = self.current_page;
        let keep_height = line_strings.len() as f32 * line_h + spacing;
        if keep_together && self.content_y > 0.0 && keep_height <= geometry.content_height() + 0.1 {
            self.ensure_space(keep_height)?;
        } else if line_strings.len() >= keep_lines && self.content_y > 0.0 {
            self.ensure_space(line_h * keep_lines as f32)?;
        }
        if self.current_page != page_before_keep {
            geometry = self.geometry();
            line_h = geometry.line_height(font_size);
            line_strings = self
                .measure_paragraph(
                    &full_text,
                    font_size,
                    geometry.content_width(),
                    &font_bytes_owned,
                )
                .lines;
        }

        let mut char_cursor = 0usize; // position in char_spans

        for (line_index, line_str) in line_strings.iter().enumerate() {
            let line_len = line_str.chars().count();

            let remaining = line_strings.len() - line_index;
            if line_index > 0
                && remaining <= keep_lines
                && self.content_y > 0.0
                && self.content_y + remaining as f32 * line_h > geometry.content_height() + 0.1
            {
                self.push_page_break()?;
                geometry = self.geometry();
            }

            let page_before_line = self.current_page;
            self.ensure_space(line_h)?;
            if self.current_page != page_before_line {
                geometry = self.geometry();
            }
            let y = geometry.baseline_y(self.content_y, font_size);
            let mut x = self.body_text_x_with_alignment(line_str, font_size, alignment);
            let current_page = self.current_page;

            // Group consecutive chars with the same span style.
            let mut run_start = char_cursor;
            while run_start < char_cursor + line_len {
                let span_idx = char_spans[run_start].1;
                let mut run_end = run_start + 1;
                while run_end < char_cursor + line_len && char_spans[run_end].1 == span_idx {
                    run_end += 1;
                }

                let run_text: String = char_spans[run_start..run_end]
                    .iter()
                    .map(|(ch, _)| ch)
                    .collect();
                let span = non_empty[span_idx];

                for (font_run, use_fallback) in
                    split_missing_glyph_runs(&run_text, face.as_ref(), fallback_face.as_ref())
                {
                    let run_font = if use_fallback {
                        self.fallback_font.unwrap_or(font)
                    } else {
                        font
                    };
                    self.inner.page(current_page)?.add_text_styled(
                        &font_run,
                        run_font,
                        [x, y],
                        font_size,
                        span.color,
                        span.bold,
                        span.italic,
                    )?;

                    // Advance x using the same face that drew the run.
                    let run_face = if use_fallback {
                        fallback_face.as_ref()
                    } else {
                        face.as_ref()
                    };
                    if let Some(run_face) = run_face {
                        x += geometry.text_width(&font_run, run_face, font_size);
                    }
                }

                run_start = run_end;
            }

            // Advance char cursor, skipping any trailing space/newline consumed by wrapping.
            char_cursor += line_len;
            // Skip one space between lines if the full text has one at this position.
            if char_cursor < char_spans.len() {
                let next_ch = char_spans[char_cursor].0;
                if next_ch == ' ' || next_ch == '\n' {
                    char_cursor += 1;
                }
            }

            self.content_y += line_h;
        }

        self.content_y += spacing;
        Ok(())
    }

    /// Appends a bulleted or numbered list to the document.
    ///
    /// Each item is formatted as `"• text"` (unordered) or `"N. text"` (ordered).
    pub fn push_list(&mut self, items: &[&str], ordered: bool) -> Result<()> {
        for (i, item) in items.iter().enumerate() {
            let bullet = if ordered {
                format!("{}. {}", i + 1, item.trim())
            } else {
                format!("\u{2022} {}", item.trim()) // U+2022 BULLET
            };
            self.push_paragraph(&bullet)?;
        }
        Ok(())
    }

    /// Appends a code block with an optional background color to the document.
    ///
    /// If `options.code_font_bytes` is set, the code is rendered using that font;
    /// otherwise the body font is used. If `options.code_background` is set,
    /// a background rectangle is drawn behind the code at that color.
    ///
    /// Code blocks use monospace or fixed-width presentation via font selection only;
    /// no syntax highlighting is performed. Newlines in the text are preserved.
    pub fn push_code_block(&mut self, text: &str) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }

        let font_size = self.options.body_font_size;
        let geometry = self.geometry();
        let line_h = geometry.line_height(font_size);
        let font_bytes = self
            .code_font_bytes
            .as_deref()
            .unwrap_or(&self.body_font_bytes);
        let lines = self.measure_lines(text, font_size, geometry.content_width(), font_bytes);

        let block_h = lines.len() as f32 * line_h;
        let pre_spacing = if self.content_y > 0.0 {
            self.options.paragraph_spacing
        } else {
            0.0
        };
        // A code block may be taller than a page. Reserve the whole block only
        // when it fits; otherwise each line participates in normal pagination.
        let keep_together = pre_spacing + block_h <= geometry.content_height() + 0.1;
        if keep_together {
            self.ensure_space(pre_spacing + block_h)?;
        } else {
            self.ensure_space(pre_spacing + line_h)?;
        }
        if self.content_y > 0.0 {
            self.content_y += pre_spacing;
        }

        let x = self.active_margins.left;
        let font = self.code_font.unwrap_or(self.body_font);
        if keep_together && let Some(bg_color) = self.options.code_background {
            let right_x = self.options.page_size.0 - self.active_margins.right;
            let padding = 2.0;
            let y_top = geometry.top_y(self.content_y);
            self.inner.page(self.current_page)?.add_rect(
                [
                    x - padding,
                    y_top - block_h - padding,
                    right_x - x + 2.0 * padding,
                    block_h + 2.0 * padding,
                ],
                bg_color,
                1.0,
            )?;
        }

        // Render the text lines. For a split block, draw one background strip per
        // line so the background remains bounded to the page it occupies.
        for line in &lines {
            self.ensure_space(line_h)?;
            let current_page = self.current_page;
            let y_top = geometry.top_y(self.content_y);

            if !keep_together && let Some(bg_color) = self.options.code_background {
                let right_x = self.options.page_size.0 - self.active_margins.right;
                let padding = 2.0;
                self.inner.page(current_page)?.add_rect(
                    [
                        x - padding,
                        y_top - line_h - padding,
                        right_x - x + 2.0 * padding,
                        line_h + 2.0 * padding,
                    ],
                    bg_color,
                    1.0,
                )?;
            }

            let y = geometry.baseline_y(self.content_y, font_size);
            self.inner.page(current_page)?.add_text(
                line,
                font,
                [x, y],
                font_size,
                [0.0, 0.0, 0.0],
            )?;
            self.content_y += line_h;
        }

        self.content_y += self.options.paragraph_spacing;
        Ok(())
    }
}
