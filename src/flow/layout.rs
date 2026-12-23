//! Pages, geometry, measurement and pagination of a [`FlowDocument`].

use super::*;

/// The measured result shared by Flow and HTML paragraph entry points.
///
/// Keeping the wrapped lines and vertical rhythm together prevents pagination
/// from measuring one geometry and rendering another.
#[derive(Clone, Debug)]
pub(super) struct MeasuredParagraph {
    pub(super) lines: Vec<String>,
    pub(super) line_height: f32,
}

pub(super) fn check_margins(margins: Margins, page_size: (f32, f32)) -> Result<()> {
    let values = [margins.top, margins.right, margins.bottom, margins.left];
    if values
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
    {
        return Err(crate::Error::InvalidInput(
            "section margins must be finite and non-negative".into(),
        ));
    }
    if margins.left + margins.right >= page_size.0 || margins.top + margins.bottom >= page_size.1 {
        return Err(crate::Error::InvalidInput(
            "section margins must leave positive page content space".into(),
        ));
    }
    Ok(())
}

pub(super) fn split_missing_glyph_runs(
    text: &str,
    body_face: Option<&Face<'_>>,
    fallback_face: Option<&Face<'_>>,
) -> Vec<(String, bool)> {
    let mut runs: Vec<(String, bool)> = Vec::new();
    for ch in text.chars() {
        let use_fallback = body_face
            .zip(fallback_face)
            .is_some_and(|(body, fallback)| {
                body.glyph_index(ch).is_none() && fallback.glyph_index(ch).is_some()
            });
        if let Some((run, previous_fallback)) = runs.last_mut()
            && *previous_fallback == use_fallback
        {
            run.push(ch);
        } else {
            runs.push((ch.to_string(), use_fallback));
        }
    }
    runs
}

impl FlowDocument {
    /// Creates a new single-page document.
    ///
    /// `font_bytes` is the raw TTF/OTF data for the body font;
    /// CJK fonts such as NotoSansCJK are fully supported.
    ///
    /// If `options.heading_font_bytes` or `options.code_font_bytes` are set,
    /// those fonts are embedded into the document as well. The body font is
    /// always embedded; the optional heading and code fonts are only embedded
    /// if present.
    pub fn new(font_bytes: impl Into<Vec<u8>>, options: FlowOptions) -> Result<Self> {
        let font_bytes: Vec<u8> = font_bytes.into();
        if !options.baseline_offset.is_finite() {
            return Err(crate::Error::InvalidInput(
                "baseline_offset must be finite".into(),
            ));
        }
        let mut inner = Document::new(options.page_size)?;
        // Flow only appends pages, so keep an ordered page-id cache instead of
        // walking the page tree on every page lookup.
        inner.enable_page_id_cache();
        let body_font = inner.embed_font(&font_bytes)?;

        // Embed optional heading and code fonts
        let (heading_font, heading_font_bytes) = if let Some(bytes) = &options.heading_font_bytes {
            let handle = inner.embed_font(bytes)?;
            (Some(handle), Some(std::sync::Arc::from(bytes.as_slice())))
        } else {
            (None, None)
        };

        let (code_font, code_font_bytes) = if let Some(bytes) = &options.code_font_bytes {
            let handle = inner.embed_font(bytes)?;
            (Some(handle), Some(std::sync::Arc::from(bytes.as_slice())))
        } else {
            (None, None)
        };

        let (fallback_font, fallback_font_bytes) = if let Some(bytes) = &options.fallback_font_bytes
        {
            let handle = inner.embed_font(bytes)?;
            (Some(handle), Some(bytes.clone()))
        } else {
            (None, None)
        };

        let active_header = options.header.clone();
        let active_footer = options.footer.clone();
        let active_margins = options.margins;
        Ok(FlowDocument {
            inner,
            body_font,
            body_font_bytes: std::sync::Arc::from(font_bytes),
            heading_font,
            heading_font_bytes,
            code_font,
            code_font_bytes,
            fallback_font,
            fallback_font_bytes,
            options,
            current_page: 1,
            content_y: 0.0,
            outline_entries: Vec::new(),
            active_header: active_header.clone(),
            active_footer: active_footer.clone(),
            page_templates: vec![(active_header, active_footer, active_margins)],
            active_decoration: PageDecoration::default(),
            active_margins,
            page_variants: None,
            variant_section_start_page: 1,
            footnotes: vec![Vec::new()],
            footnote_reserves: vec![0.0],
        })
    }

