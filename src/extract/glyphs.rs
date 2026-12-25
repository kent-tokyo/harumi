//! Glyph placement and text bounding boxes.

use super::content::StreamSource;
use super::fonts::FontInfo;
use super::matrix::apply_ctm;
use super::page::normalize_rotation;
use super::types::{TextChar, TextFragment};
use std::borrow::Cow;

/// Horizontal advance, in text-space units (1/1000 em already divided out),
/// of a string whose codes all lack a Unicode mapping.  Such strings yield no
/// fragment, but their glyphs are drawn and move the text cursor.
/// One decoded glyph of a shown string, for per-character extraction.
pub(crate) struct ShownGlyph {
    /// Number of bytes of the shown string this glyph takes.
    pub(crate) len: usize,
    /// Unicode text (ligatures expanded); `None` for unmapped codes.
    pub(crate) text: Option<String>,
    /// Horizontal advance `w0` in em.
    pub(crate) w0: f32,
    /// Vertical advance `w1y` in em (negative = downwards).
    pub(crate) w1y: f32,
    /// Single-byte code 32, which `Tw` applies to.
    pub(crate) is_space: bool,
}

/// Split a shown string into glyphs, decoding like
/// [`decode_chars_to_fragment`].
pub(crate) fn shown_glyphs(char_bytes: &[u8], fi: &FontInfo) -> Vec<ShownGlyph> {
    let lookup = |code: u16| -> Option<String> {
        fi.to_unicode_text
            .get(&code)
            .cloned()
            .or_else(|| fi.to_unicode.get(&code).map(|ch| ch.to_string()))
    };
    // Most text has no ligature and is kept as it is.
    let expand = |mapped: String| {
        if !mapped.chars().any(|c| ligature_expansion(c).is_some()) {
            return mapped;
        }
        let mut out = String::new();
        push_expanding_ligatures(&mut out, &mapped);
        out
    };
    let glyph = |len: usize, code: u16, text: Option<String>, is_space: bool| ShownGlyph {
        len,
        text: text.map(expand).filter(|t| !t.is_empty()),
        w0: fi.advance_width(code) as f32 / 1000.0,
        w1y: fi.vertical_advance(code) as f32 / 1000.0,
        is_space,
    };
    if let Some(predefined) = fi.predefined {
        return predefined
            .decode(char_bytes)
            .into_iter()
            .map(|c| ShownGlyph {
                len: c.len,
                text: fi
                    .predefined_text(c)
                    .map(|text| expand(text.into_owned()))
                    .filter(|t| !t.is_empty()),
                w0: fi.advance_for_code(c.code) as f32 / 1000.0,
                w1y: fi.vertical_advance_for_code(c.code) as f32 / 1000.0,
                is_space: c.len == 1 && c.code == 32,
            })
            .collect();
    }
    if let Some(mixed) = fi.mixed_cmap() {
        // Two-byte codes are always above 0xFF, so 32 is the one-byte space.
        return mixed
            .split(char_bytes)
            .into_iter()
            .map(|code| {
                glyph(
                    if code > 0xFF { 2 } else { 1 },
                    code,
                    lookup(code),
                    code == 32,
                )
            })
            .collect();
    }
    if fi.bytes_per_char == 2 {
        if !char_bytes.len().is_multiple_of(2) {
            return Vec::new();
        }
        return char_bytes
            .chunks(2)
            .map(|c| {
                let code = u16::from_be_bytes([c[0], c[1]]);
                let text = lookup(code).or_else(|| {
                    fi.identity_fallback
                        .then(|| char::from_u32(code as u32))
                        .flatten()
                        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
                        .map(|c| c.to_string())
                });
                glyph(2, code, text, false)
            })
            .collect();
    }
    char_bytes
        .iter()
        .map(|&b| glyph(1, b as u16, lookup(b as u16), b == 32))
        .collect()
}

/// Text state needed to place glyphs of one shown string.
pub(super) struct GlyphPlacement {
    pub(super) ctm: [f32; 6],
    pub(super) tm_matrix: [f32; 4],
    pub(super) tf_font_size: f32,
    pub(super) horizontal_scale: f32,
    pub(super) char_spacing: f32,
    pub(super) word_spacing: f32,
    pub(super) invisible: bool,
}

