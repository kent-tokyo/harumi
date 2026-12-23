//! Page coordinates of the content area.

use super::*;

/// Shared page and text geometry used by the flow planner and renderer.
///
/// Keeping these calculations in one value prevents pagination decisions from
/// drifting away from the coordinates used when operators are emitted.
#[derive(Clone, Copy, Debug)]
pub(super) struct GeometryPlanner {
    pub(super) page_size: (f32, f32),
    pub(super) margins: Margins,
    pub(super) line_height_factor: f32,
    pub(super) baseline_offset: f32,
    pub(super) top_reserve: f32,
    pub(super) bottom_reserve: f32,
}

impl GeometryPlanner {
    #[cfg(test)]
    pub(super) fn with_templates(
        options: &FlowOptions,
        header: Option<&HeaderFooter>,
        footer: Option<&HeaderFooter>,
    ) -> Self {
        Self::with_templates_and_margins(options, options.margins, header, footer)
    }

    pub(super) fn with_templates_and_margins(
        options: &FlowOptions,
        margins: Margins,
        header: Option<&HeaderFooter>,
        footer: Option<&HeaderFooter>,
    ) -> Self {
        let template_reserve = |hf: Option<&HeaderFooter>, margin: f32| {
            hf.map(|value| (value.font_size.max(9.0) + 2.0 - margin).max(0.0))
                .unwrap_or(0.0)
        };
        Self {
            page_size: options.page_size,
            margins,
            line_height_factor: options.line_height_factor,
            baseline_offset: options.baseline_offset,
            top_reserve: template_reserve(header, margins.top),
            bottom_reserve: template_reserve(footer, margins.bottom),
        }
    }

    pub(super) fn content_width(self) -> f32 {
        self.page_size.0 - self.margins.left - self.margins.right
    }

    pub(super) fn content_height(self) -> f32 {
        self.page_size.1
            - self.margins.top
            - self.margins.bottom
            - self.top_reserve
            - self.bottom_reserve
    }

    pub(super) fn with_extra_bottom_reserve(mut self, extra: f32) -> Self {
        self.bottom_reserve += extra;
        self
    }

    pub(super) fn line_height(self, font_size: f32) -> f32 {
        font_size * self.line_height_factor
    }

    /// PDF y coordinate of a text baseline at logical top-down `content_y`.
    pub(super) fn baseline_y(self, content_y: f32, font_size: f32) -> f32 {
        self.page_size.1 - self.margins.top - self.top_reserve - content_y - font_size
            + self.baseline_offset
    }

    /// PDF y coordinate of the top edge of a block at logical top-down `content_y`.
    pub(super) fn top_y(self, content_y: f32) -> f32 {
        self.page_size.1 - self.margins.top - self.top_reserve - content_y
    }

    pub(super) fn text_width(self, text: &str, face: &Face<'_>, font_size: f32) -> f32 {
        text.chars()
            .map(|ch| glyph_advance_pt(face, ch, font_size).unwrap_or(font_size * 0.5))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_planner_is_single_source_for_page_coordinates() {
        let options = FlowOptions {
            page_size: (200.0, 300.0),
            margins: Margins {
                top: 10.0,
                right: 20.0,
                bottom: 30.0,
                left: 40.0,
            },
            line_height_factor: 1.5,
            ..FlowOptions::default()
        };
        let geometry = GeometryPlanner::with_templates(&options, None, None);

        assert_eq!(geometry.content_width(), 140.0);
        assert_eq!(geometry.content_height(), 260.0);
        assert_eq!(geometry.line_height(10.0), 15.0);
        assert_eq!(geometry.top_y(12.0), 278.0);
        assert_eq!(geometry.baseline_y(12.0, 10.0), 268.0);
    }

    #[test]
    fn geometry_planner_reserves_template_space_when_margins_are_small() {
        let options = FlowOptions {
            page_size: (200.0, 300.0),
            margins: Margins::uniform(4.0),
            ..FlowOptions::default()
        };
        let header = HeaderFooter {
            font_size: 10.0,
            ..HeaderFooter::default()
        };
        let footer = HeaderFooter {
            font_size: 12.0,
            ..HeaderFooter::default()
        };
        let geometry = GeometryPlanner::with_templates(&options, Some(&header), Some(&footer));

        assert_eq!(geometry.content_width(), 192.0);
        assert_eq!(geometry.content_height(), 274.0);
        assert_eq!(geometry.top_y(0.0), 288.0);
    }
}
