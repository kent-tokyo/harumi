//! Column width allocation.

use super::*;

/// Divides `available` among columns of the given unwrapped widths.
///
/// A column narrower than an equal share keeps its width, and no column gets
/// less than the smaller of the two, so a short label column next to long text
/// is not squeezed. A hinted column takes its hint, scaled down if the hints
/// leave too little for the other columns.
pub(super) fn fit_widths(natural: &[f32], hints: &[Option<f32>], available: f32) -> Vec<f32> {
    let share = available / natural.len().max(1) as f32;
    let hint = |i: usize| hints.get(i).copied().flatten().filter(|w| *w > 0.0);
    let reserved: f32 = (0..natural.len())
        .filter(|&i| hint(i).is_none())
        .map(|i| natural[i].min(share))
        .sum();
    let hinted: f32 = (0..natural.len()).filter_map(hint).sum();
    let scale = if hinted > 0.0 {
        ((available - reserved).max(0.0) / hinted).min(1.0)
    } else {
        1.0
    };
    let rest = available - hinted * scale;
    let free: Vec<f32> = (0..natural.len())
        .filter(|&i| hint(i).is_none())
        .map(|i| natural[i])
        .collect();
    let total: f32 = free.iter().sum();
    let excess: f32 = free.iter().map(|w| (w - share).max(0.0)).sum();
    // What is left once every free column has its minimum.
    let spare = (rest - reserved).max(0.0);
    (0..natural.len())
        .map(|i| match hint(i) {
            Some(width) => (width * scale).max(1.0),
            None if total <= rest => natural[i],
            None if excess > 0.0 => {
                natural[i].min(share) + spare * (natural[i] - share).max(0.0) / excess
            }
            None => natural[i] * rest / total,
        })
        .collect()
}

pub(super) fn apply_table_width_constraints(
    mut widths: Vec<f32>,
    target: f32,
    min_widths: Option<&[f32]>,
    max_widths: Option<&[f32]>,
    columns: usize,
) -> Result<Vec<f32>> {
    let mins = min_widths.unwrap_or(&[]);
    let maxs = max_widths.unwrap_or(&[]);
    if (!mins.is_empty() && mins.len() != columns) || (!maxs.is_empty() && maxs.len() != columns) {
        return Err(crate::Error::InvalidInput(
            "table min/max width lists must match the column count".into(),
        ));
    }
    let min_at = |i: usize| mins.get(i).copied().unwrap_or(0.0);
    let max_at = |i: usize| maxs.get(i).copied().unwrap_or(f32::INFINITY);
    for i in 0..columns {
        let min = min_at(i);
        let max = max_at(i);
        if !min.is_finite()
            || min < 0.0
            || (!max.is_infinite() && (!max.is_finite() || max <= 0.0))
            || min > max
        {
            return Err(crate::Error::InvalidInput(
                "table min/max widths must be finite, positive where set, and ordered".into(),
            ));
        }
    }
    if !target.is_finite() || target <= 0.0 {
        return Err(crate::Error::InvalidInput(
            "table width target must be finite and positive".into(),
        ));
    }
    let min_total = (0..columns).map(min_at).sum::<f32>();
    let max_total = (0..columns).map(max_at).sum::<f32>();
    if min_total > target + 0.1 || max_total < target - 0.1 {
        return Err(crate::Error::InvalidInput(
            "table min/max widths cannot satisfy the requested table width".into(),
        ));
    }
    for (i, width) in widths.iter_mut().enumerate().take(columns) {
        *width = (*width).clamp(min_at(i), max_at(i));
    }

    for _ in 0..2 {
        let delta = target - widths.iter().sum::<f32>();
        if delta.abs() <= 0.01 {
            break;
        }
        if delta > 0.0 {
            let unbounded = (0..columns).filter(|&i| max_at(i).is_infinite()).count();
            if unbounded > 0 {
                let addition = delta / unbounded as f32;
                for (i, width) in widths.iter_mut().enumerate().take(columns) {
                    if max_at(i).is_infinite() {
                        *width += addition;
                    }
                }
                continue;
            }
            let capacity = (0..columns)
                .map(|i| (max_at(i) - widths[i]).max(0.0))
                .sum::<f32>();
            if capacity <= 0.0 {
                return Err(crate::Error::InvalidInput(
                    "table max widths leave no room for allocation".into(),
                ));
            }
            for (i, width) in widths.iter_mut().enumerate().take(columns) {
                *width += delta * (max_at(i) - *width).max(0.0) / capacity;
            }
        } else {
            let capacity = (0..columns)
                .map(|i| (widths[i] - min_at(i)).max(0.0))
                .sum::<f32>();
            if capacity <= 0.0 {
                return Err(crate::Error::InvalidInput(
                    "table min widths leave no room for allocation".into(),
                ));
            }
            for (i, width) in widths.iter_mut().enumerate().take(columns) {
                *width += delta * (*width - min_at(i)).max(0.0) / capacity;
            }
        }
    }
    Ok(widths)
}

