//! HTML-to-PDF renderer backed by [`FlowDocument`].
//!
//! Enabled by the `html` feature flag (implies `flow`).
//!
//! # Supported HTML elements
//!
//! | Element | Mapping |
//! |---------|---------|
//! | `<h1>`–`<h6>` | Heading at the corresponding level |
//! | `<p>` | Body paragraph; inline `text-align` is supported |
//! | `<table><tr><th/td>` | Table cells with `colspan`/`rowspan`; tables may be nested (beyond 8 levels, or when too narrow, their text is flowed) |
//! | `<col>`, `width` on `<col>`/`<td>`/`<th>` | Column width hints in `%`, `px` or `pt` |
//! | `<ul><li>` | Bulleted list |
//! | `<ol><li>` | Numbered list |
//! | `<br>` | Explicit line break inside a paragraph |
//! | `style="page-break-before: always"` / `style="break-before: page"` / `class="page-break-before"` | Page break before element |
//! | `style="page-break-after: always"` / `style="break-after: page"` / `class="page-break"` | Page break after element |
//! | `style="break-inside: avoid"` | Keep a fitting paragraph together |
//! | `<div>`, `<section>`, `<article>`, … | Block container; children are processed |
//! | `<strong>`, `<em>`, … | Text content extracted; styling ignored in v1 |
//! | `<head>`, `<script>`, `<style>`, … | Skipped entirely |

use crate::{Error, Result};

use super::{
    FlowDocument, FlowOptions, FlowTableCell, FlowTextAlignment, InlineSpan, Margins,
    TableCellAlignment, TableOptions,
    html_tokenizer::{HtmlNode, parse_html},
    table::boxes::{BoxBlock, BoxCell, BoxTable, WidthHint},
};

/// Options for [`render_html_to_pdf`].
pub struct HtmlRenderOptions {
    /// Raw TTF/OTF font bytes (required). CJK fonts such as NotoSansCJK are supported.
    pub font_bytes: Vec<u8>,
    /// Page width and height in PDF points. Default: A4 (595 × 842).
    pub page_size: (f32, f32),
    /// Page margins. Default: [`Margins::a4_standard`] (20 mm on all sides).
    pub margins: Margins,
    /// Body text font size in PDF points. Default: 11.0.
    pub body_font_size: f32,
    /// Line height multiplier relative to font size. Default: 1.4.
    pub line_height_factor: f32,
    /// Baseline offset in PDF points. Positive values move the baseline upward.
    /// Default: `0.0`.
    pub baseline_offset: f32,
    /// Default trailing spacing for block paragraphs in PDF points. Default: 6.0.
    pub paragraph_spacing: f32,
    /// Optional fallback font for body characters missing from `font_bytes`.
    pub fallback_font_bytes: Option<Vec<u8>>,
    /// Minimum paragraph lines kept at page boundaries. Default: 2.
    pub paragraph_min_lines: usize,
    /// Keep headings with the first following body line when possible.
    /// Default: `false`.
    pub keep_headings_with_next: bool,
    /// Keep image figures with the first following body line when possible.
    /// Default: `false`.
    pub keep_figures_with_next: bool,
    /// Horizontal alignment for body paragraphs. Default: left.
    pub body_alignment: FlowTextAlignment,
    /// Maximum number of pages that may be generated.
    ///
    /// Prevents DoS from very large HTML inputs. Default: 2000.
    pub max_pages: u32,
}

impl Default for HtmlRenderOptions {
    fn default() -> Self {
        HtmlRenderOptions {
            font_bytes: Vec::new(),
            page_size: (595.0, 842.0),
            margins: Margins::a4_standard(),
            body_font_size: 11.0,
            line_height_factor: 1.4,
            baseline_offset: 0.0,
            paragraph_spacing: 6.0,
            fallback_font_bytes: None,
            paragraph_min_lines: 2,
            keep_headings_with_next: false,
            keep_figures_with_next: false,
            body_alignment: FlowTextAlignment::Left,
            max_pages: 2000,
        }
    }
}

