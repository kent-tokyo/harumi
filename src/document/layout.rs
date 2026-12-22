//! Text measurement and fitting.

use super::types::Document;
use super::*;
use crate::{
    error::{Error, Result},
    font::{FontHandle, face::Face},
};

impl Document {
    /// Extracts positioned text fragments from a page.
    ///
    /// Only content streams that use Identity-H encoded CID fonts (as written by
    /// harumi) are decoded. Other content is silently skipped.
    ///
    /// Pending (not-yet-saved) text operations are **not** included — call
    /// [`save_to_bytes`](Document::save_to_bytes) and reload first if you need
    /// to read back text you just added.
    ///
    /// Measure the rendered width of `text` using the font registered as `font`.
    ///
    /// Returns the total advance width in PDF points.  Characters not covered by the font
    /// contribute zero width.
    ///
    /// # Errors
    /// Returns [`Error::InvalidFont`] if `font` was not registered on this document.
    /// Returns [`Error::FontParse`] if the raw font bytes cannot be parsed.
    pub fn measure_text(&self, text: &str, font: FontHandle, font_size: f32) -> Result<f32> {
        let raw = self
            .raw_fonts
            .get(font.0 as usize)
            .ok_or(Error::InvalidFont(font.0))?;
        let face = Face::parse(&raw.ttf_bytes, 0).map_err(|e| Error::FontParse(e.to_string()))?;
        Ok(helpers::text_width_with_face(text, &face, font_size))
    }

    /// Plan how `text` lays out within `rect` using `font`, without mutating the document.
    ///
    /// `rect` = `[x, y, width, height]` in PDF points (bottom-left origin).
    ///
    /// Returns a [`FitResult`](crate::FitResult) describing the wrapped/shrunk lines,
    /// final font size, actual occupied rectangle, and horizontal/vertical overflow flags.
    /// The geometry (`line_height = font_size * 1.2`, `wrap_paragraph` algorithm) is
    /// identical to the draw path, so collision checks on the returned `used_rect` reflect
    /// what would actually be rendered.
    ///
    /// # Errors
    /// Returns [`Error::InvalidFont`] if `font` was not registered on this document.
    /// Returns [`Error::FontParse`] if the raw font bytes cannot be parsed.
    pub fn fit_text_to_box(
        &self,
        text: &str,
        font: FontHandle,
        rect: [f32; 4],
        font_size: f32,
        opts: types::BoxFitOptions,
    ) -> Result<types::FitResult> {
        let raw = self
            .raw_fonts
            .get(font.0 as usize)
            .ok_or(Error::InvalidFont(font.0))?;
        let face = Face::parse(&raw.ttf_bytes, 0).map_err(|e| Error::FontParse(e.to_string()))?;
        Ok(helpers::plan_text_fit(text, &face, rect, font_size, &opts))
    }

    /// Plan replacement text for a batch of [`LayoutRegion`](crate::LayoutRegion)s,
    /// fitting each replacement into the region's `usable_rect` and detecting
    /// collisions between the resulting [`FitResult::used_rect`](crate::FitResult)s.
    ///
    /// `regions` and `replacements` are zipped; the shorter slice determines how
    /// many plans are returned.
    ///
    /// The initial font size for each region is derived from the mean `font_size`
    /// of its source fragments (fallback `10.0`).  [`BoxFitOptions`](crate::BoxFitOptions)
    /// controls wrapping and shrink-to-fit behaviour.
    ///
    /// # Errors
    /// Returns [`Error::InvalidFont`] or [`Error::FontParse`] if `font` is invalid.
    pub fn plan_text_for_regions(
        &self,
        regions: &[crate::extract::LayoutRegion],
        replacements: &[String],
        font: FontHandle,
        opts: types::BoxFitOptions,
    ) -> Result<Vec<crate::extract::RegionFitPlan>> {
        let raw = self
            .raw_fonts
            .get(font.0 as usize)
            .ok_or(Error::InvalidFont(font.0))?;
        let face = Face::parse(&raw.ttf_bytes, 0).map_err(|e| Error::FontParse(e.to_string()))?;

        let pairs: Vec<_> = regions.iter().zip(replacements.iter()).collect();
        let mut fits: Vec<types::FitResult> = Vec::with_capacity(pairs.len());

        for (region, replacement) in &pairs {
            let font_size = {
                let sizes: Vec<f32> = region
                    .fragments
                    .iter()
                    .map(|f| f.font_size)
                    .filter(|fs| fs.is_finite() && *fs > 0.0)
                    .collect();
                if sizes.is_empty() {
                    10.0_f32
                } else {
                    sizes.iter().sum::<f32>() / sizes.len() as f32
                }
            };
            let fit =
                helpers::plan_text_fit(replacement, &face, region.usable_rect, font_size, &opts);
            fits.push(fit);
        }

        // Detect collisions among all used_rects
        let placed: Vec<crate::extract::PlacedBox> = fits
            .iter()
            .map(|f| crate::extract::PlacedBox::new(f.used_rect))
            .collect();
        let all_collisions = crate::extract::detect_collisions(&placed);
        let all_classified = crate::extract::classify_collisions(regions, &all_collisions);

        let plans = pairs
            .into_iter()
            .enumerate()
            .zip(fits)
            .map(|((i, (region, _)), fit)| {
                let collisions = all_classified
                    .iter()
                    .filter(|cc| cc.collision.index_a == i || cc.collision.index_b == i)
                    .cloned()
                    .collect();
                crate::extract::RegionFitPlan {
                    region: region.clone(),
                    fit,
                    collisions,
                }
            })
            .collect();

        Ok(plans)
    }

