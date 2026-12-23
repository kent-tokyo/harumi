//! Tables whose cells hold nested tables.

use super::MAX_SPAN;
use super::widths::apply_table_width_constraints;
use super::*;

/// A child table with its measurements.
struct NestedTable<'a> {
    rows: &'a [Vec<FlowTableCell>],
    options: &'a TableOptions,
    layout: NestedTableLayout,
}

#[derive(Clone, Debug)]
struct NestedTableLayout {
    widths: Vec<f32>,
    lines: Vec<Vec<Vec<String>>>,
    row_heights: Vec<f32>,
}

#[derive(Clone, Debug)]
struct NestedChildSplit {
    cell_index: usize,
    colspan: usize,
    padding: f32,
    alignment: TableCellAlignment,
    chunks: Vec<Vec<Vec<FlowTableCell>>>,
    options: TableOptions,
}

#[derive(Clone, Copy, Debug)]
struct TableCellRenderSpec {
    x: f32,
    top: f32,
    width: f32,
    line_h: f32,
    font_size: f32,
    alignment: TableCellAlignment,
}

impl FlowDocument {
    /// Appends a single-page table whose cells can contain nested table blocks.
    ///
    /// This additive API supports one nested-table level, outer colspans, and
    /// text/table block sequences. Outer rowspans are not accepted yet. Long
    /// outer tables split at row boundaries; oversized parent rows may also
    /// split one or more child tables alongside sibling cells.
    pub fn push_table_blocks(
        &mut self,
        rows: &[Vec<FlowTableBlockCell>],
        options: TableOptions,
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let column_count = validate_block_rows(rows, &options)?;
        let shadow_rows: Vec<Vec<String>> = rows
            .iter()
            .map(|row| {
                // A spanning cell counts towards the width of its first column.
                let mut shadow = vec![String::new(); column_count];
                let mut column = 0;
                for cell in row {
                    let texts = cell.blocks.iter().map(FlowDocument::table_block_text);
                    shadow[column] = texts.collect::<Vec<_>>().join("\n");
                    column += cell.colspan;
                }
                shadow
            })
            .collect();
        let geometry = self.geometry();
        let widths = self.resolve_table_widths(&shadow_rows, &options)?.widths;
        let font_size = self.options.body_font_size;
        let line_h = geometry.line_height(font_size);
        let boundaries = column_boundaries(self.active_margins.left, &widths);

        let cell_heights: Vec<Vec<f32>> = rows
            .iter()
            .map(|row| {
                cell_edges(row, &boundaries)
                    .map(|(cell, x0, x1)| {
                        let padding = cell.padding.unwrap_or(options.cell_padding);
                        let width = (x1 - x0 - padding * 2.0).max(1.0);
                        self.measure_table_cell_blocks(&cell.blocks, width, line_h, font_size)
                            .map(|height| height + padding * 2.0)
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        let row_heights: Vec<f32> = cell_heights
            .iter()
            .map(|heights| {
                heights
                    .iter()
                    .copied()
                    .max_by(f32::total_cmp)
                    .unwrap_or(line_h)
            })
            .collect();
        let table_height: f32 = row_heights.iter().sum();
        let page_height = geometry.content_height() + 0.1;
        let oversized = row_heights.iter().any(|height| *height > page_height);
        if oversized && rows.len() == 1 {
            let segments =
                self.split_oversized_row(&rows[0], &cell_heights[0], &boundaries, &options)?;
            return self.push_rows_separately(&segments, widths, &options);
        }
        if oversized || table_height > page_height {
            return self.push_rows_separately(rows, widths, &options);
        }

        let following_line = if options.keep_with_next { line_h } else { 0.0 };
        let mut y_top = self.reserve_table(geometry, table_height, following_line)?;
        let edges = (boundaries[0], boundaries[widths.len()]);
        for (row, height) in rows.iter().zip(&row_heights) {
            let y_bottom = y_top - *height;
            let mut page = self.inner.page(self.current_page)?;
            draw_horizontal_rule(&mut page, edges, y_top, &options)?;
            for (cell, x0, x1) in cell_edges(row, &boundaries) {
                let mut page = self.inner.page(self.current_page)?;
                draw_vertical_rule(&mut page, x0, (y_top, y_bottom), &options)?;
                draw_vertical_rule(&mut page, x1, (y_top, y_bottom), &options)?;
                let padding = cell.padding.unwrap_or(options.cell_padding);
                self.render_table_cell_blocks(
                    &cell.blocks,
                    TableCellRenderSpec {
                        x: x0 + padding,
                        top: y_top - padding,
                        width: (x1 - x0 - padding * 2.0).max(1.0),
                        line_h,
                        font_size,
                        alignment: cell.alignment,
                    },
                )?;
            }
            let mut page = self.inner.page(self.current_page)?;
            draw_horizontal_rule(&mut page, edges, y_bottom, &options)?;
            y_top = y_bottom;
        }
        self.content_y += self.options.paragraph_spacing;
        Ok(())
    }

    /// Pushes each row as its own table with the shared column `widths`, with
    /// no spacing between them.
    fn push_rows_separately(
        &mut self,
        rows: &[Vec<FlowTableBlockCell>],
        widths: Vec<f32>,
        options: &TableOptions,
    ) -> Result<()> {
        let mut row_options = options.clone();
        row_options.column_widths = TableColumnWidths::Fixed(widths);
        row_options.keep_with_next = false;
        row_options.header_rows = 0;
        let paragraph_spacing = self.options.paragraph_spacing;
        self.options.paragraph_spacing = 0.0;
        let result = rows.iter().try_for_each(|row| {
            self.push_table_blocks(std::slice::from_ref(row), row_options.clone())
        });
        self.options.paragraph_spacing = paragraph_spacing;
        result
    }

    /// Splits a row taller than a page into page-sized rows. Each oversized
    /// cell must hold a single child table, which is divided between its rows;
    /// the other cells keep their content in the first segment.
    fn split_oversized_row(
        &self,
        row: &[FlowTableBlockCell],
        cell_heights: &[f32],
        boundaries: &[f32],
        options: &TableOptions,
    ) -> Result<Vec<Vec<FlowTableBlockCell>>> {
        let geometry = self.geometry();
        let font_size = self.options.body_font_size;
        let line_h = geometry.line_height(font_size);
        let mut child_splits = Vec::new();
        for (index, (cell, x0, x1)) in cell_edges(row, boundaries).enumerate() {
            if cell_heights[index] <= geometry.content_height() + 0.1 {
                continue;
            }
            let Some(FlowTableCellBlock::NestedTable {
                rows: child_rows,
                options: child_options,
            }) = (cell.blocks.len() == 1).then(|| &cell.blocks[0])
            else {
                return Err(crate::Error::InvalidInput(
                    "an oversized nested cell must contain only one child table".into(),
                ));
            };
            let padding = cell.padding.unwrap_or(options.cell_padding);
            let child_layout = self.measure_nested_table(
                child_rows,
                child_options,
                (x1 - x0 - padding * 2.0).max(1.0),
                line_h,
                font_size,
            )?;
            let capacity = geometry.content_height() - padding * 2.0;
            let chunks = chunk_rows(child_rows, &child_layout.row_heights, capacity)?;
            let mut fixed_options = child_options.clone();
            fixed_options.column_widths = TableColumnWidths::Fixed(child_layout.widths);
            child_splits.push(NestedChildSplit {
                cell_index: index,
                colspan: cell.colspan,
                padding,
                alignment: cell.alignment,
                chunks,
                options: fixed_options,
            });
        }

        let segment_count = child_splits.iter().map(|split| split.chunks.len()).max();
        let empty = || vec![FlowTableCellBlock::Text(String::new())];
        Ok((0..segment_count.unwrap_or(0))
            .map(|chunk_index| {
                let mut segment = row.to_vec();
                for (index, segment_cell) in segment.iter_mut().enumerate() {
                    if let Some(split) = child_splits.iter().find(|s| s.cell_index == index) {
                        match split.chunks.get(chunk_index) {
                            Some(chunk) => {
                                *segment_cell = FlowTableBlockCell::nested_table(
                                    chunk.clone(),
                                    split.options.clone(),
                                )
                                .with_colspan(split.colspan)
                                .with_padding(split.padding)
                                .with_alignment(split.alignment);
                            }
                            None => segment_cell.blocks = empty(),
                        }
                    } else if chunk_index > 0 {
                        segment_cell.blocks = empty();
                    }
                }
                segment
            })
            .collect())
    }

    fn table_block_text(block: &FlowTableCellBlock) -> String {
        match block {
            FlowTableCellBlock::Text(text) => text.clone(),
            FlowTableCellBlock::NestedTable { rows, .. } => rows
                .iter()
                .flat_map(|row| row.iter().map(|cell| cell.text.clone()))
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    fn measure_table_cell_blocks(
        &self,
        blocks: &[FlowTableCellBlock],
        width: f32,
        line_h: f32,
        font_size: f32,
    ) -> Result<f32> {
        blocks.iter().try_fold(0.0, |height, block| match block {
            FlowTableCellBlock::Text(text) => Ok(height
                + self
                    .measure_lines(text.trim(), font_size, width, &self.body_font_bytes)
                    .len()
                    .max(1) as f32
                    * line_h),
            FlowTableCellBlock::NestedTable { rows, options } => {
                let layout = self.measure_nested_table(rows, options, width, line_h, font_size)?;
                Ok(height + layout.row_heights.into_iter().sum::<f32>())
            }
        })
    }

    fn measure_nested_table(
        &self,
        rows: &[Vec<FlowTableCell>],
        options: &TableOptions,
        available_width: f32,
        line_h: f32,
        font_size: f32,
    ) -> Result<NestedTableLayout> {
        if rows.is_empty() {
            return Ok(NestedTableLayout {
                widths: Vec::new(),
                lines: Vec::new(),
                row_heights: Vec::new(),
            });
        }
        let columns = rows[0].len();
        if columns == 0
            || rows.iter().any(|row| {
                row.len() != columns
                    || row
                        .iter()
                        .any(|cell| cell.colspan != 1 || cell.rowspan != 1)
            })
        {
            return Err(crate::Error::InvalidInput(
                "nested tables currently require rectangular cells without spans".into(),
            ));
        }
        if !options.cell_padding.is_finite() || options.cell_padding < 0.0 {
            return Err(crate::Error::InvalidInput(
                "nested table cell_padding must be finite and non-negative".into(),
            ));
        }
        if options
            .border_color
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0 || *value > 1.0)
            || !options.border_width.is_finite()
            || options.border_width < 0.0
        {
            return Err(crate::Error::InvalidInput(
                "nested table border color must be RGB in 0..=1 and width non-negative".into(),
            ));
        }
        let shadow: Vec<Vec<String>> = rows
            .iter()
            .map(|row| row.iter().map(|cell| cell.text.clone()).collect())
            .collect();
        let widths = self.resolve_nested_widths(&shadow, options, available_width)?;
        let lines: Vec<Vec<Vec<String>>> = rows
            .iter()
            .map(|row| {
                row.iter()
                    .enumerate()
                    .map(|(column, cell)| {
                        let padding = cell.padding.unwrap_or(options.cell_padding);
                        self.measure_lines(
                            cell.text.trim(),
                            font_size,
                            (widths[column] - padding * 2.0).max(1.0),
                            &self.body_font_bytes,
                        )
                    })
                    .collect()
            })
            .collect();
        let row_heights = lines
            .iter()
            .enumerate()
            .map(|(row_index, row)| {
                row.iter()
                    .enumerate()
                    .map(|(column, cell_lines)| {
                        let padding = rows[row_index][column]
                            .padding
                            .unwrap_or(options.cell_padding);
                        cell_lines.len().max(1) as f32 * line_h + padding * 2.0
                    })
                    .fold(line_h + options.cell_padding * 2.0, f32::max)
            })
            .collect();
        Ok(NestedTableLayout {
            widths,
            lines,
            row_heights,
        })
    }

    fn resolve_nested_widths(
        &self,
        rows: &[Vec<String>],
        options: &TableOptions,
        available_width: f32,
    ) -> Result<Vec<f32>> {
        let columns = rows[0].len();
        let widths = match &options.column_widths {
            TableColumnWidths::Fixed(widths)
                if widths.len() == columns
                    && widths.iter().all(|width| width.is_finite() && *width > 0.0)
                    && widths.iter().sum::<f32>() <= available_width + 0.1 =>
            {
                widths.clone()
            }
            TableColumnWidths::Fixed(_) => {
                return Err(crate::Error::InvalidInput(
                    "nested fixed table widths must fit the parent cell".into(),
                ));
            }
            TableColumnWidths::Fractions(fractions)
                if fractions.len() == columns
                    && fractions
                        .iter()
                        .all(|fraction| fraction.is_finite() && *fraction >= 0.0)
                    && fractions.iter().sum::<f32>() > 0.0 =>
            {
                let total = fractions.iter().sum::<f32>();
                fractions
                    .iter()
                    .map(|fraction| available_width * *fraction / total)
                    .collect()
            }
            TableColumnWidths::Fractions(_) => {
                return Err(crate::Error::InvalidInput(
                    "nested fractional widths must match the column count and have a positive total".into(),
                ));
            }
            TableColumnWidths::Intrinsic => {
                let mut natural = vec![options.cell_padding * 2.0; columns];
                for row in rows {
                    for (column, text) in row.iter().enumerate() {
                        natural[column] = natural[column].max(
                            self.body_text_width(text.trim(), self.options.body_font_size)
                                + options.cell_padding * 2.0,
                        );
                    }
                }
                let total = natural.iter().sum::<f32>();
                if total > available_width {
                    let scale = available_width / total;
                    natural.iter_mut().for_each(|width| *width *= scale);
                }
                natural
            }
        };
        let target = widths.iter().sum();
        apply_table_width_constraints(
            widths,
            target,
            options.min_column_widths.as_deref(),
            options.max_column_widths.as_deref(),
            columns,
        )
    }

    fn render_table_cell_blocks(
        &mut self,
        blocks: &[FlowTableCellBlock],
        spec: TableCellRenderSpec,
    ) -> Result<()> {
        let face_bytes = self.body_font_bytes.clone();
        let face = Face::parse(&face_bytes, 0).ok();
        let mut cursor = spec.top;
        for block in blocks {
            match block {
                FlowTableCellBlock::Text(text) => {
                    let lines = self.measure_lines(
                        text.trim(),
                        spec.font_size,
                        spec.width,
                        &self.body_font_bytes,
                    );
                    let geometry = self.geometry();
                    let baseline_offset = self.options.baseline_offset;
                    let body_font = self.body_font;
                    let mut page = self.inner.page(self.current_page)?;
                    for line in lines {
                        let text_width =
                            measured_width(face.as_ref(), geometry, &line, spec.font_size);
                        let offset = aligned_offset(spec.alignment, spec.width, text_width);
                        page.add_text(
                            &line,
                            body_font,
                            [spec.x + offset, cursor - spec.font_size + baseline_offset],
                            spec.font_size,
                            [0.0, 0.0, 0.0],
                        )?;
                        cursor -= spec.line_h;
                    }
                }
                FlowTableCellBlock::NestedTable { rows, options } => {
                    let layout = self.measure_nested_table(
                        rows,
                        options,
                        spec.width,
                        spec.line_h,
                        spec.font_size,
                    )?;
                    let table = NestedTable {
                        rows,
                        options,
                        layout,
                    };
                    cursor = self.render_nested_table(table, face.as_ref(), spec, cursor)?;
                }
            }
        }
        Ok(())
    }

    /// Draws a measured child table with its top edge at `top` and returns the
    /// y of its bottom edge.
    fn render_nested_table(
        &mut self,
        table: NestedTable<'_>,
        face: Option<&Face<'_>>,
        spec: TableCellRenderSpec,
        top: f32,
    ) -> Result<f32> {
        let NestedTable {
            rows,
            options,
            layout,
        } = table;
        let geometry = self.geometry();
        let baseline_offset = self.options.baseline_offset;
        let body_font = self.body_font;
        let boundaries = column_boundaries(spec.x, &layout.widths);
        let edges = (boundaries[0], boundaries[layout.widths.len()]);
        let mut page = self.inner.page(self.current_page)?;
        let mut row_top = top;
        for (row_index, row) in layout.lines.iter().enumerate() {
            let row_bottom = row_top - layout.row_heights[row_index];
            draw_horizontal_rule(&mut page, edges, row_top, options)?;
            for (column, cell_lines) in row.iter().enumerate() {
                let cell = &rows[row_index][column];
                draw_vertical_rule(
                    &mut page,
                    boundaries[column],
                    (row_top, row_bottom),
                    options,
                )?;
                let padding = cell.padding.unwrap_or(options.cell_padding);
                let inner_width =
                    (boundaries[column + 1] - boundaries[column] - padding * 2.0).max(0.0);
                for (line_index, line) in cell_lines.iter().enumerate() {
                    let text_width = measured_width(face, geometry, line, spec.font_size);
                    let offset = aligned_offset(cell.alignment, inner_width, text_width);
                    let y = row_top - padding - spec.font_size - line_index as f32 * spec.line_h
                        + baseline_offset;
                    page.add_text(
                        line,
                        body_font,
                        [boundaries[column] + padding + offset, y],
                        spec.font_size,
                        [0.0, 0.0, 0.0],
                    )?;
                }
            }
            draw_vertical_rule(&mut page, edges.1, (row_top, row_bottom), options)?;
            draw_horizontal_rule(&mut page, edges, row_bottom, options)?;
            row_top = row_bottom;
        }
        Ok(row_top)
    }
}

/// Checks the shape of the rows and returns their column count.
fn validate_block_rows(rows: &[Vec<FlowTableBlockCell>], options: &TableOptions) -> Result<usize> {
    let invalid = |message: &str| crate::Error::InvalidInput(message.into());
    if options.header_rows > rows.len() {
        return Err(invalid("table header_rows cannot exceed the row count"));
    }
    if options.header_rows > 0 {
        return Err(invalid(
            "nested table blocks do not support repeated header rows yet",
        ));
    }
    if rows.iter().flatten().any(|cell| cell.colspan > MAX_SPAN)
        || rows[0].iter().map(|cell| cell.colspan).sum::<usize>() > MAX_SPAN
    {
        return Err(invalid("table column count overflow"));
    }
    let column_count = rows[0]
        .iter()
        .try_fold(0usize, |sum, cell| sum.checked_add(cell.colspan))
        .ok_or_else(|| invalid("table column count overflow"))?;
    let valid_cell = |cell: &FlowTableBlockCell| {
        cell.colspan != 0
            && !cell.blocks.is_empty()
            && cell
                .padding
                .is_none_or(|padding| padding.is_finite() && padding >= 0.0)
    };
    if column_count == 0
        || rows.iter().any(|row| {
            row.is_empty()
                || !row.iter().all(valid_cell)
                || row.iter().map(|cell| cell.colspan).sum::<usize>() != column_count
        })
    {
        return Err(invalid(
            "nested table rows must have the same non-zero column count",
        ));
    }
    Ok(column_count)
}

/// Each cell of a row with its left and right edge.
fn cell_edges<'a>(
    row: &'a [FlowTableBlockCell],
    boundaries: &'a [f32],
) -> impl Iterator<Item = (&'a FlowTableBlockCell, f32, f32)> {
    row.iter().scan(0, move |column, cell| {
        let start = *column;
        *column += cell.colspan;
        Some((cell, boundaries[start], boundaries[*column]))
    })
}

/// Groups child table rows into runs no taller than `capacity`.
fn chunk_rows(
    rows: &[Vec<FlowTableCell>],
    row_heights: &[f32],
    capacity: f32,
) -> Result<Vec<Vec<Vec<FlowTableCell>>>> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut height = 0.0;
    for (index, row_height) in row_heights.iter().copied().enumerate() {
        if row_height > capacity + 0.1 {
            return Err(crate::Error::InvalidInput(
                "nested child table row must fit on one page".into(),
            ));
        }
        if height > 0.0 && height + row_height > capacity + 0.1 {
            chunks.push(rows[start..index].to_vec());
            start = index;
            height = 0.0;
        }
        height += row_height;
    }
    if start < rows.len() {
        chunks.push(rows[start..].to_vec());
    }
    Ok(chunks)
}
