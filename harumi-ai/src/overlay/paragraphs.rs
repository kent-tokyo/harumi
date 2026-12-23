//! Joining wrapped lines into paragraphs.

use super::*;

/// True when `lower` continues the wrapped paragraph that `upper` belongs to.
///
/// The source line must have run up to the right edge of its block (it was
/// wrapped, not ended), the next baseline must follow at a normal line pitch
/// with the same left edge and size, and the next line must not start a new
/// form row (no label/separator cell to its left in the same column).
pub(super) fn continues_paragraph(
    upper: &OverlayLine,
    lower: &OverlayLine,
    lines: &[OverlayLine],
) -> bool {
    if upper.is_skip
        || lower.is_skip
        || rotation_is_vertical(upper.rotation_degrees)
        || rotation_is_vertical(lower.rotation_degrees)
    {
        return false;
    }
    let fs = upper.font_size.max(1.0);
    if (lower.font_size - upper.font_size).abs() > fs * 0.15 {
        return false;
    }
    if (lower.x - upper.x).abs() > fs * 0.3 {
        return false;
    }
    let pitch = upper.y - lower.y;
    if pitch < fs * 0.9 || pitch > fs * 2.2 {
        return false;
    }
    if upper.para_lines > 1 && (pitch - upper.line_pitch).abs() > fs * 0.25 {
        return false;
    }
    // The upper line must be "full": it reached the right edge of its block.
    // The block edge is the widest nearby line with the same left edge, capped
    // by the usable region (a far-away wide line must not make every line look
    // short).
    let block_right = lines
        .iter()
        .filter(|o| {
            (o.x - upper.x).abs() <= fs * 0.3
                && (o.y - upper.y).abs() <= pitch * 6.0
                && !rotation_is_vertical(o.rotation_degrees)
        })
        .map(|o| o.right)
        .fold(upper.right, f32::max)
        .min(upper.region_usable_right);
    if upper.right < block_right - fs * 1.5 {
        return false;
    }
    // A sentence that ends exactly at the line end starts a new statement below.
    if upper
        .text
        .trim_end()
        .ends_with(['。', '．', '.', '!', '?', '！', '？'])
    {
        return false;
    }
    // A cell to the right of `upper` (e.g. a label followed by `：`) means the
    // line was bounded by the next column, not wrapped.
    let has_right_cell = lines.iter().any(|o| {
        !std::ptr::eq(o, upper) && (o.y - upper.y).abs() <= 2.0 && o.x >= upper.right - 0.5
    });
    if has_right_cell {
        return false;
    }
    // A cell to the left of `lower` in the same column means a new row starts.
    let starts_row = lines.iter().any(|o| {
        !std::ptr::eq(o, lower)
            && (o.y - lower.y).abs() <= 2.0
            && o.right <= lower.x + 0.5
            && (o.col_right - lower.col_right).abs() < 0.5
    });
    !starts_row
}

pub(super) fn join_paragraph_text(upper: &str, lower: &str) -> String {
    let needs_space = match (upper.chars().next_back(), lower.chars().next()) {
        (Some(l), Some(r)) => {
            !(is_cjk(l) || is_cjk(r) || l.is_whitespace() || r.is_whitespace() || l == '-')
        }
        _ => false,
    };
    let mut out = String::with_capacity(upper.len() + lower.len() + 1);
    out.push_str(upper);
    if needs_space {
        out.push(' ');
    }
    out.push_str(lower);
    out
}

/// Merge wrapped source paragraphs into a single [`OverlayLine`] each.
///
/// Translating line by line breaks sentences in the middle and forces every
/// fragment to fit its original line, which either overflows or shrinks the
/// text.  A merged unit is translated as a whole and re-wrapped inside the
/// source block by [`plan_line`].
pub(crate) fn merge_paragraph_lines(lines: Vec<OverlayLine>, _text_right: f32) -> Vec<OverlayLine> {
    let mut consumed = vec![false; lines.len()];
    let mut merge_into: Vec<Option<usize>> = vec![None; lines.len()];
    // Find, for each line, the line that continues it (nearest baseline below).
    for i in 0..lines.len() {
        let next = (0..lines.len())
            .filter(|&j| j != i && lines[j].y < lines[i].y)
            .filter(|&j| continues_paragraph(&lines[i], &lines[j], &lines))
            .max_by(|&a, &b| {
                lines[a]
                    .y
                    .partial_cmp(&lines[b].y)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        merge_into[i] = next;
    }
    // A line may continue only one predecessor.
    let mut has_pred = vec![false; lines.len()];
    for next in merge_into.iter_mut() {
        if let Some(j) = *next {
            if has_pred[j] {
                *next = None;
            } else {
                has_pred[j] = true;
            }
        }
    }

    let mut lines: Vec<Option<OverlayLine>> = lines.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(lines.len());
    for i in 0..lines.len() {
        if consumed[i] || has_pred[i] {
            continue;
        }
        let Some(mut head) = lines[i].take() else {
            continue;
        };
        consumed[i] = true;
        let mut cur = i;
        while let Some(j) = merge_into[cur] {
            if consumed[j] {
                break;
            }
            let Some(next) = lines[j].take() else { break };
            consumed[j] = true;
            if head.para_lines == 1 {
                head.line_pitch = head.y - next.y;
            }
            head.para_lines += 1;
            head.text = join_paragraph_text(&head.text, &next.text);
            head.right = head.right.max(next.right);
            head.region_usable_right = head.region_usable_right.min(next.region_usable_right);
            head.fragment_texts.extend(next.fragment_texts);
            head.style_spans.extend(next.style_spans);
            let a = head.source_rect;
            let b = next.source_rect;
            let x0 = a[0].min(b[0]);
            let y0 = a[1].min(b[1]);
            let x1 = (a[0] + a[2]).max(b[0] + b[2]);
            let y1 = (a[1] + a[3]).max(b[1] + b[3]);
            head.source_rect = [x0, y0, x1 - x0, y1 - y0];
            cur = j;
        }
        out.push(head);
    }
    // Lines that were continuations of a predecessor that never got emitted
    // (should not happen, but never drop text).
    for (i, line) in lines.into_iter().enumerate() {
        if let Some(line) = line
            && !consumed[i]
        {
            out.push(line);
        }
    }
    out
}
