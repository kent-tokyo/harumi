//! Tables whose cells hold nested tables.

use super::widths::apply_table_width_constraints;
use super::*;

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
        if options.header_rows > rows.len() {
            return Err(crate::Error::InvalidInput(
                "table header_rows cannot exceed the row count".into(),
            ));
        }
        if options.header_rows > 0 {
            return Err(crate::Error::InvalidInput(
                "nested table blocks do not support repeated header rows yet".into(),
            ));
        }
        let column_count = rows[0]
            .iter()
            .try_fold(0usize, |sum, cell| sum.checked_add(cell.colspan))
            .ok_or_else(|| crate::Error::InvalidInput("table column count overflow".into()))?;
        if column_count == 0
            || rows.iter().any(|row| {
                row.is_empty()
                    || row
                        .iter()
                        .any(|cell| cell.colspan == 0 || cell.blocks.is_empty())
                    || row.iter().map(|cell| cell.colspan).sum::<usize>() != column_count
                    || row.iter().any(|cell| {
                        cell.padding
                            .is_some_and(|padding| !padding.is_finite() || padding < 0.0)
                    })
            })
        {
            return Err(crate::Error::InvalidInput(
                "nested table rows must have the same non-zero column count".into(),
            ));
        }

        let shadow_rows: Vec<Vec<String>> = rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| {
                        cell.blocks
                            .iter()
                            .map(FlowDocument::table_block_text)
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .collect()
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

        let cell_heights: Vec<Vec<f32>> = rows
            .iter()
            .map(|row| {
                row.iter()
                    .enumerate()
                    .map(|(cell_index, cell)| {
                        let start = row[..cell_index]
                            .iter()
                            .map(|candidate| candidate.colspan)
                            .sum::<usize>();
                        let end = start + cell.colspan;
                        let padding = cell.padding.unwrap_or(options.cell_padding);
                        self.measure_table_cell_blocks(
                            &cell.blocks,
                            (x_boundaries[end] - x_boundaries[start] - padding * 2.0).max(1.0),
                            line_h,
                            font_size,
                        )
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
        if row_heights
            .iter()
            .any(|height| *height > geometry.content_height() + 0.1)
        {
            if rows.len() != 1 {
                let paragraph_spacing = self.options.paragraph_spacing;
                self.options.paragraph_spacing = 0.0;
                let result = (|| {
                    for row in rows {
                        let mut row_options = options.clone();
                        row_options.column_widths = TableColumnWidths::Fixed(widths.clone());
                        row_options.keep_with_next = false;
                        row_options.header_rows = 0;
                        self.push_table_blocks(std::slice::from_ref(row), row_options)?;
                    }
                    Ok(())
                })();
                self.options.paragraph_spacing = paragraph_spacing;
                return result;
            }
            let oversized_cells: Vec<usize> = cell_heights[0]
                .iter()
                .enumerate()
                .filter_map(|(index, height)| {
                    (*height > geometry.content_height() + 0.1).then_some(index)
                })
                .collect();
            let mut child_splits = Vec::with_capacity(oversized_cells.len());
            for oversized_index in oversized_cells {
                let cell = &rows[0][oversized_index];
                let Some(FlowTableCellBlock::NestedTable {
                    rows: child_rows,
                    options: child_options,
                }) = (cell.blocks.len() == 1).then(|| &cell.blocks[0])
                else {
                    return Err(crate::Error::InvalidInput(
                        "an oversized nested cell must contain only one child table".into(),
                    ));
                };
                let outer_start = rows[0][..oversized_index]
                    .iter()
                    .map(|candidate| candidate.colspan)
                    .sum::<usize>();
                let outer_end = outer_start + cell.colspan;
                let outer_padding = cell.padding.unwrap_or(options.cell_padding);
                let child_layout = self.measure_nested_table(
                    child_rows,
                    child_options,
                    (x_boundaries[outer_end] - x_boundaries[outer_start] - outer_padding * 2.0)
                        .max(1.0),
                    line_h,
                    font_size,
                )?;
                let child_capacity = geometry.content_height() - outer_padding * 2.0;
                let mut chunks: Vec<Vec<Vec<FlowTableCell>>> = Vec::new();
                let mut chunk_start = 0usize;
                let mut chunk_height = 0.0;
                for (index, row_height) in child_layout.row_heights.iter().copied().enumerate() {
                    if row_height > child_capacity + 0.1 {
                        return Err(crate::Error::InvalidInput(
                            "nested child table row must fit on one page".into(),
                        ));
                    }
                    if chunk_height > 0.0 && chunk_height + row_height > child_capacity + 0.1 {
                        chunks.push(child_rows[chunk_start..index].to_vec());
                        chunk_start = index;
                        chunk_height = 0.0;
                    }
                    chunk_height += row_height;
                }
                if chunk_start < child_rows.len() {
                    chunks.push(child_rows[chunk_start..].to_vec());
                }
                let mut fixed_options = child_options.clone();
                fixed_options.column_widths = TableColumnWidths::Fixed(child_layout.widths.clone());
                child_splits.push(NestedChildSplit {
                    cell_index: oversized_index,
                    colspan: cell.colspan,
                    padding: outer_padding,
                    alignment: cell.alignment,
                    chunks,
                    options: fixed_options,
                });
            }
            let segment_count = child_splits
                .iter()
                .map(|split| split.chunks.len())
                .max()
                .unwrap_or(0);
            let paragraph_spacing = self.options.paragraph_spacing;
            self.options.paragraph_spacing = 0.0;
            let result = (|| {
                for chunk_index in 0..segment_count {
                    let mut segment_row = rows[0].clone();
                    for (index, segment_cell) in segment_row.iter_mut().enumerate() {
                        if let Some(split) =
                            child_splits.iter().find(|split| split.cell_index == index)
                        {
                            if let Some(chunk) = split.chunks.get(chunk_index) {
                                *segment_cell = FlowTableBlockCell::nested_table(
                                    chunk.clone(),
                                    split.options.clone(),
                                )
                                .with_colspan(split.colspan)
                                .with_padding(split.padding)
                                .with_alignment(split.alignment);
                            } else {
                                segment_cell.blocks = vec![FlowTableCellBlock::Text(String::new())];
                            }
                        } else if chunk_index > 0 {
                            segment_cell.blocks = vec![FlowTableCellBlock::Text(String::new())];
                        }
                    }
                    let mut segment_options = options.clone();
                    segment_options.column_widths = TableColumnWidths::Fixed(widths.clone());
                    segment_options.keep_with_next = false;
                    segment_options.header_rows = 0;
                    self.push_table_blocks(&[segment_row], segment_options)?;
                }
                Ok(())
            })();
            self.options.paragraph_spacing = paragraph_spacing;
            return result;
        }
        if table_height > geometry.content_height() + 0.1 {
            if row_heights
                .iter()
                .any(|height| *height > geometry.content_height() + 0.1)
            {
                return Err(crate::Error::InvalidInput(
                    "nested table block row must fit on one page; use push_table_cells for split cells"
                        .into(),
                ));
            }
            let mut segment_options = options.clone();
            segment_options.column_widths = TableColumnWidths::Fixed(widths);
            segment_options.keep_with_next = false;
            segment_options.header_rows = 0;
            let paragraph_spacing = self.options.paragraph_spacing;
            self.options.paragraph_spacing = 0.0;
            let result = (|| {
                for row in rows {
                    self.push_table_blocks(std::slice::from_ref(row), segment_options.clone())?;
                }
                Ok(())
            })();
            self.options.paragraph_spacing = paragraph_spacing;
            return result;
        }
        let following_line = if options.keep_with_next { line_h } else { 0.0 };
        let pre_spacing = if self.content_y > 0.0 {
            self.options.paragraph_spacing
        } else {
            0.0
        };
        self.ensure_space(
            pre_spacing + table_height + self.options.paragraph_spacing + following_line,
        )?;
        if self.content_y > 0.0 {
            self.content_y += pre_spacing;
        }
        let table_top = geometry.top_y(self.content_y);
        self.content_y += table_height;
        let row_tops: Vec<f32> = std::iter::once(table_top)
            .chain(row_heights.iter().scan(table_top, |top, height| {
                *top -= *height;
                Some(*top)
            }))
            .collect();
        for (row_index, row) in rows.iter().enumerate() {
            let y_top = row_tops[row_index];
            let y_bottom = row_tops[row_index + 1];
            self.inner.page(self.current_page)?.add_line(
                [x_boundaries[0], y_top],
                [*x_boundaries.last().unwrap(), y_top],
                options.border_color,
                options.border_width,
                1.0,
            )?;
            let mut column = 0usize;
            for cell in row {
                let start = column;
                let end = start + cell.colspan;
                column = end;
                self.inner.page(self.current_page)?.add_line(
                    [x_boundaries[start], y_top],
                    [x_boundaries[start], y_bottom],
                    options.border_color,
                    options.border_width,
                    1.0,
                )?;
                self.inner.page(self.current_page)?.add_line(
                    [x_boundaries[end], y_top],
                    [x_boundaries[end], y_bottom],
                    options.border_color,
                    options.border_width,
                    1.0,
                )?;
                let padding = cell.padding.unwrap_or(options.cell_padding);
                self.render_table_cell_blocks(
                    &cell.blocks,
                    TableCellRenderSpec {
                        x: x_boundaries[start] + padding,
                        top: y_top - padding,
                        width: (x_boundaries[end] - x_boundaries[start] - padding * 2.0).max(1.0),
                        line_h,
                        font_size,
                        alignment: cell.alignment,
                    },
                )?;
            }
            self.inner.page(self.current_page)?.add_line(
                [x_boundaries[0], y_bottom],
                [*x_boundaries.last().unwrap(), y_bottom],
                options.border_color,
                options.border_width,
                1.0,
            )?;
        }
        self.content_y += self.options.paragraph_spacing;
        Ok(())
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
        let face = Face::parse(&self.body_font_bytes, 0).ok();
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
                    for line in lines {
                        let text_width = face
                            .as_ref()
                            .map(|face| self.geometry().text_width(&line, face, spec.font_size))
                            .unwrap_or(line.chars().count() as f32 * spec.font_size * 0.5);
                        let offset = match spec.alignment {
                            TableCellAlignment::Left => 0.0,
                            TableCellAlignment::Center => (spec.width - text_width).max(0.0) / 2.0,
                            TableCellAlignment::Right => (spec.width - text_width).max(0.0),
                        };
                        self.inner.page(self.current_page)?.add_text(
                            &line,
                            self.body_font,
                            [
                                spec.x + offset,
                                cursor - spec.font_size + self.options.baseline_offset,
                            ],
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
                    let mut boundaries = Vec::with_capacity(layout.widths.len() + 1);
                    boundaries.push(spec.x);
                    for nested_width in &layout.widths {
                        boundaries.push(boundaries.last().copied().unwrap() + nested_width);
                    }
                    let nested_top = cursor;
                    let mut row_top = nested_top;
                    for (row_index, row) in layout.lines.iter().enumerate() {
                        let row_bottom = row_top - layout.row_heights[row_index];
                        self.inner.page(self.current_page)?.add_line(
                            [boundaries[0], row_top],
                            [*boundaries.last().unwrap(), row_top],
                            options.border_color,
                            options.border_width,
                            1.0,
                        )?;
                        for (column, cell_lines) in row.iter().enumerate() {
                            self.inner.page(self.current_page)?.add_line(
                                [boundaries[column], row_top],
                                [boundaries[column], row_bottom],
                                options.border_color,
                                options.border_width,
                                1.0,
                            )?;
                            let padding = rows[row_index][column]
                                .padding
                                .unwrap_or(options.cell_padding);
                            let inner_width =
                                (boundaries[column + 1] - boundaries[column] - padding * 2.0)
                                    .max(0.0);
                            for (line_index, line) in cell_lines.iter().enumerate() {
                                let text_width = face
                                    .as_ref()
                                    .map(|face| {
                                        self.geometry().text_width(line, face, spec.font_size)
                                    })
                                    .unwrap_or(line.chars().count() as f32 * spec.font_size * 0.5);
                                let align_offset = match rows[row_index][column].alignment {
                                    TableCellAlignment::Left => 0.0,
                                    TableCellAlignment::Center => {
                                        (inner_width - text_width).max(0.0) / 2.0
                                    }
                                    TableCellAlignment::Right => {
                                        (inner_width - text_width).max(0.0)
                                    }
                                };
                                self.inner.page(self.current_page)?.add_text(
                                    line,
                                    self.body_font,
                                    [
                                        boundaries[column] + padding + align_offset,
                                        row_top
                                            - padding
                                            - spec.font_size
                                            - line_index as f32 * spec.line_h
                                            + self.options.baseline_offset,
                                    ],
                                    spec.font_size,
                                    [0.0, 0.0, 0.0],
                                )?;
                            }
                        }
                        self.inner.page(self.current_page)?.add_line(
                            [*boundaries.last().unwrap(), row_top],
                            [*boundaries.last().unwrap(), row_bottom],
                            options.border_color,
                            options.border_width,
                            1.0,
                        )?;
                        self.inner.page(self.current_page)?.add_line(
                            [boundaries[0], row_bottom],
                            [*boundaries.last().unwrap(), row_bottom],
                            options.border_color,
                            options.border_width,
                            1.0,
                        )?;
                        row_top = row_bottom;
                    }
                    cursor = row_top;
                }
            }
        }
        Ok(())
    }
}