impl GlyphPlacement {
    /// Text-space offset `(tx, ty)` → page space, relative to a user-space
    /// point (the Tm linear part, then the CTM).
    pub(super) fn to_page(&self, user: (f32, f32), tx: f32, ty: f32) -> (f32, f32) {
        let [a, b, c, d] = self.tm_matrix;
        apply_ctm(self.ctm, user.0 + a * tx + c * ty, user.1 + b * tx + d * ty)
    }

    /// Displacement in text space after `g`, as the renderer advances.
    pub(super) fn displacement(&self, g: &ShownGlyph, vertical: bool) -> (f32, f32) {
        let spacing = self.char_spacing + if g.is_space { self.word_spacing } else { 0.0 };
        if vertical {
            (0.0, g.w1y * self.tf_font_size + spacing)
        } else {
            (
                (g.w0 * self.tf_font_size + spacing) * self.horizontal_scale,
                0.0,
            )
        }
    }

    pub(super) fn requires_glyph_advance(&self, font: &FontInfo) -> bool {
        // Only use a fragment's measured width as the advance when it lies
        // along the positive x axis and the font has no variable-length codes.
        let [a, b, c, d] = self.tm_matrix;
        font.vertical
            || font.predefined.is_some()
            || a <= 0.0
            || d <= 0.0
            || b != 0.0
            || c != 0.0
            || self.ctm[1] != 0.0
            || self.ctm[2] != 0.0
            || self.ctm[0] < 0.0
    }

    pub(super) fn user_offset(&self, tx: f32, ty: f32) -> (f32, f32) {
        let [a, b, c, d] = self.tm_matrix;
        (a * tx + c * ty, b * tx + d * ty)
    }

    /// Total advance in user space, without measuring the glyphs' bounding box.
    pub(super) fn user_advance(&self, glyphs: &[ShownGlyph], vertical: bool) -> (f32, f32) {
        let (tx, ty) = glyphs.iter().fold((0.0, 0.0), |(x, y), g| {
            let (dx, dy) = self.displacement(g, vertical);
            (x + dx, y + dy)
        });
        self.user_offset(tx, ty)
    }

    /// Push one [`TextChar`] per mapped glyph, the string starting at the
    /// user-space point `origin`.
    pub(super) fn emit(
        &self,
        out: &mut Vec<TextChar>,
        fragment: usize,
        glyphs: &mut [ShownGlyph],
        origin: (f32, f32),
        fi: &FontInfo,
    ) {
        let vertical = fi.vertical;
        let size = self.tf_font_size;
        let (mut tx, mut ty) = (0.0f32, 0.0f32);
        for g in glyphs {
            let (dx, dy) = self.displacement(g, vertical);
            // The text moves into the character; only advances are read later.
            if let Some(text) = g.text.take() {
                // Em box corners in text space, relative to the glyph origin:
                // start-bottom, end-bottom, end-top, start-top.
                let corners = if vertical {
                    let vx = g.w0 / 2.0;
                    let vy = fi.vertical_origin as f32 / 1000.0;
                    let (x0, x1) = (-vx * size, (g.w0 - vx) * size);
                    let (y0, y1) = ((fi.descent - vy) * size, (fi.ascent - vy) * size);
                    [(x0, y1), (x0, y0), (x1, y0), (x1, y1)]
                } else {
                    let w = g.w0 * size * self.horizontal_scale;
                    let (y0, y1) = (fi.descent * size, fi.ascent * size);
                    [(0.0, y0), (w, y0), (w, y1), (0.0, y1)]
                };
                let mut quad = [0.0f32; 8];
                for (i, (cx, cy)) in corners.into_iter().enumerate() {
                    let (px, py) = self.to_page(origin, tx + cx, ty + cy);
                    quad[i * 2] = px;
                    quad[i * 2 + 1] = py;
                }
                let o = self.to_page(origin, tx, ty);
                let next = self.to_page(origin, tx + dx, ty + dy);
                let dir = if vertical {
                    self.to_page(origin, tx, ty - 1.0)
                } else {
                    self.to_page(origin, tx + 1.0, ty)
                };
                let up = self.to_page(origin, 0.0, 1.0);
                let base = self.to_page(origin, 0.0, 0.0);
                let font_size = size * ((up.0 - base.0).hypot(up.1 - base.1));
                out.push(TextChar {
                    text,
                    origin: [o.0, o.1],
                    advance: (next.0 - o.0).hypot(next.1 - o.1),
                    bbox: quad_bbox(&quad),
                    quad,
                    rotation_degrees: normalize_rotation(
                        (dir.1 - o.1).atan2(dir.0 - o.0).to_degrees(),
                    ),
                    vertical,
                    font_size,
                    invisible: self.invisible,
                    fragment,
                });
            }
            tx += dx;
            ty += dy;
        }
    }
}