    /// Like [`plan_text_for_regions`](Document::plan_text_for_regions) but with
    /// per-region fitting policies.
    ///
    /// `options` maps to `regions` by index.  When `options.len() < regions.len()`,
    /// the remaining regions use [`RegionTextFitOptions::for_role`](crate::RegionTextFitOptions::for_role)
    /// with their assigned role.  Pass `&[]` to use role-based defaults for all regions.
    ///
    /// The effective fitting rectangle is derived from each region's `source_bbox` and
    /// `usable_rect` according to [`BaselinePolicy`](crate::BaselinePolicy) and
    /// [`WidthPolicy`](crate::WidthPolicy):
    ///
    /// | `baseline`                 | y / height used                     |
    /// |----------------------------|-------------------------------------|
    /// | `PreserveSourceBaseline`   | `source_bbox[1]` / `source_bbox[3]` |
    /// | `TopAlignToRegion`         | `usable_rect[1]` / `usable_rect[3]` |
    /// | `CenterInRegion`           | centred slot within `usable_rect`   |
    ///
    /// | `width`                  | width used                                           |
    /// |--------------------------|------------------------------------------------------|
    /// | `SourceLineWidth`        | `source_bbox[2]`                                     |
    /// | `RegionUsableWidth` /    | `usable_rect[2]`                                     |
    /// | `ClampToColumn`          |                                                      |
    /// | `ClampBeforeNextRegion`  | gap to nearest same-row sibling at a higher column   |
    ///
    /// # Errors
    /// Returns [`Error::InvalidFont`] or [`Error::FontParse`] if `font` is invalid.
    pub fn plan_text_for_regions_with_policy(
        &self,
        regions: &[crate::extract::LayoutRegion],
        replacements: &[String],
        font: FontHandle,
        options: &[crate::extract::RegionTextFitOptions],
    ) -> Result<Vec<crate::extract::RegionFitPlan>> {
        use crate::extract::{BaselinePolicy, RegionTextFitOptions, WidthPolicy};

        let raw = self
            .raw_fonts
            .get(font.0 as usize)
            .ok_or(Error::InvalidFont(font.0))?;
        let face = Face::parse(&raw.ttf_bytes, 0).map_err(|e| Error::FontParse(e.to_string()))?;

        let pairs: Vec<_> = regions.iter().zip(replacements.iter()).collect();
        let mut fits: Vec<types::FitResult> = Vec::with_capacity(pairs.len());

        for (i, (region, replacement)) in pairs.iter().enumerate() {
            let opts = options
                .get(i)
                .cloned()
                .unwrap_or_else(|| RegionTextFitOptions::for_role(&region.role));

            // --- Derive x and width ---
            let base_x = if opts.preserve_source_x {
                region.source_bbox[0]
            } else {
                region.usable_rect[0]
            };
            let w = match opts.width {
                WidthPolicy::SourceLineWidth => region.source_bbox[2],
                WidthPolicy::RegionUsableWidth | WidthPolicy::ClampToColumn => {
                    region.usable_rect[2]
                }
                WidthPolicy::ClampBeforeNextRegion => {
                    let min_sib_x = regions
                        .iter()
                        .filter(|r| r.row == region.row && r.col > region.col)
                        .map(|r| r.source_bbox[0])
                        .fold(f32::INFINITY, f32::min);
                    if min_sib_x.is_finite() {
                        (min_sib_x - base_x - 2.0).max(1.0)
                    } else {
                        region.usable_rect[2]
                    }
                }
            };

            // --- Derive y and height ---
            let (eff_y, eff_h) = match opts.baseline {
                BaselinePolicy::PreserveSourceBaseline => {
                    (region.source_bbox[1], region.source_bbox[3].max(1.0))
                }
                BaselinePolicy::TopAlignToRegion => (region.usable_rect[1], region.usable_rect[3]),
                BaselinePolicy::CenterInRegion => {
                    let center = region.usable_rect[1] + region.usable_rect[3] / 2.0;
                    let h = region.source_bbox[3]
                        .max(region.usable_rect[3] * 0.5)
                        .max(1.0);
                    (center - h / 2.0, h)
                }
            };

            let eff_rect = [base_x, eff_y, w.max(1.0), eff_h];

            let font_size = {
                let sizes: Vec<f32> = region
                    .fragments
                    .iter()
                    .map(|f| f.font_size)
                    .filter(|fs| fs.is_finite() && *fs > 0.0)
                    .collect();
                if sizes.is_empty() {
                    10.0_f32
                } else {
                    sizes.iter().sum::<f32>() / sizes.len() as f32
                }
            };

            let box_opts = types::BoxFitOptions {
                min_font_size: opts.min_font_size,
                max_lines: opts.max_lines,
                ..types::BoxFitOptions::default()
            };

            let fit = helpers::plan_text_fit(replacement, &face, eff_rect, font_size, &box_opts);
            fits.push(fit);
        }

        let placed: Vec<crate::extract::PlacedBox> = fits
            .iter()
            .map(|f| crate::extract::PlacedBox::new(f.used_rect))
            .collect();
        let all_collisions = crate::extract::detect_collisions(&placed);
        let all_classified = crate::extract::classify_collisions(regions, &all_collisions);

        let plans = pairs
            .into_iter()
            .enumerate()
            .zip(fits)
            .map(|((i, (region, _)), fit)| {
                let collisions = all_classified
                    .iter()
                    .filter(|cc| cc.collision.index_a == i || cc.collision.index_b == i)
                    .cloned()
                    .collect();
                crate::extract::RegionFitPlan {
                    region: region.clone(),
                    fit,
                    collisions,
                }
            })
            .collect();

        Ok(plans)
    }

