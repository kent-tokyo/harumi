//! Tables of plain string cells.

use super::rows::{Row, RowCell, RowTable, header_options};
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
        let widths = self.resolve_table_widths(rows, &options)?.widths;
        let font_size = self.options.body_font_size;
        let boundaries = column_boundaries(self.active_margins.left, &widths);
        let measured = rows
            .iter()
            .map(|row| Row {
                cells: row
                    .iter()
                    .enumerate()
                    .map(|(column, cell)| {
                        let width = (widths[column] - options.cell_padding * 2.0).max(1.0);
                        RowCell {
                            x: boundaries[column],
                            inner_width: width,
                            padding: options.cell_padding,
                            alignment: TableCellAlignment::Left,
                            lines: self.measure_lines(
                                cell.trim(),
                                font_size,
                                width,
                                &self.body_font_bytes,
                            ),
                            rules: Vec::new(),
                        }
                    })
                    .collect(),
                rules: boundaries.clone(),
            })
            .collect();
        let table = RowTable {
            rows: measured,
            edges: (boundaries[0], boundaries[columns]),
            options: &options,
            keep_together: false,
            geometry,
            font_size,
        };
        self.draw_rows(table, &mut |flow| {
            let header = header_options(&options, &widths);
            flow.push_table(&rows[..options.header_rows], header)
        })
    }
}