pub(super) fn quad_bbox(q: &[f32; 8]) -> [f32; 4] {
    let xs = [q[0], q[2], q[4], q[6]];
    let ys = [q[1], q[3], q[5], q[7]];
    let min_x = xs.iter().copied().fold(f32::INFINITY, f32::min);
    let max_x = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let min_y = ys.iter().copied().fold(f32::INFINITY, f32::min);
    let max_y = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    [min_x, min_y, max_x - min_x, max_y - min_y]
}

/// Everything about a `Tj`/`TJ` operator that its strings share.
pub(super) struct ShowContext {
    pub(super) placement: GlyphPlacement,
    /// Uniform scale of the CTM.
    pub(super) scale: f32,
    /// Effective font size in page space.
    pub(super) font_size: f32,
    /// Font size along the x-axis, for advances.
    pub(super) x_font_size: f32,
    pub(super) color: [f32; 3],
    pub(super) opacity: f32,
    pub(super) render_mode: u8,
    pub(super) tm_y_scale: f32,
    pub(super) source: StreamSource,
    pub(super) op_range: (usize, usize),
    pub(super) tm_origin: Option<(f32, f32)>,
    pub(super) tm_x_scale: Option<f32>,
    pub(super) tm_line_origin: Option<(f32, f32)>,
}

/// The Unicode text of `code`, without copying a ToUnicode entry.
fn mapped_text(font: &FontInfo, code: u16) -> Option<Cow<'_, str>> {
    match font.to_unicode_text.get(&code) {
        Some(text) => Some(Cow::Borrowed(text)),
        None => font
            .to_unicode
            .get(&code)
            .map(|ch| Cow::Owned(ch.to_string())),
    }
}

