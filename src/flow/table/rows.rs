//! Row layout and pagination shared by the plain and column-spanning tables.

use super::*;

/// One measured cell of a row.
pub(super) struct RowCell {
    /// Left edge of the cell.
    pub(super) x: f32,
    /// Width between the paddings, used to align each line.
    pub(super) inner_width: f32,
    pub(super) padding: f32,
    pub(super) alignment: TableCellAlignment,
    pub(super) lines: Vec<String>,
    /// x of the vertical rules drawn just before the text.
    pub(super) rules: Vec<f32>,
}

/// One measured table row.
pub(super) struct Row {
    pub(super) cells: Vec<RowCell>,
    /// x of the vertical rules drawn before any cell.
    pub(super) rules: Vec<f32>,
}

impl Row {
    fn line_count(&self) -> usize {
        let lines = self.cells.iter().map(|cell| cell.lines.len()).max();
        lines.unwrap_or(1).max(1)
    }
}

/// Measured rows with the frame they are drawn in.
pub(super) struct RowTable<'a> {
    pub(super) rows: Vec<Row>,
    /// Left and right edge of the table.
    pub(super) edges: (f32, f32),
    pub(super) options: &'a TableOptions,
    /// Start on a new page if the table fits there but not on this one.
    pub(super) keep_together: bool,
    pub(super) geometry: GeometryPlanner,
    pub(super) font_size: f32,
}

impl FlowDocument {
    /// Draws `table`, splitting rows that do not fit on a page. `repeat_header`
    /// draws the header rows again at the top of each continuation page.
    pub(super) fn draw_rows(
        &mut self,
        table: RowTable<'_>,
        repeat_header: &mut dyn FnMut(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let RowTable {
            rows,
            edges,
            options,
            keep_together,
            geometry,
            font_size,
        } = table;
        let line_h = geometry.line_height(font_size);
        let max_lines_per_page =
            ((geometry.content_height() - options.cell_padding * 2.0) / line_h).floor() as usize;
        if max_lines_per_page == 0 {
            return Err(crate::Error::InvalidInput(
                "table row cannot fit one line in the page content area".into(),
            ));
        }

        let estimated_height = rows
            .iter()
            .map(|row| row.line_count() as f32 * line_h + options.cell_padding * 2.0)
            .sum::<f32>();
        // With `keep_with_next`, one following body line has to fit as well.
        let reservation = if options.keep_with_next {
            estimated_height + self.options.paragraph_spacing + line_h
        } else {
            estimated_height
        };
        if (keep_together || options.keep_with_next)
            && estimated_height <= geometry.content_height() + 0.1
            && (!options.keep_with_next || reservation <= geometry.content_height() + 0.1)
            && self.content_y > 0.0
        {
            self.ensure_space(reservation)?;
        }

        let face_bytes = self.body_font_bytes.clone();
        let face = Face::parse(&face_bytes, 0).ok();
        for (row_index, row) in rows.iter().enumerate() {
            let row_lines = row.line_count();
            let mut line_offset = 0;
            while line_offset < row_lines {
                let chunk_lines = (row_lines - line_offset).min(max_lines_per_page);
                let row_h = chunk_lines as f32 * line_h + options.cell_padding * 2.0;
                let previous_page = self.current_page;
                self.ensure_space(row_h)?;
                if self.current_page != previous_page
                    && options.header_rows > 0
                    && row_index >= options.header_rows
                {
                    repeat_header(self)?;
                    // A repeated header is part of this table, not a separate
                    // block. Remove the nested call's trailing block spacing.
                    self.content_y = (self.content_y - self.options.paragraph_spacing).max(0.0);
                }
                let row_top = geometry.top_y(self.content_y);
                self.content_y += row_h;
                let row_bottom = geometry.top_y(self.content_y);
                let last = row_index + 1 == rows.len() && line_offset + chunk_lines >= row_lines;

                let body_font = self.body_font;
                let mut page = self.inner.page(self.current_page)?;
                draw_horizontal_rule(&mut page, edges, row_top, options)?;
                for &x in &row.rules {
                    draw_vertical_rule(&mut page, x, (row_top, row_bottom), options)?;
                }
                for cell in &row.cells {
                    for &x in &cell.rules {
                        draw_vertical_rule(&mut page, x, (row_top, row_bottom), options)?;
                    }
                    let lines = cell.lines.iter().skip(line_offset).take(chunk_lines);
                    for (line, text) in lines.enumerate() {
                        let y = row_top - cell.padding - font_size - line as f32 * line_h;
                        let offset = match cell.alignment {
                            TableCellAlignment::Left => 0.0,
                            alignment => aligned_offset(
                                alignment,
                                cell.inner_width,
                                measured_width(face.as_ref(), geometry, text, font_size),
                            ),
                        };
                        page.add_text(
                            text,
                            body_font,
                            [cell.x + cell.padding + offset, y],
                            font_size,
                            [0.0, 0.0, 0.0],
                        )?;
                    }
                }
                if last {
                    draw_horizontal_rule(&mut page, edges, row_bottom, options)?;
                }
                line_offset += chunk_lines;
            }
        }
        self.content_y += self.options.paragraph_spacing;
        Ok(())
    }
}

/// Options for drawing the header rows of a table again with its `widths`.
pub(super) fn header_options(options: &TableOptions, widths: &[f32]) -> TableOptions {
    TableOptions {
        column_widths: TableColumnWidths::Fixed(widths.to_vec()),
        cell_padding: options.cell_padding,
        header_rows: 0,
        keep_with_next: false,
        min_column_widths: None,
        max_column_widths: None,
        border_color: options.border_color,
        border_width: options.border_width,
    }
}
