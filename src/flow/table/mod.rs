//! Table layout.

mod blocks;
#[cfg(feature = "html")]
pub(super) mod boxes;
mod rows;
mod rowspan;
mod simple;
mod spans;
mod widths;

use super::*;
use crate::PageHandle;

impl FlowDocument {
    /// Makes room for a table of `height` that is drawn in one piece, plus
    /// `following` points after it, and returns the y of its top edge.
    fn reserve_table(
        &mut self,
        geometry: GeometryPlanner,
        height: f32,
        following: f32,
    ) -> Result<f32> {
        let pre_spacing = if self.content_y > 0.0 {
            self.options.paragraph_spacing
        } else {
            0.0
        };
        self.ensure_space(pre_spacing + height + self.options.paragraph_spacing + following)?;
        if self.content_y > 0.0 {
            self.content_y += pre_spacing;
        }
        let top = geometry.top_y(self.content_y);
        self.content_y += height;
        Ok(top)
    }
}

/// Largest column or row span, and most columns, of one table.
pub(super) const MAX_SPAN: usize = 1000;

/// x of each column edge, from `left` onwards.
fn column_boundaries(left: f32, widths: &[f32]) -> Vec<f32> {
    let mut boundaries = Vec::with_capacity(widths.len() + 1);
    boundaries.push(left);
    let mut x = left;
    for width in widths {
        x += *width;
        boundaries.push(x);
    }
    boundaries
}

/// Width of one line of body text, estimated if the font cannot be parsed.
fn measured_width(
    face: Option<&Face<'_>>,
    geometry: GeometryPlanner,
    text: &str,
    font_size: f32,
) -> f32 {
    face.map(|face| geometry.text_width(text, face, font_size))
        .unwrap_or(text.chars().count() as f32 * font_size * 0.5)
}

/// Offset of a line of `text_width` within `inner_width`.
fn aligned_offset(alignment: TableCellAlignment, inner_width: f32, text_width: f32) -> f32 {
    match alignment {
        TableCellAlignment::Left => 0.0,
        TableCellAlignment::Center => (inner_width - text_width).max(0.0) / 2.0,
        TableCellAlignment::Right => (inner_width - text_width).max(0.0),
    }
}

fn draw_horizontal_rule(
    page: &mut PageHandle<'_>,
    (left, right): (f32, f32),
    y: f32,
    options: &TableOptions,
) -> Result<()> {
    page.add_line(
        [left, y],
        [right, y],
        options.border_color,
        options.border_width,
        1.0,
    )
}

fn draw_vertical_rule(
    page: &mut PageHandle<'_>,
    x: f32,
    (top, bottom): (f32, f32),
    options: &TableOptions,
) -> Result<()> {
    page.add_line(
        [x, top],
        [x, bottom],
        options.border_color,
        options.border_width,
        1.0,
    )
}