/// The fragment for one string shown at page position `(x, y)`, or `None` if it
/// has no decodable text.
pub(super) fn decode_chars_to_fragment(
    char_bytes: &[u8],
    font_name: &[u8],
    font_info: &FontInfo,
    (x, y): (f32, f32),
    context: &ShowContext,
) -> Option<TextFragment> {
    if char_bytes.is_empty() {
        return None;
    }
    let GlyphPlacement {
        ctm,
        tm_matrix,
        tf_font_size,
        horizontal_scale,
        ..
    } = context.placement;

    let mut text = String::new();
    let mut total_advance = 0.0f32;
    let mut total_vertical_advance = 0.0f32;

    if let Some(predefined) = font_info.predefined {
        for c in predefined.decode(char_bytes) {
            total_advance += font_info.advance_for_code(c.code) as f32 / 1000.0;
            total_vertical_advance += font_info.vertical_advance_for_code(c.code) as f32 / 1000.0;
            if let Some(mapped) = font_info.predefined_text(c) {
                push_expanding_ligatures(&mut text, &mapped);
            }
        }
    }
    if let Some(mixed) = font_info.mixed_cmap() {
        for code in mixed.split(char_bytes) {
            total_advance += font_info.advance_width(code) as f32 / 1000.0;
            total_vertical_advance += font_info.vertical_advance(code) as f32 / 1000.0;
            if let Some(mapped) = font_info.to_unicode_text.get(&code) {
                push_expanding_ligatures(&mut text, mapped);
            }
        }
    }
    match font_info.bytes_per_char {
        _ if font_info.predefined.is_some() || font_info.mixed_cmap().is_some() => {}
        2 => {
            if !char_bytes.len().is_multiple_of(2) {
                return None;
            }
            for chunk in char_bytes.chunks(2) {
                let gid = u16::from_be_bytes([chunk[0], chunk[1]]);
                let mapped = mapped_text(font_info, gid).or_else(|| {
                    if font_info.identity_fallback {
                        char::from_u32(gid as u32)
                            .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
                            .map(|c| Cow::Owned(c.to_string()))
                    } else {
                        None
                    }
                });
                // Unmapped glyphs are still drawn: keep their advance so the
                // fragment width and the following text positions stay correct.
                let aw = font_info.advance_width(gid);
                total_advance += aw as f32 / 1000.0;
                total_vertical_advance += font_info.vertical_advance(gid) as f32 / 1000.0;
                let Some(mapped) = mapped else { continue };
                push_expanding_ligatures(&mut text, &mapped);
            }
        }
        _ => {
            for &b in char_bytes {
                let code = b as u16;
                let mapped = mapped_text(font_info, code);
                let aw = font_info.advance_width(code);
                total_advance += aw as f32 / 1000.0;
                let Some(mapped) = mapped else {
                    continue;
                };
                push_expanding_ligatures(&mut text, &mapped);
            }
        }
    }

    if text.is_empty() {
        return None;
    }
    // Fix 5: zero-width fallback — some fonts have missing /W entries and dw=0,
    // which would make every fragment 0-width and break column detection.
    if total_advance == 0.0 {
        total_advance = text.chars().count() as f32 * 0.5;
    }
    let (bbox_x, bbox_y, bbox_width, bbox_height, rotation_degrees) = if font_info.vertical {
        if total_vertical_advance == 0.0 {
            total_vertical_advance = text.chars().count() as f32 * -0.88;
        }
        let (x, y, width, height, rotation) =
            vertical_text_bbox(x, y, total_vertical_advance, tf_font_size, ctm, tm_matrix);
        (x, y, width, height, rotation)
    } else {
        let (x, y, width, height) = text_bbox(
            x,
            y,
            total_advance,
            tf_font_size,
            horizontal_scale,
            ctm,
            tm_matrix,
        );
        (x, y, width, height, text_rotation_degrees(ctm, tm_matrix))
    };
    let space_advance = font_info
        .space_code()
        .map(|gid| font_info.advance_width(gid) as f32 / 1000.0 * context.x_font_size)
        .unwrap_or(0.0);
    Some(TextFragment {
        text,
        x: bbox_x,
        y: bbox_y,
        width: bbox_width,
        height: bbox_height,
        rotation_degrees,
        font_size: context.font_size,
        font_name: String::from_utf8_lossy(font_name).into_owned(),
        color: context.color,
        opacity: context.opacity,
        invisible: context.render_mode == 3,
        is_bold: font_info.is_bold,
        is_italic: font_info.is_italic,
        font_family: font_info.font_family.clone(),
        base_font: font_info.base_font.clone(),
        space_advance,
        tf_font_size,
        tm_y_scale: context.tm_y_scale,
        source_stream: context.source.stream,
        source_op_start: Some(context.op_range.0),
        source_op_end: Some(context.op_range.1),
        source_xobject: context.source.xobject,
        tm_origin_x: context.tm_origin.map(|p| p.0),
        tm_origin_y: context.tm_origin.map(|p| p.1),
        tm_x_scale: context.tm_x_scale,
        tm_lm_x: context.tm_line_origin.map(|p| p.0),
        tm_lm_y: context.tm_line_origin.map(|p| p.1),
    })
}

/// Expand a Latin typographic ligature (U+FB00..U+FB06) to its letters.
pub(crate) fn ligature_expansion(ch: char) -> Option<&'static str> {
    Some(match ch {
        '\u{FB00}' => "ff",
        '\u{FB01}' => "fi",
        '\u{FB02}' => "fl",
        '\u{FB03}' => "ffi",
        '\u{FB04}' => "ffl",
        '\u{FB05}' | '\u{FB06}' => "st",
        _ => return None,
    })
}

/// Append decoded glyph text, expanding Latin ligatures so that extracted
/// text is searchable as plain letters ("ﬁle" becomes "file").
pub(crate) fn push_expanding_ligatures(out: &mut String, mapped: &str) {
    for ch in mapped.chars() {
        match ligature_expansion(ch) {
            Some(s) => out.push_str(s),
            None => out.push(ch),
        }
    }
}

