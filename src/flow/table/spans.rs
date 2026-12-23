//! Tables whose cells span columns.

use super::*;

impl FlowDocument {
    /// Appends a table whose cells may span multiple adjacent columns.
    ///
    /// Every row must occupy the same total number of columns. This first span
    /// implementation supports horizontal and vertical spans. Use
    /// [`FlowDocument::push_table_blocks`] for one-level nested blocks.
    pub fn push_table_cells(
        &mut self,
        rows: &[Vec<FlowTableCell>],
        options: TableOptions,
    ) -> Result<()> {
        self.push_table_cells_with_policy(rows, options, false)
    }

    /// Appends a table without splitting it when its measured height fits on one page.
    ///
    /// If the table is taller than one page, it falls back to the normal row/chunk
    /// pagination behavior. This is an opt-in convenience for report sections where
    /// a short table should move as a unit instead of starting at the page bottom.
    pub fn push_table_cells_keep_together(
        &mut self,
        rows: &[Vec<FlowTableCell>],
        options: TableOptions,
    ) -> Result<()> {
        self.push_table_cells_with_policy(rows, options, true)
    }

    pub(in crate::flow) fn push_table_cells_with_policy(
        &mut self,
        rows: &[Vec<FlowTableCell>],
        options: TableOptions,
        keep_together: bool,
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        if options.header_rows > rows.len() {
            return Err(crate::Error::InvalidInput(
                "table header_rows cannot exceed the row count".into(),
            ));
        }
        let column_count = rows[0]
            .iter()
            .try_fold(0usize, |sum, cell| sum.checked_add(cell.colspan))
            .ok_or_else(|| crate::Error::InvalidInput("table column count overflow".into()))?;
        let has_rowspans = rows.iter().flatten().any(|cell| cell.rowspan > 1);
        if column_count == 0
            || rows.iter().any(|row| {
                row.is_empty()
                    || row
                        .iter()
                        .any(|cell| cell.colspan == 0 || cell.rowspan == 0)
                    || row.iter().any(|cell| {
                        cell.padding
                            .is_some_and(|padding| !padding.is_finite() || padding < 0.0)
                    })
                    || (!has_rowspans
                        && row.iter().map(|cell| cell.colspan).sum::<usize>() != column_count)
            })
        {
            return Err(crate::Error::InvalidInput(
                "spanned table rows must have the same non-zero column count".into(),
            ));
        }

        if has_rowspans {
            return self.push_table_cells_with_rowspans(rows, options);
        }

        let shadow_rows: Vec<Vec<String>> = rows
            .iter()
            .map(|row| {
                let mut shadow = vec![String::new(); column_count];
                let mut column = 0;
                for cell in row {
                    shadow[column] = cell.text.clone();
                    column += cell.colspan;
                }
                shadow
            })
            .collect();
        let geometry = self.geometry();
        let allocation = self.resolve_table_widths(&shadow_rows, &options)?;
        let widths = allocation.widths;
        let font_size = self.options.body_font_size;
        let line_h = geometry.line_height(font_size);
        let mut x_boundaries = Vec::with_capacity(column_count + 1);
        x_boundaries.push(self.active_margins.left);
        for width in &widths {
            x_boundaries.push(x_boundaries.last().copied().unwrap() + *width);
        }
        let border_color = options.border_color;
        let border_lw = options.border_width;
        let font_bytes_for_measurement = self.body_font_bytes.clone();
        let face = Face::parse(&font_bytes_for_measurement, 0).ok();
        let max_lines_per_page =
            ((geometry.content_height() - options.cell_padding * 2.0) / line_h).floor() as usize;
        if max_lines_per_page == 0 {
            return Err(crate::Error::InvalidInput(
                "table row cannot fit one line in the page content area".into(),
            ));
        }

        let estimated_table_height = rows
            .iter()
            .map(|row| {
                let mut column = 0usize;
                let row_lines = row
                    .iter()
                    .map(|cell| {
                        let start = column;
                        let end = column + cell.colspan;
                        column = end;
                        let padding = cell.padding.unwrap_or(options.cell_padding);
                        let width =
                            (x_boundaries[end] - x_boundaries[start] - padding * 2.0).max(1.0);
                        self.measure_lines(
                            cell.text.trim(),
                            font_size,
                            width,
                            &self.body_font_bytes,
                        )
                        .len()
                    })
                    .max()
                    .unwrap_or(1)
                    .max(1);
                row_lines as f32 * line_h + options.cell_padding * 2.0
            })
            .sum::<f32>();
        if (keep_together || options.keep_with_next)
            && estimated_table_height <= geometry.content_height() + 0.1
            && (!options.keep_with_next
                || estimated_table_height + self.options.paragraph_spacing + line_h
                    <= geometry.content_height() + 0.1)
            && self.content_y > 0.0
        {
            let reservation = if options.keep_with_next {
                estimated_table_height + self.options.paragraph_spacing + line_h
            } else {
                estimated_table_height
            };
            self.ensure_space(reservation)?;
        }

        for (row_index, row) in rows.iter().enumerate() {
            let mut column = 0usize;
            let cell_lines: Vec<(usize, usize, f32, TableCellAlignment, Vec<String>)> = row
                .iter()
                .map(|cell| {
                    let start = column;
                    let end = column + cell.colspan;
                    column = end;
                    let padding = cell.padding.unwrap_or(options.cell_padding);
                    let width = (x_boundaries[end] - x_boundaries[start] - padding * 2.0).max(1.0);
                    (
                        start,
                        end,
                        padding,
                        cell.alignment,
                        self.measure_lines(
                            cell.text.trim(),
                            font_size,
                            width,
                            &self.body_font_bytes,
                        ),
                    )
                })
                .collect();
            let row_lines = cell_lines
                .iter()
                .map(|(_, _, _, _, lines)| lines.len())
                .max()
                .unwrap_or(1)
                .max(1);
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
                    let header_rows = rows[..options.header_rows].to_vec();
                    self.push_table_cells(
                        &header_rows,
                        TableOptions {
                            column_widths: TableColumnWidths::Fixed(widths.clone()),
                            cell_padding: options.cell_padding,
                            header_rows: 0,
                            keep_with_next: false,
                            min_column_widths: None,
                            max_column_widths: None,
                            border_color: options.border_color,
                            border_width: options.border_width,
                        },
                    )?;
                    self.content_y = (self.content_y - self.options.paragraph_spacing).max(0.0);
                }
                let row_top_y = geometry.top_y(self.content_y);
                self.content_y += row_h;
                let row_bottom_y = geometry.top_y(self.content_y);
                let page_num = self.current_page;
                let final_chunk = line_offset + chunk_lines >= row_lines;
                let mut page = self.inner.page(page_num)?;
                page.add_line(
                    [x_boundaries[0], row_top_y],
                    [*x_boundaries.last().unwrap(), row_top_y],
                    border_color,
                    border_lw,
                    1.0,
                )?;
                for (start, end, padding, alignment, lines) in &cell_lines {
                    page.add_line(
                        [x_boundaries[*start], row_top_y],
                        [x_boundaries[*start], row_bottom_y],
                        border_color,
                        border_lw,
                        1.0,
                    )?;
                    page.add_line(
                        [x_boundaries[*end], row_top_y],
                        [x_boundaries[*end], row_bottom_y],
                        border_color,
                        border_lw,
                        1.0,
                    )?;
                    for (line, text) in lines.iter().skip(line_offset).take(chunk_lines).enumerate()
                    {
                        let y = row_top_y - *padding - font_size - line as f32 * line_h;
                        let cell_width = x_boundaries[*end] - x_boundaries[*start];
                        let inner_width = (cell_width - *padding * 2.0).max(0.0);
                        let text_width = face
                            .as_ref()
                            .map(|face| geometry.text_width(text, face, font_size))
                            .unwrap_or(text.chars().count() as f32 * font_size * 0.5);
                        let align_offset = match alignment {
                            TableCellAlignment::Left => 0.0,
                            TableCellAlignment::Center => (inner_width - text_width).max(0.0) / 2.0,
                            TableCellAlignment::Right => (inner_width - text_width).max(0.0),
                        };
                        page.add_text(
                            text,
                            self.body_font,
                            [x_boundaries[*start] + *padding + align_offset, y],
                            font_size,
                            [0.0, 0.0, 0.0],
                        )?;
                    }
                }
                if row_index + 1 == rows.len() && final_chunk {
                    page.add_line(
                        [x_boundaries[0], row_bottom_y],
                        [*x_boundaries.last().unwrap(), row_bottom_y],
                        border_color,
                        border_lw,
                        1.0,
                    )?;
                }
                line_offset += chunk_lines;
            }
        }
        self.content_y += self.options.paragraph_spacing;
        Ok(())
    }
}