/// Renders an HTML string to PDF bytes.
///
/// The HTML is parsed and mapped to [`FlowDocument`] block elements.
/// Only a document-oriented subset of HTML is supported; see the module docs
/// for the complete element mapping.
///
/// `options.font_bytes` must be non-empty; all other fields have sensible defaults.
///
/// # Errors
/// Returns [`Error::InvalidInput`] if `font_bytes` is empty or `max_pages` is exceeded.
/// Other errors propagate from font embedding or PDF writing.
pub fn render_html_to_pdf(html: &str, options: HtmlRenderOptions) -> Result<Vec<u8>> {
    if options.font_bytes.is_empty() {
        return Err(Error::InvalidInput(
            "HtmlRenderOptions.font_bytes must be set to a valid TTF/OTF font".into(),
        ));
    }

    let flow_opts = FlowOptions {
        page_size: options.page_size,
        margins: options.margins,
        body_font_size: options.body_font_size,
        line_height_factor: options.line_height_factor,
        baseline_offset: options.baseline_offset,
        paragraph_spacing: options.paragraph_spacing,
        fallback_font_bytes: options.fallback_font_bytes,
        paragraph_min_lines: options.paragraph_min_lines,
        keep_headings_with_next: options.keep_headings_with_next,
        keep_figures_with_next: options.keep_figures_with_next,
        body_alignment: options.body_alignment,
        max_pages: options.max_pages,
        ..FlowOptions::default()
    };

    let mut flow = FlowDocument::new(options.font_bytes, flow_opts)?;

    let document = parse_html(html);
    // Walk the tree iteratively to avoid stack overflows from deeply nested HTML.
    for child in document.children() {
        walk_iterative(child, &mut flow)?;
    }

    flow.render()
}

// ── Iterative tree walker ─────────────────────────────────────────────────────

/// Iterative depth-first traversal of the element tree.
///
/// Using an explicit stack instead of recursion prevents stack overflows when
/// processing deeply nested HTML (e.g. `<div><div><div>…</div></div></div>`).
fn walk_iterative<'a>(root: &'a HtmlNode, flow: &mut FlowDocument) -> Result<()> {
    let mut stack: Vec<&'a HtmlNode> = vec![root];

    while let Some(elem) = stack.pop() {
        process_one(elem, flow, &mut stack)?;
    }

    Ok(())
}

/// Process a single element. If this element is a block container, its children
/// are pushed onto `stack` in reverse order (so the first child is processed first).
fn process_one<'a>(
    elem: &'a HtmlNode,
    flow: &mut FlowDocument,
    stack: &mut Vec<&'a HtmlNode>,
) -> Result<()> {
    let tag = match elem.tag_name() {
        Some(t) => t,
        None => return Ok(()), // Skip text nodes
    };

    if has_page_break_before(elem) {
        flow.push_page_break()?;
    }

    match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level: u8 = tag[1..].parse().unwrap_or(1);
            let text = collect_text(elem);
            if !text.trim().is_empty() {
                flow.push_heading(text.trim(), level)?;
            }
        }

        "p" => {
            let spans = collect_inline_spans(elem);
            let has_content = spans.iter().any(|s| !s.text.trim().is_empty());
            if has_content {
                let alignment = parse_css_text_alignment(elem.attr("style").as_deref())
                    .unwrap_or_else(|| flow.default_body_alignment());
                if has_break_inside_avoid(elem) {
                    flow.push_paragraph_styled_keep_together_with_alignment(&spans, alignment)?;
                } else {
                    flow.push_paragraph_styled_with_alignment(&spans, alignment)?;
                }
            }
        }

        "table" => {
            process_table(elem, flow)?;
            // Do NOT push children — table is handled as a unit.
        }

        "ul" => {
            process_list(elem, flow, false)?;
            // Do NOT push children — list is handled as a unit.
        }

        "ol" => {
            process_list(elem, flow, true)?;
            // Do NOT push children — list is handled as a unit.
        }

        // Non-content elements — skip entirely (don't push children either).
        "head" | "script" | "style" | "meta" | "link" | "title" | "noscript" => {}

        // Block containers and everything else: push children so they are processed.
        _ => {
            // Push in reverse order so the first child is at the top of the stack.
            let children: Vec<&HtmlNode> = elem.children().collect();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
    }

    // page-break-after check (applied after content, before siblings)
    if has_page_break(elem) {
        flow.push_page_break()?;
    }

    Ok(())
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn collect_text(elem: &HtmlNode) -> String {
    elem.text_content()
}

