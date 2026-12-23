//! Tables whose cells span rows.

use super::*;

/// A cell and the grid position of its top-left corner.
#[derive(Clone)]
struct PlacedCell {
    cell: FlowTableCell,
    row: usize,
    column: usize,
}

impl PlacedCell {
    fn row_end(&self) -> usize {
        self.row + self.cell.rowspan
    }

    fn column_end(&self) -> usize {
        self.column + self.cell.colspan
    }
}

/// A placed cell with its wrapped text.
struct MeasuredCell {
    placed: PlacedCell,
    padding: f32,
    lines: Vec<String>,
}

impl FlowDocument {
    pub(in crate::flow) fn push_table_cells_with_rowspans(
        &mut self,
        rows: &[Vec<FlowTableCell>],
        options: TableOptions,
    ) -> Result<()> {
        let column_count = rows[0].iter().map(|cell| cell.colspan).sum::<usize>();
        let placed = place_cells(rows, column_count)?;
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
        let widths = self.resolve_table_widths(&shadow_rows, &options)?.widths;
        let font_size = self.options.body_font_size;
        let line_h = geometry.line_height(font_size);
        let boundaries = column_boundaries(self.active_margins.left, &widths);

        // Spanning cells share the height they need beyond their rows.
        let mut row_heights = vec![line_h + options.cell_padding * 2.0; rows.len()];
        let mut measured = Vec::with_capacity(placed.len());
        for placed in &placed {
            let padding = placed.cell.padding.unwrap_or(options.cell_padding);
            let span = boundaries[placed.column_end()] - boundaries[placed.column];
            let lines = self.measure_lines(
                placed.cell.text.trim(),
                font_size,
                (span - padding * 2.0).max(1.0),
                &self.body_font_bytes,
            );
            let needed = lines.len().max(1) as f32 * line_h + padding * 2.0;
            let spanned = &mut row_heights[placed.row..placed.row_end()];
            let height: f32 = spanned.iter().sum();
            if placed.cell.rowspan == 1 {
                spanned[0] = spanned[0].max(needed);
            } else if height < needed {
                let extra = (needed - height) / placed.cell.rowspan as f32;
                spanned.iter_mut().for_each(|height| *height += extra);
            }
            measured.push(MeasuredCell {
                placed: placed.clone(),
                padding,
                lines,
            });
        }

        let table_height: f32 = row_heights.iter().sum();
        if table_height > geometry.content_height() + 0.1 {
            let segments = row_segments(&row_heights, geometry.content_height())?;
            let mut line_offsets = vec![0usize; measured.len()];
            for (index, &(start, end)) in segments.iter().enumerate() {
                let segment = segment_rows(
                    &measured,
                    &row_heights,
                    (start, end),
                    line_h,
                    &mut line_offsets,
                );
                let mut segment_options = options.clone();
                segment_options.column_widths = TableColumnWidths::Fixed(widths.clone());
                if index + 1 != segments.len() {
                    segment_options.keep_with_next = false;
                }
                self.push_table_cells_with_rowspans(&segment, segment_options)?;
            }
            return Ok(());
        }

        let following_line = if options.keep_with_next { line_h } else { 0.0 };
        let table_top = self.reserve_table(geometry, table_height, following_line)?;
        let mut row_tops = Vec::with_capacity(rows.len() + 1);
        row_tops.push(table_top);
        for height in &row_heights {
            row_tops.push(row_tops.last().copied().unwrap() - *height);
        }

        let face_bytes = self.body_font_bytes.clone();
        let face = Face::parse(&face_bytes, 0).ok();
        let body_font = self.body_font;
        let mut page = self.inner.page(self.current_page)?;
        draw_row_rules(&mut page, &placed, &boundaries, &row_tops, &options)?;
        for cell in &placed {
            let edges = (row_tops[cell.row], row_tops[cell.row_end()]);
            draw_vertical_rule(&mut page, boundaries[cell.column], edges, &options)?;
            draw_vertical_rule(&mut page, boundaries[cell.column_end()], edges, &options)?;
        }
        for MeasuredCell {
            placed,
            padding,
            lines,
        } in &measured
        {
            let x0 = boundaries[placed.column];
            let inner_width = (boundaries[placed.column_end()] - x0 - padding * 2.0).max(0.0);
            for (line_index, line) in lines.iter().enumerate() {
                let text_width = measured_width(face.as_ref(), geometry, line, font_size);
                let offset = aligned_offset(placed.cell.alignment, inner_width, text_width);
                let y = row_tops[placed.row] - padding - font_size - line_index as f32 * line_h;
                page.add_text(
                    line,
                    body_font,
                    [x0 + padding + offset, y],
                    font_size,
                    [0.0, 0.0, 0.0],
                )?;
            }
        }
        self.content_y += self.options.paragraph_spacing;
        Ok(())
    }
}

