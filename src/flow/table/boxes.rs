//! Recursive layout for HTML tables with nested tables or column width hints.
//!
//! A table is first laid out as if the page were endlessly tall, into text
//! lines and rules; those are then cut into pages between text lines.

use super::widths::fit_widths;
use super::*;

/// Deepest table nesting drawn as tables; deeper content is flowed as text.
const MAX_TABLE_DEPTH: usize = 8;

/// Wraps text for a cell of the given width.
fn wrap_lines(face: &Face<'_>, text: &str, font_size: f32, width: f32) -> Vec<String> {
    text.split('\n')
        .flat_map(|line| wrap_paragraph_with_fallback(line, face, None, font_size, width))
        .collect()
}

/// A requested column width.
#[derive(Clone, Copy, Debug)]
pub(in crate::flow) enum WidthHint {
    Points(f32),
    /// Percentage of the width available to the table.
    Percent(f32),
}

#[derive(Debug, Default)]
pub(in crate::flow) struct BoxTable {
    /// Width hints by column; may be shorter or longer than the column count.
    pub hints: Vec<Option<WidthHint>>,
    pub rows: Vec<Vec<BoxCell>>,
}

#[derive(Debug)]
pub(in crate::flow) struct BoxCell {
    pub colspan: usize,
    pub rowspan: usize,
    pub padding: Option<f32>,
    pub alignment: TableCellAlignment,
    pub blocks: Vec<BoxBlock>,
}

#[derive(Debug)]
pub(in crate::flow) enum BoxBlock {
    Text(String),
    Table(BoxTable),
}

/// A cell at its grid position.
struct Placed<'t> {
    cell: &'t BoxCell,
    row: usize,
    column: usize,
    colspan: usize,
    rowspan: usize,
}

/// Lines and rules, with `y` growing downwards from the top of the box.
#[derive(Default)]
struct Drawing {
    /// (x, top, text)
    texts: Vec<(f32, f32, String)>,
    /// (left, right, y)
    horizontal: Vec<(f32, f32, f32)>,
    /// (x, top, bottom)
    vertical: Vec<(f32, f32, f32)>,
}

impl Drawing {
    fn append(&mut self, other: Drawing, dx: f32, dy: f32) {
        self.texts
            .extend(other.texts.into_iter().map(|(x, y, t)| (x + dx, y + dy, t)));
        self.horizontal.extend(
            other
                .horizontal
                .into_iter()
                .map(|(l, r, y)| (l + dx, r + dx, y + dy)),
        );
        self.vertical.extend(
            other
                .vertical
                .into_iter()
                .map(|(x, t, b)| (x + dx, t + dy, b + dy)),
        );
    }
}

struct Layout<'f> {
    face: Face<'f>,
    geometry: GeometryPlanner,
    font_size: f32,
    line_h: f32,
    options: TableOptions,
}

/// Puts each cell in the first free column of its row, as HTML does.
fn place(table: &BoxTable) -> Result<(Vec<Placed<'_>>, usize)> {
    let mut placed = Vec::new();
    // For each column, the first row it is free again.
    let mut busy_until: Vec<usize> = Vec::new();
    for (row, cells) in table.rows.iter().enumerate() {
        let mut column = 0;
        for cell in cells {
            while busy_until.get(column).is_some_and(|&until| until > row) {
                column += 1;
            }
            let colspan = cell.colspan.clamp(1, MAX_SPAN);
            let rowspan = cell.rowspan.clamp(1, table.rows.len() - row);
            if column + colspan > MAX_SPAN {
                return Err(crate::Error::InvalidInput(
                    "table column count overflow".into(),
                ));
            }
            if busy_until.len() < column + colspan {
                busy_until.resize(column + colspan, 0);
            }
            busy_until[column..column + colspan].fill(row + rowspan);
            placed.push(Placed {
                cell,
                row,
                column,
                colspan,
                rowspan,
            });
            column += colspan;
        }
    }
    Ok((placed, busy_until.len()))
}