/// Collect inline styled spans from an element's children, preserving bold/italic/color.
///
/// Handles: `<strong>`, `<b>` (bold), `<em>`, `<i>` (italic),
/// `<span style="color:...">` (color), `<a href="...">` (blue link color).
/// Other inline elements fall through as plain text.
fn collect_inline_spans(elem: &HtmlNode) -> Vec<InlineSpan> {
    let mut spans: Vec<InlineSpan> = Vec::new();
    collect_inline_spans_inner(elem, false, false, [0.0; 3], &mut spans);
    // Trim leading/trailing whitespace from the overall collection.
    if let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start().to_owned();
        first.text = trimmed;
    }
    if let Some(last) = spans.last_mut() {
        let trimmed = last.text.trim_end().to_owned();
        last.text = trimmed;
    }
    spans.retain(|s| !s.text.is_empty());
    spans
}

fn collect_inline_spans_inner(
    elem: &HtmlNode,
    parent_bold: bool,
    parent_italic: bool,
    parent_color: [f32; 3],
    out: &mut Vec<InlineSpan>,
) {
    let tag = match elem.tag_name() {
        Some(t) => t,
        None => {
            // Text node
            if let Some(text) = elem.as_text()
                && !text.is_empty()
            {
                out.push(InlineSpan {
                    text: text.to_string(),
                    bold: parent_bold,
                    italic: parent_italic,
                    color: parent_color.into(),
                });
            }
            return;
        }
    };

    let bold = parent_bold || matches!(tag, "strong" | "b");
    let italic = parent_italic || matches!(tag, "em" | "i");
    let color = inherited_color(elem, tag, parent_color);

    if tag == "br" {
        out.push(InlineSpan {
            text: "\n".to_owned(),
            bold: parent_bold,
            italic: parent_italic,
            color: parent_color.into(),
        });
        return;
    }

    for child in elem.children() {
        let child_tag = child.tag_name();
        // Skip non-content elements.
        if let Some(ct) = child_tag
            && matches!(ct, "script" | "style" | "head")
        {
            continue;
        }
        collect_inline_spans_inner(child, bold, italic, color, out);
    }
}

/// Resolve the effective color for an element, inheriting from parent if not overridden.
fn inherited_color(elem: &HtmlNode, tag: &str, parent_color: [f32; 3]) -> [f32; 3] {
    // <a> defaults to a blue link color.
    if tag == "a" {
        return [0.0, 0.0, 0.8];
    }
    // Look for inline style="color: ...".
    if let Some(style) = elem.attr("style")
        && let Some(c) = parse_css_color(&style)
    {
        return c;
    }
    parent_color
}

fn parse_css_text_alignment(style: Option<&str>) -> Option<FlowTextAlignment> {
    let style = style?.to_ascii_lowercase();
    let start = style.find("text-align:")? + "text-align:".len();
    match style[start..].split(';').next().unwrap_or_default().trim() {
        "left" => Some(FlowTextAlignment::Left),
        "center" => Some(FlowTextAlignment::Center),
        "right" => Some(FlowTextAlignment::Right),
        _ => None,
    }
}