    pub(super) fn geometry(&self) -> GeometryPlanner {
        let geometry = GeometryPlanner::with_templates_and_margins(
            &self.options,
            self.active_margins,
            self.active_header.as_ref(),
            self.active_footer.as_ref(),
        );
        geometry.with_extra_bottom_reserve(
            self.footnote_reserves
                .get(self.current_page.saturating_sub(1) as usize)
                .copied()
                .unwrap_or(0.0),
        )
    }

    pub(super) fn variant_for_page(&self, page: u32) -> Option<PageTemplate> {
        let variants = self.page_variants.as_ref()?;
        let section_page = page.saturating_sub(self.variant_section_start_page) + 1;
        if section_page == 1 {
            variants.first.clone()
        } else if section_page % 2 == 1 {
            variants.odd.clone()
        } else {
            variants.even.clone()
        }
    }

    pub(super) fn install_new_page_template(&mut self, page: u32) -> Result<()> {
        if let Some(template) = self.variant_for_page(page) {
            check_margins(template.margins, self.options.page_size)?;
            self.active_header = template.header.clone();
            self.active_footer = template.footer.clone();
            self.active_margins = template.margins;
            self.active_decoration = template.decoration;
        }
        self.page_templates.push((
            self.active_header.clone(),
            self.active_footer.clone(),
            self.active_margins,
        ));
        self.footnotes.push(Vec::new());
        self.footnote_reserves.push(0.0);
        self.apply_page_decoration(page, self.active_decoration)
    }

    pub(super) fn body_text_width(&self, text: &str, font_size: f32) -> f32 {
        let body_bytes = self.body_font_bytes.clone();
        let body_face = Face::parse(&body_bytes, 0).ok();
        let fallback_bytes = self.fallback_font_bytes.clone().unwrap_or_default();
        let fallback_face = Face::parse(&fallback_bytes, 0).ok();
        split_missing_glyph_runs(text, body_face.as_ref(), fallback_face.as_ref())
            .into_iter()
            .map(|(run, use_fallback)| {
                let face = if use_fallback {
                    fallback_face.as_ref()
                } else {
                    body_face.as_ref()
                };
                face.map(|face| self.geometry().text_width(&run, face, font_size))
                    .unwrap_or(run.chars().count() as f32 * font_size * 0.5)
            })
            .sum()
    }

    pub(super) fn apply_page_decoration(
        &mut self,
        page: u32,
        decoration: PageDecoration,
    ) -> Result<()> {
        let inset = decoration
            .border
            .map(|border| border.width.max(0.0) / 2.0)
            .unwrap_or(0.0);
        let rect = [
            inset,
            inset,
            (self.options.page_size.0 - 2.0 * inset).max(0.0),
            (self.options.page_size.1 - 2.0 * inset).max(0.0),
        ];
        if let Some(background) = decoration.background {
            self.inner.page(page)?.add_rect(rect, background, 1.0)?;
        }
        if let Some(border) = decoration.border.filter(|border| border.width > 0.0) {
            self.inner
                .page(page)?
                .add_rect_stroke(rect, border.color, border.width, 1.0)?;
        }
        Ok(())
    }

    pub(super) fn body_text_x(&self, text: &str, font_size: f32) -> f32 {
        self.body_text_x_with_alignment(text, font_size, self.options.body_alignment)
    }

    pub(super) fn body_text_x_with_alignment(
        &self,
        text: &str,
        font_size: f32,
        alignment: FlowTextAlignment,
    ) -> f32 {
        let left = self.active_margins.left;
        let remaining =
            (self.geometry().content_width() - self.body_text_width(text, font_size)).max(0.0);
        left + match alignment {
            FlowTextAlignment::Left => 0.0,
            FlowTextAlignment::Center => remaining / 2.0,
            FlowTextAlignment::Right => remaining,
        }
    }

