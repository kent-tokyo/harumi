//! Tables whose cells span columns.

use super::MAX_SPAN;
use super::rows::{Row, RowCell, RowTable, header_options};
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
        if rows.iter().flatten().any(|cell| cell.colspan > MAX_SPAN)
            || rows[0].iter().map(|cell| cell.colspan).sum::<usize>() > MAX_SPAN
        {
            return Err(crate::Error::InvalidInput(
                "table column count overflow".into(),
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
        let widths = self.resolve_table_widths(&shadow_rows, &options)?.widths;
        let font_size = self.options.body_font_size;
        let boundaries = column_boundaries(self.active_margins.left, &widths);
        let measured = rows
            .iter()
            .map(|row| self.measure_spanned_row(row, &boundaries, &options, font_size))
            .collect();
        let table = RowTable {
            rows: measured,
            edges: (boundaries[0], boundaries[column_count]),
            options: &options,
            keep_together,
            geometry,
            font_size,
        };
        self.draw_rows(table, &mut |flow| {
            let header = header_options(&options, &widths);
            flow.push_table_cells(&rows[..options.header_rows], header)
        })
    }

    fn measure_spanned_row(
        &self,
        row: &[FlowTableCell],
        boundaries: &[f32],
        options: &TableOptions,
        font_size: f32,
    ) -> Row {
        let mut column = 0;
        let mut cells = Vec::with_capacity(row.len());
        for cell in row {
            let (x0, x1) = (boundaries[column], boundaries[column + cell.colspan]);
            column += cell.colspan;
            let padding = cell.padding.unwrap_or(options.cell_padding);
            let width = x1 - x0 - padding * 2.0;
            cells.push(RowCell {
                x: x0,
                inner_width: width.max(0.0),
                padding,
                alignment: cell.alignment,
                lines: self.measure_lines(
                    cell.text.trim(),
                    font_size,
                    width.max(1.0),
                    &self.body_font_bytes,
                ),
                rules: vec![x0, x1],
            });
        }
        Row {
            cells,
            rules: Vec::new(),
        }
    }
}
