//! Header, footer and footnote rendering.

use super::*;

#[derive(Clone, Debug)]
pub(super) struct FootnoteEntry {
    pub(super) lines: Vec<String>,
}

/// Substitute `{{page}}` and `{{total}}` in a template string.
pub(super) fn hf_subst(tmpl: &str, page: u32, total: u32) -> String {
    tmpl.replace("{{page}}", &page.to_string())
        .replace("{{total}}", &total.to_string())
}

/// Measure the rendered width of `text` in PDF points given a parsed face.
pub(super) fn hf_measure(
    geometry: GeometryPlanner,
    face: Option<&Face<'_>>,
    text: &str,
    font_size: f32,
) -> f32 {
    match face {
        Some(f) => geometry.text_width(text, f, font_size),
        // Fallback: use character count (not byte length) so CJK multi-byte chars don't
        // over-estimate the width and mis-position right-aligned / centered text.
        None => text.chars().count() as f32 * font_size * 0.5,
    }
}

/// Renders one header or footer row onto a single page.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_footnotes_on_page(
    inner: &mut Document,
    page_num: u32,
    notes: &[FootnoteEntry],
    page_size: (f32, f32),
    margins: Margins,
    header: Option<&HeaderFooter>,
    footer: Option<&HeaderFooter>,
    font: FontHandle,
    font_size: f32,
) -> Result<()> {
    let options = FlowOptions {
        page_size,
        margins,
        ..FlowOptions::default()
    };
    let geometry = GeometryPlanner::with_templates_and_margins(&options, margins, header, footer);
    let line_h = geometry.line_height(font_size);
    let total_lines: usize = notes.iter().map(|note| note.lines.len()).sum();
    let separator_y = margins.bottom + geometry.bottom_reserve + 2.0;
    let mut top_y = separator_y + 4.0 + total_lines as f32 * line_h;
    let mut page = inner.page(page_num)?;
    page.add_line(
        [margins.left, separator_y],
        [page_size.0 - margins.right, separator_y],
        [0.7, 0.7, 0.7],
        0.4,
        1.0,
    )?;
    for note in notes {
        for line in &note.lines {
            let y = top_y - font_size;
            page.add_text(line, font, [margins.left, y], font_size, [0.0, 0.0, 0.0])?;
            top_y -= line_h;
        }
    }
    Ok(())
}

/// Renders one header or footer row onto a single page.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_hf_on_page(
    inner: &mut Document,
    page_num: u32,
    hf: &HeaderFooter,
    total_pages: u32,
    is_header: bool,
    font: FontHandle,
    page_size: (f32, f32),
    margins: Margins,
    face: Option<&Face<'_>>,
) -> Result<()> {
    let fs = if hf.font_size > 0.0 {
        hf.font_size
    } else {
        9.0
    };
    let color = hf.color;
    let geometry = GeometryPlanner {
        page_size,
        margins,
        line_height_factor: 1.0,
        baseline_offset: 0.0,
        top_reserve: 0.0,
        bottom_reserve: 0.0,
    };
    let margin_left = geometry.margins.left;
    let margin_right = geometry.margins.right;
    let content_w = geometry.content_width();

    // Vertical position: centered in the top/bottom margin band.
    let y = if is_header {
        page_size.1 - margins.top * 0.5
    } else {
        margins.bottom * 0.5
    };

    if let Some(ref tmpl) = hf.left {
        let text = hf_subst(tmpl, page_num, total_pages);
        inner
            .page(page_num)?
            .add_text(&text, font, [margin_left, y], fs, color)?;
    }
    if let Some(ref tmpl) = hf.center {
        let text = hf_subst(tmpl, page_num, total_pages);
        let w = hf_measure(geometry, face, &text, fs);
        let x = margin_left + (content_w - w) / 2.0;
        inner
            .page(page_num)?
            .add_text(&text, font, [x, y], fs, color)?;
    }
    if let Some(ref tmpl) = hf.right {
        let text = hf_subst(tmpl, page_num, total_pages);
        let w = hf_measure(geometry, face, &text, fs);
        let x = page_size.0 - margin_right - w;
        inner
            .page(page_num)?
            .add_text(&text, font, [x, y], fs, color)?;
    }

    Ok(())
}