impl FlowDocument {
    /// Appends a table with an arbitrary number of columns.
    ///
    /// Rows must have the same number of cells. Cells wrap using the shared
    /// paragraph line breaker, and oversized rows continue on later pages.
    /// Header repetition, spans, and nested blocks use the table APIs below;
    /// this width diagnostic covers the flat string-cell form.
    pub fn measure_table_widths(
        &self,
        rows: &[Vec<String>],
        options: &TableOptions,
    ) -> Result<TableWidthAllocation> {
        self.resolve_table_widths(rows, options)
    }

    pub(in crate::flow) fn resolve_table_widths(
        &self,
        rows: &[Vec<String>],
        options: &TableOptions,
    ) -> Result<TableWidthAllocation> {
        if rows.is_empty() {
            return Ok(TableWidthAllocation {
                widths: Vec::new(),
                content_width: self.geometry().content_width(),
            });
        }
        let columns = rows[0].len();
        if columns == 0 || rows.iter().any(|row| row.len() != columns) {
            return Err(crate::Error::InvalidInput(
                "table rows must have the same non-zero column count".into(),
            ));
        }
        if !options.cell_padding.is_finite() || options.cell_padding < 0.0 {
            return Err(crate::Error::InvalidInput(
                "table cell_padding must be finite and non-negative".into(),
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
                "table border color must be RGB in 0..=1 and width non-negative".into(),
            ));
        }
        let content_w = self.geometry().content_width();
        let font_size = self.options.body_font_size;
        let (widths, target) = match &options.column_widths {
            TableColumnWidths::Fixed(widths) => {
                if widths.len() != columns
                    || widths.iter().any(|w| !w.is_finite() || *w <= 0.0)
                    || widths.iter().sum::<f32>() > content_w + 0.1
                {
                    return Err(crate::Error::InvalidInput(
                        "fixed table widths must be positive, fit the content area, and match the column count".into(),
                    ));
                }
                (widths.clone(), widths.iter().sum())
            }
            TableColumnWidths::Fractions(fractions) => {
                if fractions.len() != columns
                    || fractions.iter().any(|w| !w.is_finite() || *w < 0.0)
                {
                    return Err(crate::Error::InvalidInput(
                        "fractional table widths must be finite, non-negative, and match the column count".into(),
                    ));
                }
                let total = fractions.iter().sum::<f32>();
                if total <= 0.0 {
                    return Err(crate::Error::InvalidInput(
                        "fractional table widths must contain a positive total".into(),
                    ));
                }
                (
                    fractions
                        .iter()
                        .map(|fraction| content_w * fraction / total)
                        .collect(),
                    content_w,
                )
            }
            TableColumnWidths::Intrinsic => {
                let face = Face::parse(&self.body_font_bytes, 0).map_err(|_| {
                    crate::Error::InvalidInput(
                        "body font cannot be measured for table sizing".into(),
                    )
                })?;
                let mut natural = vec![options.cell_padding * 2.0; columns];
                for row in rows {
                    for (column, cell) in row.iter().enumerate() {
                        for line in cell.lines() {
                            natural[column] = natural[column].max(
                                self.geometry().text_width(line, &face, font_size)
                                    + options.cell_padding * 2.0,
                            );
                        }
                    }
                }
                let natural = fit_widths(&natural, &[], content_w);
                let target = natural.iter().sum();
                (natural, target)
            }
        };
        let widths = apply_table_width_constraints(
            widths,
            target,
            options.min_column_widths.as_deref(),
            options.max_column_widths.as_deref(),
            columns,
        )?;
        Ok(TableWidthAllocation {
            widths,
            content_width: content_w,
        })
    }
}