    #[cfg(feature = "html")]
    pub(crate) fn default_body_alignment(&self) -> FlowTextAlignment {
        self.options.body_alignment
    }

    pub(super) fn measure_lines(
        &self,
        text: &str,
        font_size: f32,
        width: f32,
        font_bytes: &[u8],
    ) -> Vec<String> {
        self.measure_paragraph(text, font_size, width, font_bytes)
            .lines
    }

    pub(super) fn measure_paragraph(
        &self,
        text: &str,
        font_size: f32,
        width: f32,
        font_bytes: &[u8],
    ) -> MeasuredParagraph {
        let line_height = self.geometry().line_height(font_size);
        let fallback_face = self
            .fallback_font_bytes
            .as_deref()
            .and_then(|bytes| Face::parse(bytes, 0).ok());
        let lines = match Face::parse(font_bytes, 0) {
            Ok(face) => text
                .split('\n')
                .flat_map(|para| {
                    wrap_paragraph_with_fallback(
                        para,
                        &face,
                        fallback_face.as_ref(),
                        font_size,
                        width,
                    )
                })
                .collect(),
            Err(_) => text.lines().map(str::to_owned).collect(),
        };
        MeasuredParagraph { lines, line_height }
    }

    /// Draws a body line as primary/fallback font runs while preserving the
    /// measured advance of each run. Missing glyphs remain in the primary font
    /// when the fallback is absent or also lacks the character.
    pub(super) fn add_body_text_with_fallback(
        &mut self,
        page_num: u32,
        text: &str,
        position: [f32; 2],
        font_size: f32,
    ) -> Result<()> {
        let Some(fallback_font) = self.fallback_font else {
            return self.inner.page(page_num)?.add_text(
                text,
                self.body_font,
                position,
                font_size,
                [0.0, 0.0, 0.0],
            );
        };

        let body_bytes = self.body_font_bytes.clone();
        let fallback_bytes = self.fallback_font_bytes.clone().unwrap_or_default();
        let body_face = Face::parse(&body_bytes, 0).ok();
        let fallback_face = Face::parse(&fallback_bytes, 0).ok();
        let can_select_fallback = body_face.is_some() && fallback_face.is_some();

        let runs = if can_select_fallback {
            split_missing_glyph_runs(text, body_face.as_ref(), fallback_face.as_ref())
        } else {
            vec![(text.to_owned(), false)]
        };

        let mut x = position[0];
        let mut page = self.inner.page(page_num)?;
        for (run, use_fallback) in runs {
            let (font, face) = if use_fallback {
                (fallback_font, fallback_face.as_ref())
            } else {
                (self.body_font, body_face.as_ref())
            };
            page.add_text(&run, font, [x, position[1]], font_size, [0.0, 0.0, 0.0])?;
            if let Some(face) = face {
                x += glyph_advance_pt(face, run.chars().next().unwrap(), font_size)
                    .unwrap_or(font_size * 0.5);
                for ch in run.chars().skip(1) {
                    x += glyph_advance_pt(face, ch, font_size).unwrap_or(font_size * 0.5);
                }
            } else {
                x += run.chars().count() as f32 * font_size * 0.5;
            }
        }
        Ok(())
    }

    /// Ensures at least `height` points of vertical space remain on the current page.
    /// If not, appends a new blank page and resets `content_y` to 0.
    /// Returns `Error::InvalidInput` if `max_pages` would be exceeded.
    pub(super) fn ensure_space(&mut self, height: f32) -> Result<()> {
        let geometry = self.geometry();
        if self.content_y > 0.0 && self.content_y + height > geometry.content_height() + 0.1 {
            let n = self.inner.page_count();
            if n >= self.options.max_pages {
                return Err(crate::Error::InvalidInput(format!(
                    "document exceeds max_pages limit of {}",
                    self.options.max_pages
                )));
            }
            self.inner.insert_blank_page(n, self.options.page_size)?;
            self.current_page = n + 1;
            self.content_y = 0.0;
            self.install_new_page_template(self.current_page)?;
        }
        Ok(())
    }