pub(super) fn text_rotation_degrees(ctm: [f32; 6], tm_matrix: [f32; 4]) -> f32 {
    let [a, b, _, _] = tm_matrix;
    let x = ctm[0] * a + ctm[2] * b;
    let y = ctm[1] * a + ctm[3] * b;
    if x.abs() < 0.0001 && y.abs() < 0.0001 {
        0.0
    } else {
        normalize_rotation(y.atan2(x).to_degrees())
    }
}

/// Compute a conservative bbox for Identity-V text using the PDF vertical
/// displacement from `/DW2` or `/W2`.
pub(super) fn vertical_text_bbox(
    x: f32,
    y: f32,
    advance: f32,
    tf_font_size: f32,
    ctm: [f32; 6],
    tm_matrix: [f32; 4],
) -> (f32, f32, f32, f32, f32) {
    let [a, b, c, d] = tm_matrix;
    let glyph_axis = (
        (ctm[0] * a + ctm[2] * b) * tf_font_size,
        (ctm[1] * a + ctm[3] * b) * tf_font_size,
    );
    let vertical_axis = (
        (ctm[0] * c + ctm[2] * d) * advance,
        (ctm[1] * c + ctm[3] * d) * advance,
    );
    let corners = [
        (x, y),
        (x + glyph_axis.0, y + glyph_axis.1),
        (x + vertical_axis.0, y + vertical_axis.1),
        (
            x + glyph_axis.0 + vertical_axis.0,
            y + glyph_axis.1 + vertical_axis.1,
        ),
    ];
    let min_x = corners
        .iter()
        .map(|point| point.0)
        .fold(f32::INFINITY, f32::min);
    let max_x = corners
        .iter()
        .map(|point| point.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = corners
        .iter()
        .map(|point| point.1)
        .fold(f32::INFINITY, f32::min);
    let max_y = corners
        .iter()
        .map(|point| point.1)
        .fold(f32::NEG_INFINITY, f32::max);
    let rotation = normalize_rotation(vertical_axis.1.atan2(vertical_axis.0).to_degrees());
    (min_x, min_y, max_x - min_x, max_y - min_y, rotation)
}

/// Convert the text-space rectangle into an axis-aligned page-space bbox.
/// The four corners are transformed by the full CTM × Tm linear part, so
/// rotated and sheared text is represented by its enclosing rectangle.
pub(super) fn text_bbox(
    x: f32,
    y: f32,
    advance: f32,
    tf_font_size: f32,
    horizontal_scale: f32,
    ctm: [f32; 6],
    tm_matrix: [f32; 4],
) -> (f32, f32, f32, f32) {
    let [a, b, c, d] = tm_matrix;
    let horizontal = (
        (ctm[0] * a + ctm[2] * b) * tf_font_size * horizontal_scale * advance,
        (ctm[1] * a + ctm[3] * b) * tf_font_size * horizontal_scale * advance,
    );
    let vertical = (
        (ctm[0] * c + ctm[2] * d) * tf_font_size,
        (ctm[1] * c + ctm[3] * d) * tf_font_size,
    );
    if horizontal.1.abs() < 0.0001 && vertical.0.abs() < 0.0001 {
        return (x, y, horizontal.0.abs(), vertical.1.abs());
    }
    let origin = (x, y);
    let corners = [
        origin,
        (origin.0 + horizontal.0, origin.1 + horizontal.1),
        (origin.0 + vertical.0, origin.1 + vertical.1),
        (
            origin.0 + horizontal.0 + vertical.0,
            origin.1 + horizontal.1 + vertical.1,
        ),
    ];
    let min_x = corners
        .iter()
        .map(|point| point.0)
        .fold(f32::INFINITY, f32::min);
    let max_x = corners
        .iter()
        .map(|point| point.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = corners
        .iter()
        .map(|point| point.1)
        .fold(f32::INFINITY, f32::min);
    let max_y = corners
        .iter()
        .map(|point| point.1)
        .fold(f32::NEG_INFINITY, f32::max);
    (min_x, min_y, max_x - min_x, max_y - min_y)
}