/// Parse `color: #RRGGBB`, `color: #RGB`, or `color: rgb(r, g, b)` from a CSS style string.
/// Returns `None` if no parseable color is found.
fn parse_css_color(style: &str) -> Option<[f32; 3]> {
    // Find "color:" in style string.
    let lower = style.to_ascii_lowercase();
    let start = lower.find("color:")? + 6;
    let value = lower[start..].trim_start();

    if let Some(hex) = value.strip_prefix('#') {
        let hex = hex.split(|c: char| !c.is_ascii_hexdigit()).next()?;
        return match hex.len() {
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
                Some([r, g, b])
            }
            3 => {
                let r = u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()? as f32 / 255.0;
                let g = u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()? as f32 / 255.0;
                let b = u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()? as f32 / 255.0;
                Some([r, g, b])
            }
            _ => None,
        };
    }
    if let Some(inner) = value.strip_prefix("rgb(") {
        let inner = inner.split(')').next()?;
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() == 3 {
            let r = parts[0].trim().parse::<f32>().ok()? / 255.0;
            let g = parts[1].trim().parse::<f32>().ok()? / 255.0;
            let b = parts[2].trim().parse::<f32>().ok()? / 255.0;
            return Some([r, g, b]);
        }
    }
    None
}

fn has_page_break(elem: &HtmlNode) -> bool {
    let style = elem.attr("style").unwrap_or_default();
    let class = elem.attr("class").unwrap_or_default();
    style.contains("page-break-after: always")
        || style.contains("page-break-after:always")
        || style.contains("break-after: page")
        || style.contains("break-after:page")
        || class
            .split_whitespace()
            .any(|c| c == "page-break" || c == "page-break-after")
}

fn has_page_break_before(elem: &HtmlNode) -> bool {
    let style = elem.attr("style").unwrap_or_default().to_ascii_lowercase();
    let class = elem.attr("class").unwrap_or_default();
    style.contains("page-break-before: always")
        || style.contains("page-break-before:always")
        || style.contains("break-before: page")
        || style.contains("break-before:page")
        || class.split_whitespace().any(|c| c == "page-break-before")
}

fn has_break_inside_avoid(elem: &HtmlNode) -> bool {
    let style = elem.attr("style").unwrap_or_default().to_ascii_lowercase();
    style.contains("break-inside: avoid")
        || style.contains("break-inside:avoid")
        || style.contains("page-break-inside: avoid")
        || style.contains("page-break-inside:avoid")
}

/// Collects `<tr>` elements that are direct or `<tbody>`/`<thead>`/`<tfoot>`-wrapped
/// children of `table` — without descending into nested `<table>` elements.
fn table_rows(table: &HtmlNode) -> Vec<&HtmlNode> {
    let mut rows = Vec::new();
    for child in table.children() {
        match child.tag_name() {
            Some("tr") => rows.push(child),
            Some("tbody") | Some("thead") | Some("tfoot") => {
                // One level of tbody/thead/tfoot wrapping — stop here.
                for tr in child.children() {
                    if tr.tag_name() == Some("tr") {
                        rows.push(tr);
                    }
                }
            }
            // Nested <table> or other elements — skip.
            _ => {}
        }
    }
    rows
}

fn process_table(table: &HtmlNode, flow: &mut FlowDocument) -> Result<()> {
    let nested = table_rows(table)
        .iter()
        .any(|tr| table_cells(tr).any(contains_table));

    // Nested tables and width hints need the recursive layout.
    if nested || !column_hints(table).is_empty() {
        return flow.push_box_table(&box_table(table)?);
    }

    let mut rows: Vec<Vec<FlowTableCell>> = Vec::new();

    for tr in table_rows(table) {
        let cells: Vec<FlowTableCell> = table_cells(tr)
            .map(|e| {
                let colspan = parse_span_attribute(e, "colspan")?;
                let rowspan = parse_span_attribute(e, "rowspan")?;
                let mut cell = FlowTableCell::new(collect_text(e).trim().to_owned())
                    .with_colspan(colspan)
                    .with_rowspan(rowspan)
                    .with_alignment(cell_alignment(e));
                if let Some(padding) = parse_css_padding(e.attr("style").as_deref()) {
                    cell = cell.with_padding(padding);
                }
                Ok(cell)
            })
            .collect::<Result<Vec<_>>>()?;
        if !cells.is_empty() {
            rows.push(cells);
        }
    }

    if rows.is_empty() {
        return Ok(());
    }

    flow.push_table_cells(&rows, TableOptions::default())
}