    /// Inserts an explicit page break, starting subsequent content on a new page.
    pub fn push_page_break(&mut self) -> Result<()> {
        let n = self.inner.page_count();
        self.inner.insert_blank_page(n, self.options.page_size)?;
        self.current_page = n + 1;
        self.content_y = 0.0;
        self.install_new_page_template(self.current_page)?;
        Ok(())
    }

    /// Applies page decoration to the current page and all pages created later.
    ///
    /// Call this before adding body content to the current page so the
    /// background is emitted behind text. Use [`push_section_with_decoration`](Self::push_section_with_decoration)
    /// when changing decoration at a section boundary.
    pub fn set_page_decoration(&mut self, decoration: PageDecoration) -> Result<()> {
        if self.content_y > 0.0 {
            return Err(crate::Error::InvalidInput(
                "page decoration must be set before page content".into(),
            ));
        }
        self.active_decoration = decoration;
        self.apply_page_decoration(self.current_page, decoration)
    }

    /// Sets first/odd/even page templates for the current section.
    ///
    /// This must be called while the current page is still empty. Missing
    /// variants fall back to the currently active template. The first/odd/even
    /// selection is relative to the current section, so this can be called
    /// after [`push_section`](Self::push_section) as well as on page one.
    pub fn set_page_template_variants(&mut self, variants: PageTemplateVariants) -> Result<()> {
        if self.content_y > 0.0 {
            return Err(crate::Error::InvalidInput(
                "page template variants must be set before page content".into(),
            ));
        }
        for template in [
            variants.first.as_ref(),
            variants.odd.as_ref(),
            variants.even.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            check_margins(template.margins, self.options.page_size)?;
        }
        self.page_variants = Some(variants);
        self.variant_section_start_page = self.current_page;
        if let Some(template) = self.variant_for_page(self.current_page) {
            self.active_header = template.header.clone();
            self.active_footer = template.footer.clone();
            self.active_margins = template.margins;
            self.active_decoration = template.decoration;
            if let Some(page_template) = self.page_templates.last_mut() {
                *page_template = (
                    self.active_header.clone(),
                    self.active_footer.clone(),
                    self.active_margins,
                );
            }
            self.apply_page_decoration(self.current_page, self.active_decoration)?;
        }
        Ok(())
    }

    /// Starts a new section on a new page and applies its header and footer to
    /// that page and all subsequently created pages until the next section.
    ///
    /// Passing `None` removes the corresponding header or footer. Existing
    /// pages keep the template that was active when they were created.
    pub fn push_section(
        &mut self,
        header: Option<HeaderFooter>,
        footer: Option<HeaderFooter>,
    ) -> Result<()> {
        self.page_variants = None;
        self.push_page_break()?;
        self.active_header = header.clone();
        self.active_footer = footer.clone();
        if let Some(template) = self.page_templates.last_mut() {
            template.0 = header;
            template.1 = footer;
        }
        Ok(())
    }

    /// Starts a new section with a different page margin box.
    ///
    /// The margins apply to the new section and pages created after it;
    /// earlier pages retain their original geometry.
    pub fn push_section_with_margins(
        &mut self,
        header: Option<HeaderFooter>,
        footer: Option<HeaderFooter>,
        margins: Margins,
    ) -> Result<()> {
        check_margins(margins, self.options.page_size)?;
        self.push_section(header, footer)?;
        self.active_margins = margins;
        if let Some(template) = self.page_templates.last_mut() {
            template.2 = margins;
        }
        Ok(())
    }

    /// Starts a new section with headers, footers, and page decoration.
    pub fn push_section_with_decoration(
        &mut self,
        header: Option<HeaderFooter>,
        footer: Option<HeaderFooter>,
        decoration: PageDecoration,
    ) -> Result<()> {
        self.push_section(header, footer)?;
        self.active_decoration = decoration;
        self.apply_page_decoration(self.current_page, decoration)
    }
}