/// Assigns every cell its grid position, requiring the spans to tile the grid.
fn place_cells(rows: &[Vec<FlowTableCell>], column_count: usize) -> Result<Vec<PlacedCell>> {
    let invalid = |message: &str| crate::Error::InvalidInput(message.into());
    let mut occupied = vec![vec![false; column_count]; rows.len()];
    let mut placed = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        let mut cursor = 0usize;
        for cell in row {
            while cursor < column_count && occupied[row_index][cursor] {
                cursor += 1;
            }
            let col_end = cursor
                .checked_add(cell.colspan)
                .ok_or_else(|| invalid("table column span overflow"))?;
            let row_end = row_index
                .checked_add(cell.rowspan)
                .ok_or_else(|| invalid("table row span overflow"))?;
            if col_end > column_count || row_end > rows.len() {
                return Err(invalid("table cell span exceeds the table grid"));
            }
            for row_slot in &mut occupied[row_index..row_end] {
                let slots = &mut row_slot[cursor..col_end];
                if slots.iter().any(|&taken| taken) {
                    return Err(invalid("table cell spans overlap another cell"));
                }
                slots.fill(true);
            }
            placed.push(PlacedCell {
                cell: cell.clone(),
                row: row_index,
                column: cursor,
            });
            cursor = col_end;
        }
    }
    if occupied.iter().flatten().any(|&taken| !taken) {
        return Err(invalid("table cell spans leave an uncovered grid position"));
    }
    Ok(placed)
}

/// Splits the rows into page-sized `(start, end)` segments.
fn row_segments(row_heights: &[f32], page_height: f32) -> Result<Vec<(usize, usize)>> {
    let mut segments = Vec::new();
    let mut start = 0;
    while start < row_heights.len() {
        let end = (start + 1..=row_heights.len())
            .take_while(|&end| row_heights[start..end].iter().sum::<f32>() <= page_height + 0.1)
            .last()
            .ok_or_else(|| {
                crate::Error::InvalidInput(
                    "vertical-span table contains a row group larger than one page".into(),
                )
            })?;
        segments.push((start, end));
        start = end;
    }
    Ok(segments)
}

/// The rows of one segment as a table of its own. A cell that crosses the
/// segment boundary continues with its remaining lines, which keeps the merged
/// borders without repeating text.
fn segment_rows(
    measured: &[MeasuredCell],
    row_heights: &[f32],
    (start, end): (usize, usize),
    line_h: f32,
    line_offsets: &mut [usize],
) -> Vec<Vec<FlowTableCell>> {
    (start..end)
        .map(|row| {
            let mut cells: Vec<(usize, FlowTableCell)> = Vec::new();
            for (index, MeasuredCell { placed, lines, .. }) in measured.iter().enumerate() {
                let cell_end = placed.row_end().min(end);
                let starts_here = placed.row == row || (row == start && placed.row < start);
                if !starts_here || cell_end <= row {
                    continue;
                }
                // The measured row budget includes padding once for the whole
                // span. Allocate by segment height so continuation cells do not
                // silently drop lines.
                let height: f32 = row_heights[row..cell_end].iter().sum();
                let capacity = (height / line_h).floor().max(1.0) as usize;
                let line_start = line_offsets[index];
                let line_end = (line_start + capacity).min(lines.len());
                let mut cell = placed.cell.clone();
                if line_start < line_end {
                    cell.text = lines[line_start..line_end].join("\n");
                    line_offsets[index] = line_end;
                } else {
                    cell.text.clear();
                }
                cell.rowspan = cell_end - row;
                cells.push((placed.column, cell));
            }
            cells.sort_by_key(|(column, _)| *column);
            cells.into_iter().map(|(_, cell)| cell).collect()
        })
        .collect()
}

/// Draws the horizontal rules, leaving gaps where a cell spans across one.
fn draw_row_rules(
    page: &mut PageHandle<'_>,
    placed: &[PlacedCell],
    boundaries: &[f32],
    row_tops: &[f32],
    options: &TableOptions,
) -> Result<()> {
    let column_count = boundaries.len() - 1;
    for (boundary, &y) in row_tops.iter().enumerate() {
        let covered = |column: usize| {
            boundary + 1 < row_tops.len()
                && placed.iter().any(|cell| {
                    cell.row < boundary
                        && boundary < cell.row_end()
                        && cell.column <= column
                        && column < cell.column_end()
                })
        };
        let mut start = 0;
        while start < column_count {
            let skip = covered(start);
            let end = (start + 1..column_count)
                .find(|&column| covered(column) != skip)
                .unwrap_or(column_count);
            if !skip {
                draw_horizontal_rule(page, (boundaries[start], boundaries[end]), y, options)?;
            }
            start = end;
        }
    }
    Ok(())
}