/// The direct `<th>`/`<td>` children of a row.
fn table_cells(tr: &HtmlNode) -> impl Iterator<Item = &HtmlNode> {
    tr.children()
        .filter(|e| matches!(e.tag_name(), Some("th") | Some("td")))
}

fn cell_alignment(cell: &HtmlNode) -> TableCellAlignment {
    match parse_css_text_alignment(cell.attr("style").as_deref()) {
        Some(FlowTextAlignment::Center) => TableCellAlignment::Center,
        Some(FlowTextAlignment::Right) => TableCellAlignment::Right,
        _ => TableCellAlignment::Left,
    }
}

fn box_table(table: &HtmlNode) -> Result<BoxTable> {
    let mut rows = Vec::new();
    for tr in table_rows(table) {
        let cells = table_cells(tr)
            .map(|elem| {
                Ok(BoxCell {
                    colspan: parse_span_attribute(elem, "colspan")?,
                    rowspan: parse_span_attribute(elem, "rowspan")?,
                    padding: parse_css_padding(elem.attr("style").as_deref()),
                    alignment: cell_alignment(elem),
                    blocks: box_blocks(elem)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if !cells.is_empty() {
            rows.push(cells);
        }
    }
    Ok(BoxTable {
        hints: column_hints(table),
        rows,
    })
}

/// The text runs and tables of a cell, in document order.
fn box_blocks(cell: &HtmlNode) -> Result<Vec<BoxBlock>> {
    fn flush(text: &mut String, blocks: &mut Vec<BoxBlock>) {
        if !text.trim().is_empty() {
            blocks.push(BoxBlock::Text(text.trim().to_owned()));
        }
        text.clear();
    }
    fn break_line(text: &mut String) {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
    }
    fn visit(node: &HtmlNode, text: &mut String, blocks: &mut Vec<BoxBlock>) -> Result<()> {
        let Some(tag) = node.tag_name() else {
            text.push_str(node.as_text().unwrap_or_default());
            return Ok(());
        };
        match tag {
            "table" => {
                flush(text, blocks);
                blocks.push(BoxBlock::Table(box_table(node)?));
            }
            "br" => text.push('\n'),
            "script" | "style" | "head" => {}
            _ => {
                let block = matches!(
                    tag,
                    "p" | "div" | "li" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                );
                if block {
                    break_line(text);
                }
                for child in node.children() {
                    visit(child, text, blocks)?;
                }
                if block {
                    break_line(text);
                }
            }
        }
        Ok(())
    }

    let mut blocks = Vec::new();
    let mut text = String::new();
    for child in cell.children() {
        visit(child, &mut text, &mut blocks)?;
    }
    flush(&mut text, &mut blocks);
    Ok(blocks)
}

/// Column widths requested by `<col>` elements or by the cells themselves.
/// Empty when the table requests none.
fn column_hints(table: &HtmlNode) -> Vec<Option<WidthHint>> {
    let mut hints = Vec::new();
    let columns = table.children().flat_map(|child| match child.tag_name() {
        Some("colgroup") => child.children().collect(),
        _ => vec![child],
    });
    for col in columns.filter(|c| c.tag_name() == Some("col")) {
        let span = parse_span_attribute(col, "span").unwrap_or(1);
        let span = span.min(crate::flow::table::MAX_SPAN - hints.len());
        hints.extend(std::iter::repeat_n(parse_width(col), span));
    }

    // Cells fill in the columns `<col>` left open. Rows below a row span are
    // skipped, because their cells do not start at the first column.
    for tr in table_rows(table) {
        let mut column = 0;
        for cell in table_cells(tr) {
            let colspan = parse_span_attribute(cell, "colspan").unwrap_or(1).max(1);
            if colspan == 1
                && let Some(width) = parse_width(cell)
            {
                if hints.len() <= column {
                    hints.resize(column + 1, None);
                }
                hints[column].get_or_insert(width);
            }
            column += colspan;
            if column >= crate::flow::table::MAX_SPAN {
                break;
            }
        }
        if table_cells(tr).any(|cell| cell.attr("rowspan").is_some_and(|v| v != "1")) {
            break;
        }
    }
    if hints.iter().all(Option::is_none) {
        hints.clear();
    }
    hints
}

/// `width` from the style or the attribute of an element.
fn parse_width(elem: &HtmlNode) -> Option<WidthHint> {
    let styled = elem.attr("style").and_then(|style| {
        style
            .to_ascii_lowercase()
            .split(';')
            .find_map(|declaration| {
                let (name, value) = declaration.split_once(':')?;
                (name.trim() == "width").then(|| value.trim().to_owned())
            })
    });
    let value = styled.or_else(|| elem.attr("width"))?.to_ascii_lowercase();
    let value = value.trim();
    let (number, percent, scale) = if let Some(number) = value.strip_suffix('%') {
        (number, true, 1.0)
    } else if let Some(number) = value.strip_suffix("pt") {
        (number, false, 1.0)
    } else {
        (value.strip_suffix("px").unwrap_or(value), false, 0.75)
    };
    let number = number.trim().parse::<f32>().ok()? * scale;
    (number.is_finite() && number > 0.0).then_some(if percent {
        WidthHint::Percent(number.min(100.0))
    } else {
        WidthHint::Points(number)
    })
}

fn contains_table(root: &HtmlNode) -> bool {
    let mut stack: Vec<&HtmlNode> = root.children().collect();
    while let Some(node) = stack.pop() {
        if node.tag_name() == Some("table") {
            return true;
        }
        stack.extend(node.children());
    }
    false
}

fn parse_span_attribute(elem: &HtmlNode, name: &str) -> Result<usize> {
    elem.attr(name)
        .map(|value| {
            value
                .parse::<usize>()
                // The HTML standard caps spans at 1000.
                .map(|span| span.min(crate::flow::table::MAX_SPAN))
                .map_err(|_| Error::InvalidInput(format!("HTML {name} must be a positive integer")))
        })
        .transpose()
        .map(|value| value.unwrap_or(1))
}

fn parse_css_padding(style: Option<&str>) -> Option<f32> {
    let style = style?.to_ascii_lowercase();
    let start = style.find("padding:")? + "padding:".len();
    let value = style[start..].split(';').next()?.trim();
    let (number, scale) = value
        .strip_suffix("pt")
        .map(|value| (value.trim(), 1.0))
        .or_else(|| value.strip_suffix("px").map(|value| (value.trim(), 0.75)))?;
    let padding = number.parse::<f32>().ok()? * scale;
    (padding.is_finite() && padding >= 0.0).then_some(padding)
}

fn process_list(list: &HtmlNode, flow: &mut FlowDocument, ordered: bool) -> Result<()> {
    // Only collect direct <li> children to avoid duplicating text from nested lists.
    let items: Vec<String> = list
        .children()
        .filter(|e| e.tag_name() == Some("li"))
        .map(|li| collect_text(li).trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    if items.is_empty() {
        return Ok(());
    }

    let items_ref: Vec<&str> = items.iter().map(String::as_str).collect();
    flow.push_list(&items_ref, ordered)
}