    /// Assess page-level layout quality for a batch of planned replacement text.
    ///
    /// This combines [`PageFitSummary`](crate::PageFitSummary), detailed
    /// [`LayoutIssue`](crate::LayoutIssue) generation, collision severity, and
    /// image-overlap checks using [`Document::page_image_bboxes`].
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page_number` is zero or exceeds page count.
    pub fn assess_page_layout_quality(
        &self,
        page_number: u32,
        plans: &[crate::RegionFitPlan],
    ) -> Result<crate::PageLayoutQuality> {
        let image_bboxes = self.page_image_bboxes(page_number)?;
        Ok(crate::PageLayoutQuality::from_plans(
            page_number,
            plans,
            &image_bboxes,
        ))
    }

    /// Like [`assess_page_layout_quality`](Self::assess_page_layout_quality) but also checks
    /// the planned placements against `rules` (ruling lines / table borders).
    ///
    /// Issues of kind [`crate::LayoutIssueKind::TextVsTableBorder`] are added for any
    /// placement that overlaps a ruling line.  Pass `&[]` to skip rule checking.
    ///
    /// # Errors
    /// - [`Error::PageNotFound`] if `page_number` is out of range.
    pub fn assess_page_layout_quality_with_rules(
        &self,
        page_number: u32,
        plans: &[crate::RegionFitPlan],
        rules: &[crate::VectorRule],
    ) -> Result<crate::PageLayoutQuality> {
        let image_bboxes = self.page_image_bboxes(page_number)?;
        Ok(crate::PageLayoutQuality::from_plans_with_rules(
            page_number,
            plans,
            &image_bboxes,
            rules,
        ))
    }
}
