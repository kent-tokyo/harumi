//! Tables whose cells span rows.

use super::*;

impl FlowDocument {
    pub(in crate::flow) fn push_table_cells_with_rowspans(
        &mut self,
        rows: &[Vec<FlowTableCell>],
        options: TableOptions,
    ) -> Result<()> {
        #[derive(Clone)]
        struct PlacedCell {
            cell: FlowTableCell,
            row: usize,
            column: usize,
        }

        let column_count = rows[0].iter().map(|cell| cell.colspan).sum::<usize>();
        let mut occupied = vec![vec![false; column_count]; rows.len()];
        let mut placed = Vec::new();
        for (row_index, row) in rows.iter().enumerate() {
            let mut cursor = 0usize;
            for cell in row {
                while cursor < column_count && occupied[row_index][cursor] {
                    cursor += 1;
                }
                let col_end = cursor.checked_add(cell.colspan).ok_or_else(|| {
                    crate::Error::InvalidInput("table column span overflow".into())
                })?;
                let row_end = row_index
                    .checked_add(cell.rowspan)
                    .ok_or_else(|| crate::Error::InvalidInput("table row span overflow".into()))?;
                if col_end > column_count || row_end > rows.len() {
                    return Err(crate::Error::InvalidInput(
                        "table cell span exceeds the table grid".into(),
                    ));
                }
                for row_slot in occupied.iter().take(row_end).skip(row_index) {
                    if row_slot[cursor..col_end].iter().any(|occupied| *occupied) {
                        return Err(crate::Error::InvalidInput(
                            "table cell spans overlap another cell".into(),
                        ));
                    }
                }
                for row_slot in occupied.iter_mut().take(row_end).skip(row_index) {
                    for occupied in &mut row_slot[cursor..col_end] {
                        *occupied = true;
                    }
                }
                placed.push(PlacedCell {
                    cell: cell.clone(),
                    row: row_index,
                    column: cursor,
                });
                cursor = col_end;
            }
        }
        if occupied
            .iter()
            .any(|row| row.iter().any(|occupied| !occupied))
        {
            return Err(crate::Error::InvalidInput(
                "table cell spans leave an uncovered grid position".into(),
            ));
        }
        if options.header_rows > 0 {
            return Err(crate::Error::InvalidInput(
                "vertical-span tables do not support repeated header rows yet".into(),
            ));
        }

        let shadow_rows: Vec<Vec<String>> = (0..rows.len())
            .map(|row| {
                let mut shadow = vec![String::new(); column_count];
                for cell in placed.iter().filter(|cell| cell.row == row) {
                    shadow[cell.column] = cell.cell.text.clone();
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
        let font_bytes_owned = self.body_font_bytes.clone();
        let face = Face::parse(&font_bytes_owned, 0).ok();
        let mut row_heights = vec![line_h + options.cell_padding * 2.0; rows.len()];
        let mut measured = Vec::new();
        for cell in &placed {
            let end = cell.column + cell.cell.colspan;
            let padding = cell.cell.padding.unwrap_or(options.cell_padding);
            let width = (x_boundaries[end] - x_boundaries[cell.column] - padding * 2.0).max(1.0);
            let lines =
                self.measure_lines(cell.cell.text.trim(), font_size, width, &font_bytes_owned);
            let needed = lines.len().max(1) as f32 * line_h + padding * 2.0;
            let span_height: f32 = row_heights[cell.row..cell.row + cell.cell.rowspan]
                .iter()
                .sum();
            if cell.cell.rowspan == 1 {
                row_heights[cell.row] = row_heights[cell.row].max(needed);
            } else if span_height < needed {
                let extra = (needed - span_height) / cell.cell.rowspan as f32;
                for height in &mut row_heights[cell.row..cell.row + cell.cell.rowspan] {
                    *height += extra;
                }
            }
            measured.push((cell.clone(), padding, lines));
        }

        let table_height: f32 = row_heights.iter().sum();
        if table_height > geometry.content_height() + 0.1 {
            // Split the table into page-sized row segments. A cell that crosses
            // a segment boundary is represented by an empty continuation cell;
            // this preserves merged border geometry without duplicating text.
            // Very tall cell content still fails when one segment cannot fit.
            let mut segments = Vec::new();
            let mut segment_start = 0;
            while segment_start < rows.len() {
                let mut segment_end = segment_start + 1;
                let mut fitting_end = None;
                while segment_end <= rows.len() {
                    let segment_height: f32 = row_heights[segment_start..segment_end].iter().sum();
                    if segment_height <= geometry.content_height() + 0.1 {
                        fitting_end = Some(segment_end);
                    }
                    if segment_height > geometry.content_height() + 0.1 {
                        break;
                    }
                    segment_end += 1;
                }
                let Some(segment_end) = fitting_end else {
                    return Err(crate::Error::InvalidInput(
                        "vertical-span table contains a row group larger than one page".into(),
                    ));
                };
                segments.push((segment_start, segment_end));
                segment_start = segment_end;
            }

            let mut line_offsets = vec![0usize; measured.len()];
            for (index, (start, end)) in segments.iter().copied().enumerate() {
                let segment_rows: Vec<Vec<FlowTableCell>> = (start..end)
                    .map(|row| {
                        let mut cells: Vec<(usize, FlowTableCell)> = placed
                            .iter()
                            .enumerate()
                            .filter_map(|(placed_index, placed_cell)| {
                                let cell_end =
                                    (placed_cell.row + placed_cell.cell.rowspan).min(end);
                                let starts_here = placed_cell.row == row
                                    || (row == start && placed_cell.row < start);
                                (starts_here && cell_end > row).then(|| {
                                    let mut cell = placed_cell.cell.clone();
                                    let _padding = measured[placed_index].1;
                                    let line_start = line_offsets[placed_index];
                                    let cell_height: f32 = row_heights[row..cell_end].iter().sum();
                                    // The measured row budget includes padding once
                                    // for the whole span. Allocate by segment height
                                    // so continuation cells do not silently drop lines.
                                    let line_capacity =
                                        (cell_height / line_h).floor().max(1.0) as usize;
                                    let lines = &measured[placed_index].2;
                                    let line_end = (line_start + line_capacity).min(lines.len());
                                    if line_start < line_end {
                                        cell.text = lines[line_start..line_end].join("\n");
                                        line_offsets[placed_index] = line_end;
                                    } else {
                                        cell.text.clear();
                                    }
                                    cell.rowspan = cell_end - row;
                                    (placed_cell.column, cell)
                                })
                            })
                            .collect();
                        cells.sort_by_key(|(column, _)| *column);
                        cells.into_iter().map(|(_, cell)| cell).collect()
                    })
                    .collect();
                let mut segment_options = options.clone();
                segment_options.column_widths = TableColumnWidths::Fixed(widths.clone());
                if index + 1 != segments.len() {
                    segment_options.keep_with_next = false;
                }
                self.push_table_cells_with_rowspans(&segment_rows, segment_options)?;
            }
            return Ok(());
        }
        let pre_spacing = if self.content_y > 0.0 {
            self.options.paragraph_spacing
        } else {
            0.0
        };
        let following_line = if options.keep_with_next { line_h } else { 0.0 };
        self.ensure_space(
            pre_spacing + table_height + self.options.paragraph_spacing + following_line,
        )?;
        if self.content_y > 0.0 {
            self.content_y += pre_spacing;
        }
        let table_top = geometry.top_y(self.content_y);
        self.content_y += table_height;
        let mut row_tops = Vec::with_capacity(rows.len() + 1);
        row_tops.push(table_top);
        for height in &row_heights {
            row_tops.push(row_tops.last().copied().unwrap() - *height);
        }
        let mut page = self.inner.page(self.current_page)?;
        for (boundary, y) in row_tops.iter().copied().enumerate() {
            let mut start = 0usize;
            while start < column_count {
                let covered = if boundary == rows.len() {
                    false
                } else {
                    placed.iter().any(|cell| {
                        cell.row < boundary
                            && boundary < cell.row + cell.cell.rowspan
                            && cell.column <= start
                            && start < cell.column + cell.cell.colspan
                    })
                };
                let mut end = start + 1;
                while end < column_count {
                    let next_covered = if boundary == rows.len() {
                        false
                    } else {
                        placed.iter().any(|cell| {
                            cell.row < boundary
                                && boundary < cell.row + cell.cell.rowspan
                                && cell.column <= end
                                && end < cell.column + cell.cell.colspan
                        })
                    };
                    if next_covered != covered {
                        break;
                    }
                    end += 1;
                }
                if !covered {
                    page.add_line(
                        [x_boundaries[start], y],
                        [x_boundaries[end], y],
                        options.border_color,
                        options.border_width,
                        1.0,
                    )?;
                }
                start = end;
            }
        }
        for cell in &placed {
            let x0 = x_boundaries[cell.column];
            let x1 = x_boundaries[cell.column + cell.cell.colspan];
            let y0 = row_tops[cell.row];
            let y1 = row_tops[cell.row + cell.cell.rowspan];
            page.add_line(
                [x0, y0],
                [x0, y1],
                options.border_color,
                options.border_width,
                1.0,
            )?;
            page.add_line(
                [x1, y0],
                [x1, y1],
                options.border_color,
                options.border_width,
                1.0,
            )?;
        }
        for (cell, padding, lines) in measured {
            let x0 = x_boundaries[cell.column];
            let x1 = x_boundaries[cell.column + cell.cell.colspan];
            let y0 = row_tops[cell.row];
            let inner_width = (x1 - x0 - padding * 2.0).max(0.0);
            for (line_index, line) in lines.iter().enumerate() {
                let text_width = face
                    .as_ref()
                    .map(|face| geometry.text_width(line, face, font_size))
                    .unwrap_or(line.chars().count() as f32 * font_size * 0.5);
                let align_offset = match cell.cell.alignment {
                    TableCellAlignment::Left => 0.0,
                    TableCellAlignment::Center => (inner_width - text_width).max(0.0) / 2.0,
                    TableCellAlignment::Right => (inner_width - text_width).max(0.0),
                };
                page.add_text(
                    line,
                    self.body_font,
                    [
                        x0 + padding + align_offset,
                        y0 - padding - font_size - line_index as f32 * line_h,
                    ],
                    font_size,
                    [0.0, 0.0, 0.0],
                )?;
            }
        }
        self.content_y += self.options.paragraph_spacing;
        Ok(())
    }
}
