//! Tables of plain string cells.

use super::*;

impl FlowDocument {
    /// Appends a two-column key/value table to the document.
    ///
    /// Each row has a key cell (left) and a value cell (right). The key column width
    /// is controlled by [`FlowOptions::table_key_ratio`]. Rows are separated by
    /// light-gray horizontal lines.
    pub fn push_key_value_table(&mut self, rows: &[(&str, &str)]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }

        let geometry = self.geometry();
        let content_w = geometry.content_width();
        let key_w = content_w * self.options.table_key_ratio;
        let val_w = content_w - key_w;
        let font_size = self.options.body_font_size;
        let line_h = geometry.line_height(font_size);
        let cell_pad = 4.0_f32;
        let inner_key_w = (key_w - cell_pad * 2.0).max(1.0);
        let inner_val_w = (val_w - cell_pad * 2.0).max(1.0);
        let border_color = [0.7_f32, 0.7, 0.7];
        let border_lw = 0.5_f32;
        let x_left = self.active_margins.left;
        let x_divider = x_left + key_w;
        let x_right = x_left + content_w;
        let x_val = x_left + key_w + cell_pad;

        let last_idx = rows.len() - 1;

        for (idx, (key, val)) in rows.iter().enumerate() {
            let key = key.trim();
            let val = val.trim();
            let key_lines = self.measure_lines(key, font_size, inner_key_w, &self.body_font_bytes);
            let val_lines = self.measure_lines(val, font_size, inner_val_w, &self.body_font_bytes);
            let row_lines = key_lines.len().max(val_lines.len()).max(1);
            let max_lines_per_page =
                ((geometry.content_height() - cell_pad * 2.0) / line_h).floor() as usize;
            if max_lines_per_page == 0 {
                return Err(crate::Error::InvalidInput(format!(
                    "table row {idx} cannot fit one line in the page content area"
                )));
            }

            // Split an oversized row into continuation chunks instead of drawing
            // below the page. Each chunk has its own top separator; the final
            // chunk receives the table's bottom border.
            let mut line_offset = 0usize;
            while line_offset < row_lines {
                let chunk_lines = (row_lines - line_offset).min(max_lines_per_page);
                let row_h = chunk_lines as f32 * line_h + cell_pad * 2.0;
                self.ensure_space(row_h)?;

                let row_top_y = geometry.top_y(self.content_y);
                self.content_y += row_h;
                let row_bot_y = geometry.top_y(self.content_y);
                let page_num = self.current_page;
                let font = self.body_font;
                let final_chunk = line_offset + chunk_lines >= row_lines;

                {
                    let mut page = self.inner.page(page_num)?;
                    page.add_line(
                        [x_left, row_top_y],
                        [x_right, row_top_y],
                        border_color,
                        border_lw,
                        1.0,
                    )?;

                    for (i, line) in key_lines
                        .iter()
                        .skip(line_offset)
                        .take(chunk_lines)
                        .enumerate()
                    {
                        let y = row_top_y - cell_pad - font_size - i as f32 * line_h;
                        page.add_text(
                            line,
                            font,
                            [x_left + cell_pad, y],
                            font_size,
                            [0.0, 0.0, 0.0],
                        )?;
                    }

                    for (i, line) in val_lines
                        .iter()
                        .skip(line_offset)
                        .take(chunk_lines)
                        .enumerate()
                    {
                        let y = row_top_y - cell_pad - font_size - i as f32 * line_h;
                        page.add_text(line, font, [x_val, y], font_size, [0.0, 0.0, 0.0])?;
                    }

                    page.add_line(
                        [x_divider, row_top_y],
                        [x_divider, row_bot_y],
                        border_color,
                        border_lw,
                        1.0,
                    )?;

                    if idx == last_idx && final_chunk {
                        page.add_line(
                            [x_left, row_bot_y],
                            [x_right, row_bot_y],
                            border_color,
                            border_lw,
                            1.0,
                        )?;
                    }
                }
                line_offset += chunk_lines;
            }
        }

        self.content_y += self.options.paragraph_spacing;
        Ok(())
    }

    pub fn push_table(&mut self, rows: &[Vec<String>], options: TableOptions) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let columns = rows[0].len();
        if columns == 0 || rows.iter().any(|row| row.len() != columns) {
            return Err(crate::Error::InvalidInput(
                "table rows must have the same non-zero column count".into(),
            ));
        }
        if options.header_rows > rows.len() {
            return Err(crate::Error::InvalidInput(
                "table header_rows cannot exceed the row count".into(),
            ));
        }
        if !options.cell_padding.is_finite() || options.cell_padding < 0.0 {
            return Err(crate::Error::InvalidInput(
                "table cell_padding must be finite and non-negative".into(),
            ));
        }

        let geometry = self.geometry();
        let allocation = self.resolve_table_widths(rows, &options)?;
        let font_size = self.options.body_font_size;
        let line_h = geometry.line_height(font_size);
        let widths = allocation.widths;

        let mut x_boundaries = Vec::with_capacity(columns + 1);
        x_boundaries.push(self.active_margins.left);
        for width in &widths {
            x_boundaries.push(x_boundaries.last().copied().unwrap() + *width);
        }
        let border_color = options.border_color;
        let border_lw = options.border_width;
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
                let row_lines = row
                    .iter()
                    .enumerate()
                    .map(|(column, cell)| {
                        self.measure_lines(
                            cell.trim(),
                            font_size,
                            (widths[column] - options.cell_padding * 2.0).max(1.0),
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
        if options.keep_with_next
            && estimated_table_height <= geometry.content_height() + 0.1
            && estimated_table_height + self.options.paragraph_spacing + line_h
                <= geometry.content_height() + 0.1
            && self.content_y > 0.0
        {
            self.ensure_space(estimated_table_height + self.options.paragraph_spacing + line_h)?;
        }

        for (row_index, row) in rows.iter().enumerate() {
            let cell_lines: Vec<Vec<String>> = row
                .iter()
                .enumerate()
                .map(|(column, cell)| {
                    self.measure_lines(
                        cell.trim(),
                        font_size,
                        (widths[column] - options.cell_padding * 2.0).max(1.0),
                        &self.body_font_bytes,
                    )
                })
                .collect();
            let row_lines = cell_lines.iter().map(Vec::len).max().unwrap_or(1).max(1);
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
                    self.push_table(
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
                    // A repeated header is part of this table, not a separate
                    // block. Remove the nested call's trailing block spacing.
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
                for boundary in &x_boundaries {
                    page.add_line(
                        [*boundary, row_top_y],
                        [*boundary, row_bottom_y],
                        border_color,
                        border_lw,
                        1.0,
                    )?;
                }
                for (column, lines) in cell_lines.iter().enumerate() {
                    let x = x_boundaries[column] + options.cell_padding;
                    for (line, text) in lines.iter().skip(line_offset).take(chunk_lines).enumerate()
                    {
                        let y = row_top_y - options.cell_padding - font_size - line as f32 * line_h;
                        page.add_text(text, self.body_font, [x, y], font_size, [0.0, 0.0, 0.0])?;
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