/// The text of a table, one line per row, for tables too deep or narrow to draw.
fn flatten(table: &BoxTable, out: &mut Vec<String>) {
    for row in &table.rows {
        let mut line = Vec::new();
        let mut children = Vec::new();
        for cell in row {
            for block in &cell.blocks {
                match block {
                    BoxBlock::Text(text) => line.push(text.trim()),
                    BoxBlock::Table(child) => children.push(child),
                }
            }
        }
        line.retain(|text| !text.is_empty());
        if !line.is_empty() {
            out.push(line.join(": "));
        }
        for child in children {
            flatten(child, out);
        }
    }
}

impl Layout<'_> {
    fn padding(&self, cell: &BoxCell) -> f32 {
        cell.padding.unwrap_or(self.options.cell_padding)
    }

    fn text_width(&self, text: &str) -> f32 {
        self.geometry.text_width(text, &self.face, self.font_size)
    }

    /// Width each column would take without wrapping.
    fn natural_widths(
        &self,
        placed: &[Placed<'_>],
        columns: usize,
        depth: usize,
    ) -> Result<Vec<f32>> {
        let mut natural = vec![self.options.cell_padding * 2.0; columns];
        let mut spanning = Vec::new();
        for item in placed {
            let mut content: f32 = 0.0;
            for block in &item.cell.blocks {
                match block {
                    BoxBlock::Text(text) => {
                        for line in text.lines() {
                            content = content.max(self.text_width(line.trim()));
                        }
                    }
                    BoxBlock::Table(table) if depth + 1 < MAX_TABLE_DEPTH => {
                        let (child, child_columns) = place(table)?;
                        let widths = self.natural_widths(&child, child_columns, depth + 1)?;
                        content = content.max(widths.iter().sum());
                    }
                    BoxBlock::Table(table) => {
                        let mut lines = Vec::new();
                        flatten(table, &mut lines);
                        for line in lines {
                            content = content.max(self.text_width(&line));
                        }
                    }
                }
            }
            // The slack keeps rounding from wrapping text that fits exactly.
            let needed = content + self.padding(item.cell) * 2.0 + 0.05;
            if item.colspan == 1 {
                natural[item.column] = natural[item.column].max(needed);
            } else {
                spanning.push((item.column, item.colspan, needed));
            }
        }
        for (column, colspan, needed) in spanning {
            let covered = &mut natural[column..column + colspan];
            let extra = (needed - covered.iter().sum::<f32>()).max(0.0) / colspan as f32;
            covered.iter_mut().for_each(|width| *width += extra);
        }
        Ok(natural)
    }

    fn text(
        &self,
        text: &str,
        width: f32,
        alignment: TableCellAlignment,
        y: &mut f32,
        out: &mut Drawing,
    ) {
        let lines = wrap_lines(&self.face, text, self.font_size, width);
        for line in lines {
            let offset = aligned_offset(alignment, width, self.text_width(&line));
            out.texts.push((offset, *y, line));
            *y += self.line_h;
        }
    }

    /// Lays out the blocks of a cell and returns their total height.
    fn cell(&self, cell: &BoxCell, width: f32, depth: usize, out: &mut Drawing) -> Result<f32> {
        let mut y = 0.0;
        for block in &cell.blocks {
            match block {
                BoxBlock::Text(text) => self.text(text.trim(), width, cell.alignment, &mut y, out),
                BoxBlock::Table(table) => {
                    let (placed, columns) = place(table)?;
                    let narrowest = self.options.cell_padding * 2.0 + self.font_size;
                    if depth + 1 < MAX_TABLE_DEPTH && columns as f32 * narrowest <= width {
                        let mut child = Drawing::default();
                        let height =
                            self.table(table, &placed, columns, width, depth + 1, &mut child)?;
                        out.append(child, 0.0, y);
                        y += height;
                    } else {
                        let mut lines = Vec::new();
                        flatten(table, &mut lines);
                        for line in lines {
                            self.text(&line, width, cell.alignment, &mut y, out);
                        }
                    }
                }
            }
        }
        Ok(y)
    }

    /// Lays out a table within `width` and returns its height.
    fn table(
        &self,
        table: &BoxTable,
        placed: &[Placed<'_>],
        columns: usize,
        width: f32,
        depth: usize,
        out: &mut Drawing,
    ) -> Result<f32> {
        if columns == 0 {
            return Ok(0.0);
        }
        let natural = self.natural_widths(placed, columns, depth)?;
        let hints: Vec<Option<f32>> = (0..columns)
            .map(|column| {
                let hint = table.hints.get(column).copied().flatten()?;
                Some(match hint {
                    WidthHint::Points(points) => points,
                    WidthHint::Percent(percent) => width * percent / 100.0,
                })
            })
            .collect();
        let widths = fit_widths(&natural, &hints, width);
        let boundaries = column_boundaries(0.0, &widths);

        let empty_row = self.line_h + self.options.cell_padding * 2.0;
        let mut heights = vec![empty_row; table.rows.len()];
        let mut contents = Vec::with_capacity(placed.len());
        for item in placed {
            let padding = self.padding(item.cell);
            let span = boundaries[item.column + item.colspan] - boundaries[item.column];
            let mut content = Drawing::default();
            let height = self.cell(
                item.cell,
                (span - padding * 2.0).max(1.0),
                depth,
                &mut content,
            )?;
            if item.rowspan == 1 {
                heights[item.row] = heights[item.row].max(height + padding * 2.0);
            }
            contents.push((content, height + padding * 2.0));
        }
        for (item, (_, needed)) in placed.iter().zip(&contents) {
            if item.rowspan > 1 {
                let spanned = &mut heights[item.row..item.row + item.rowspan];
                let extra = (needed - spanned.iter().sum::<f32>()).max(0.0) / item.rowspan as f32;
                spanned.iter_mut().for_each(|height| *height += extra);
            }
        }
        let tops = column_boundaries(0.0, &heights);

        for (item, (content, _)) in placed.iter().zip(contents) {
            let padding = self.padding(item.cell);
            let (left, right) = (
                boundaries[item.column],
                boundaries[item.column + item.colspan],
            );
            let (top, bottom) = (tops[item.row], tops[item.row + item.rowspan]);
            out.horizontal.push((left, right, top));
            out.horizontal.push((left, right, bottom));
            out.vertical.push((left, top, bottom));
            out.vertical.push((right, top, bottom));
            out.append(content, left + padding, top + padding);
        }
        Ok(tops[table.rows.len()])
    }
}

impl FlowDocument {
    /// Appends a table of arbitrarily nested boxes, splitting it over pages
    /// between text lines.
    pub(in crate::flow) fn push_box_table(&mut self, table: &BoxTable) -> Result<()> {
        let font_bytes = self.body_font_bytes.clone();
        let face = Face::parse(&font_bytes, 0).map_err(|_| {
            crate::Error::InvalidInput("body font cannot be measured for table sizing".into())
        })?;
        let geometry = self.geometry();
        let font_size = self.options.body_font_size;
        let layout = Layout {
            face,
            geometry,
            font_size,
            line_h: geometry.line_height(font_size),
            options: TableOptions::default(),
        };
        let (placed, columns) = place(table)?;
        let mut drawing = Drawing::default();
        let height = layout.table(
            table,
            &placed,
            columns,
            geometry.content_width(),
            0,
            &mut drawing,
        )?;
        if columns == 0 {
            return Ok(());
        }
        self.draw_pages(&layout, drawing, height)
    }

    fn draw_pages(&mut self, layout: &Layout<'_>, mut drawing: Drawing, height: f32) -> Result<()> {
        let line_h = layout.line_h;
        let options = &layout.options;
        if line_h > layout.geometry.content_height() {
            return Err(crate::Error::InvalidInput(
                "a table line cannot fit in the page content area".into(),
            ));
        }
        drawing.texts.sort_by(|a, b| a.1.total_cmp(&b.1));
        drawing.horizontal.sort_by(|a, b| a.2.total_cmp(&b.2));
        drawing.vertical.sort_by(|a, b| a.1.total_cmp(&b.1));
        let left_edge = drawing
            .vertical
            .iter()
            .map(|v| v.0)
            .fold(f32::MAX, f32::min);
        let right_edge = drawing.vertical.iter().map(|v| v.0).fold(0.0, f32::max);

        // A table that fits on one page is not split.
        if self.content_y > 0.0 {
            let spacing = self.options.paragraph_spacing;
            let fits_a_page = height <= self.geometry().content_height() + 0.1;
            self.ensure_space(spacing + if fits_a_page { height } else { line_h * 2.0 })?;
            if self.content_y > 0.0 {
                self.content_y += spacing;
            }
        }

        let body_font = self.body_font;
        let baseline_offset = self.options.baseline_offset;
        let mut drawn = vec![false; drawing.texts.len()];
        let mut first_text = 0;
        let mut first_horizontal = 0;
        let mut next_vertical = 0;
        let mut open_vertical: Vec<(f32, f32, f32)> = Vec::new();
        let mut start = 0.0;
        loop {
            let geometry = self.geometry();
            let available = geometry.content_height() - self.content_y;
            let mut end = height.min(start + available + 0.05);
            if end < height {
                // Prefer to break at a rule that no line crosses, if one is
                // near the bottom of the page.
                let below = drawing.horizontal.partition_point(|h| h.2 <= end);
                let crossed = |y: f32| {
                    drawing.texts[first_text..]
                        .iter()
                        .take_while(|t| t.1 < y)
                        .enumerate()
                        .any(|(i, t)| !drawn[first_text + i] && t.1 + line_h > y + 0.05)
                };
                let rule = drawing.horizontal[first_horizontal..below.max(first_horizontal)]
                    .iter()
                    .rev()
                    .map(|h| h.2)
                    .take_while(|&y| y > start + available * 0.7)
                    .take(8)
                    .find(|&y| !crossed(y));
                end = rule.unwrap_or(end);
            }

            let top = geometry.top_y(self.content_y);
            let x = self.active_margins.left;
            let mut page = self.inner.page(self.current_page)?;
            let mut next_start = None;
            for index in first_text..drawing.texts.len() {
                let (dx, y, text) = &drawing.texts[index];
                if *y >= end {
                    break;
                }
                if drawn[index] {
                    continue;
                }
                if y + line_h > end + 0.05 && end < height {
                    next_start.get_or_insert(*y);
                    continue;
                }
                drawn[index] = true;
                page.add_text(
                    text,
                    body_font,
                    [
                        x + dx,
                        top - (y - start) - layout.font_size + baseline_offset,
                    ],
                    layout.font_size,
                    [0.0, 0.0, 0.0],
                )?;
            }
            while first_text < drawn.len() && drawn[first_text] {
                first_text += 1;
            }

            while first_horizontal < drawing.horizontal.len()
                && drawing.horizontal[first_horizontal].2 < start - 0.05
            {
                first_horizontal += 1;
            }
            for &(left, right, y) in drawing.horizontal[first_horizontal..]
                .iter()
                .take_while(|h| h.2 <= end + 0.05)
            {
                let y = top - (y - start).max(0.0);
                draw_horizontal_rule(&mut page, (x + left, x + right), y, options)?;
            }
            while next_vertical < drawing.vertical.len() && drawing.vertical[next_vertical].1 < end
            {
                open_vertical.push(drawing.vertical[next_vertical]);
                next_vertical += 1;
            }
            open_vertical.retain(|v| v.2 > start);
            for &(dx, from, to) in &open_vertical {
                let edges = (top - (from.max(start) - start), top - (to.min(end) - start));
                draw_vertical_rule(&mut page, x + dx, edges, options)?;
            }
            // Close the table where it is cut.
            let edges = (x + left_edge, x + right_edge);
            if start > 0.0 {
                draw_horizontal_rule(&mut page, edges, top, options)?;
            }
            if end < height {
                draw_horizontal_rule(&mut page, edges, top - (end - start), options)?;
            }

            if end >= height {
                self.content_y += end - start + self.options.paragraph_spacing;
                return Ok(());
            }
            // Resume at the first line that did not fit.
            let resume = next_start.unwrap_or(end);
            let padded = resume - options.cell_padding;
            start = if padded > start { padded } else { resume };
            // Start a new page, within `max_pages`.
            self.content_y = self.geometry().content_height();
            self.ensure_space(line_h)?;
        }
    }
}
