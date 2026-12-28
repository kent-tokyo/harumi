use std::collections::{BTreeMap, HashMap};

use crate::extract::{
    FontCache, FontInfo, collect_fonts, collect_fonts_cached, collect_fonts_from_resources,
    collect_fonts_from_resources_cached, collect_inherited_xobject_ids, decode_hex_bytes,
    is_pdf_delimiter, is_pdf_whitespace, page_content_streams, parse_literal_string, resolve_dict,
};
use crate::font::FontHandle;

#[path = "replace_engine.rs"]
mod engine;

pub(crate) struct TextReplaceOp {
    pub font: FontHandle,
    pub old_text: String,
    pub new_text: String,
    /// Override the font size used for the replacement text.
    /// When `Some(fs)`, the new `Tf` operator uses `fs`; the original font is
    /// restored at the stream's original size.  `None` preserves the stream size.
    pub font_size_override: Option<f32>,
    /// Character spacing (PDF `Tc` operator, text-space points) applied to the
    /// replacement text.  `0 Tc` is restored immediately after.  `None` = no-op.
    pub char_spacing: Option<f32>,
    /// Relative size multiplier applied to the stream's `Tf` size (wins over
    /// `font_size_override`).
    pub font_scale: Option<f32>,
    /// Character spacing in em units of the stream font size (wins over
    /// `char_spacing`).
    pub char_spacing_em: Option<f32>,
    /// Fit the replacement into the original text's width.
    pub fit: Option<FitParams>,
}

/// Parameters for fitting a replacement into the width of the original text.
///
/// A replacement wider than the original is first compressed horizontally
/// with `Tz` down to `min_h_scale`, then its font size is reduced down to
/// `min_font_scale` × the original size.  Narrower replacements are left as is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FitParams {
    pub min_h_scale: f32,
    pub min_font_scale: f32,
    /// Available width as a multiple of the original text's width.
    pub width_factor: f32,
}

impl FitParams {
    /// Returns `(horizontal_scale, font_scale)` that make text of natural
    /// width `natural` fit into `avail`.
    pub(crate) fn solve(&self, natural: f32, avail: f32) -> (f32, f32) {
        if natural.is_nan()
            || avail.is_nan()
            || natural <= 0.0
            || avail <= 0.0
            || natural <= avail * 1.0005
        {
            return (1.0, 1.0);
        }
        let s = avail / natural;
        let min_h = self.min_h_scale.clamp(0.1, 1.0);
        if s >= min_h {
            (s, 1.0)
        } else {
            let f = (s / min_h).max(self.min_font_scale.clamp(0.05, 1.0));
            (min_h, f)
        }
    }
}

pub(crate) struct ResolvedReplacement {
    pub old_text: String,
    pub new_text: String,
    pub new_pdf_font_name: Vec<u8>,
    pub char_to_gid: BTreeMap<char, u16>,
    pub gid_to_advance: BTreeMap<u16, u16>,
    pub units_per_em: u16,
    /// See [`TextReplaceOp::font_size_override`].
    pub font_size_override: Option<f32>,
    /// See [`TextReplaceOp::char_spacing`].
    pub char_spacing: Option<f32>,
    /// See [`TextReplaceOp::font_scale`].
    pub font_scale: Option<f32>,
    /// See [`TextReplaceOp::char_spacing_em`].
    pub char_spacing_em: Option<f32>,
    /// See [`TextReplaceOp::fit`].
    pub fit: Option<FitParams>,
}

impl ResolvedReplacement {
    /// `Tf` operand for the replacement given the stream's current `Tf` size.
    fn display_size(&self, stream_font_size: f32) -> f32 {
        match (self.font_scale, self.font_size_override) {
            (Some(scale), _) => stream_font_size * scale,
            (None, Some(fs)) => fs,
            (None, None) => stream_font_size,
        }
    }

    /// Text-space `Tc` for the replacement given the stream's current `Tf` size.
    fn tc(&self, stream_font_size: f32) -> f32 {
        match self.char_spacing_em {
            Some(em) => em * self.display_size(stream_font_size),
            None => self.char_spacing.unwrap_or(0.0),
        }
    }

    fn has_size_or_spacing_override(&self) -> bool {
        self.font_size_override.is_some()
            || self.font_scale.is_some()
            || self.char_spacing.is_some()
            || self.char_spacing_em.is_some()
    }
}

pub(crate) struct TextReplacePreserveOp {
    pub old_text: String,
    pub new_text: String,
    /// Fit the replacement into the original text's width.
    pub fit: Option<FitParams>,
}

/// Parameters for wrapping a resubset replacement onto several lines.
///
/// Continuation lines start at the line start (`Tlm`) and move down by
/// `line_height`; the line matrix is restored afterwards so following text in
/// the same block keeps its position.
#[derive(Clone)]
pub(crate) struct WrapParams {
    pub font_bytes: Vec<u8>,
    /// Distance between baselines in text space.  `None` uses the stream's
    /// leading (`TL`) when set, else 1.2 × the font size.
    pub line_height: Option<f32>,
    /// Maximum line width in text space.  `None` wraps to the width of the
    /// original text.
    pub max_width: Option<f32>,
}

/// Text replacement operation using font subsetting with optional line wrapping.
///
/// Replaces `old_text` with `new_text`, expanding the PDF's embedded font
/// subset to include new characters. The `wrap` field reserves space for
/// future multi-line text wrapping support.
pub(crate) struct TextReplaceResubsetOp {
    pub old_text: String,
    pub new_text: String,
    pub font_bytes: Vec<u8>,
    pub wrap: Option<WrapParams>,
    pub fit: Option<FitParams>,
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Scans the existing content streams for `old_text` and returns the match count.
///
/// Matches text accumulated across consecutive Tj/TJ operators within the same
/// font context (cross-operator matching). When `new_text` is `Some`, each match
/// is also validated against the font's ToUnicode map.
pub(crate) fn count_matches_in_page(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
    old_text: &str,
    new_text: Option<&str>,
) -> crate::Result<usize> {
    if old_text.is_empty() {
        return Ok(0);
    }
    let mut fonts = FontCache::new();
    let existing_fonts = collect_fonts_cached(doc, page_id, &mut fonts);
    let streams = page_content_streams(doc, page_id);
    let mut total = 0usize;

    let pattern_chars: Vec<char> = old_text.chars().collect();
    let plen = pattern_chars.len();

    total += count_matches_in_raw_streams(
        &streams.iter().map(|v| v.as_slice()).collect::<Vec<_>>(),
        &existing_fonts,
        old_text,
        new_text,
        &pattern_chars,
        plen,
    )?;

    // Also scan Form XObject streams — Chrome/Skia PDFs place all text in XObjects
    // referenced from inherited /Resources rather than in the page content streams.
    total += count_matches_in_inherited_xobjects(
        doc,
        page_id,
        old_text,
        new_text,
        &pattern_chars,
        plen,
        &mut fonts,
    )?;

    Ok(total)
}

/// Count pattern matches inside Form XObjects discovered via inherited resources.
fn count_matches_in_inherited_xobjects(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
    old_text: &str,
    new_text: Option<&str>,
    pattern_chars: &[char],
    plen: usize,
    fonts: &mut FontCache,
) -> crate::Result<usize> {
    use lopdf::Object;
    let mut total = 0usize;

    for xobj_id in collect_inherited_xobject_ids(doc, page_id) {
        let Ok(xobj_obj) = doc.get_object(xobj_id) else {
            continue;
        };
        let Ok(xobj_stream) = xobj_obj.as_stream() else {
            continue;
        };
        let is_form = xobj_stream.dict.get(b"Subtype").ok().and_then(|o| {
            if let Object::Name(n) = o {
                Some(n.as_slice())
            } else {
                None
            }
        }) == Some(b"Form");
        if !is_form {
            continue;
        }
        let content = if xobj_stream.dict.get(b"Filter").is_ok() {
            let mut owned = xobj_stream.clone();
            if crate::limits::decompress(&mut owned).is_err() {
                continue;
            }
            owned.content
        } else {
            xobj_stream.content.clone()
        };
        let xobj_fonts = xobj_stream
            .dict
            .get(b"Resources")
            .ok()
            .and_then(|res_ref| resolve_dict(doc, res_ref))
            .map(|res_dict| collect_fonts_from_resources_cached(doc, res_dict, fonts))
            .unwrap_or_default();
        if xobj_fonts.is_empty() {
            continue;
        }
        total += count_matches_in_raw_streams(
            &[content.as_slice()],
            &xobj_fonts,
            old_text,
            new_text,
            pattern_chars,
            plen,
        )?;
    }

    Ok(total)
}

/// Count pattern matches in a slice of raw content stream bytes using the given font map.
fn count_matches_in_raw_streams(
    streams: &[&[u8]],
    fonts: &crate::extract::FontMap,
    old_text: &str,
    new_text: Option<&str>,
    pattern_chars: &[char],
    plen: usize,
) -> crate::Result<usize> {
    let mut total = 0usize;

    for &bytes in streams {
        let ops = parse_ops(bytes);
        // SECURITY: Prevent excessive CPU on huge inputs (naive search is O(n*m)).
        const MAX_SEARCH_COMPLEXITY: usize = 100_000_000;
        let search_complexity = bytes.len().saturating_mul(old_text.len());
        if search_complexity > MAX_SEARCH_COMPLEXITY {
            return Err(crate::Error::InvalidInput(format!(
                "text search complexity too high ({}*{} > {}); text or pattern too long",
                bytes.len(),
                old_text.len(),
                MAX_SEARCH_COMPLEXITY
            )));
        }
        total += engine::count_line_matches(&ops, fonts, old_text, new_text)?;

        // Cross-BT pass: count matches spanning multiple BT/ET blocks.
        // Chrome/Skia Type3 PDFs place one character per BT/Tj/ET block, so
        // neither the per-segment nor the cross-Tf pass ever finds multi-char text.
        // Mirror diagnose_match_failure() Tier 3: track font without in_bt guard.
        // The `first_bt != last_bt` guard prevents double-counting intra-BT matches.
        if plen > 0 {
            struct BtChar {
                ch: char,
                bt_op: usize,
            }
            let mut bt_chars: Vec<BtChar> = Vec::new();
            let mut cur_font_cb: Vec<u8> = Vec::new();
            let mut cur_bt_op_cb: usize = 0;

            for (op_idx, op) in ops.iter().enumerate() {
                match op.keyword.as_slice() {
                    b"BT" => {
                        cur_bt_op_cb = op_idx;
                    }
                    b"Tf" => {
                        if let Some(Operand::Name(name)) = op.operands.first() {
                            cur_font_cb = name.clone();
                        }
                    }
                    b"Tj" => {
                        if let Some(Operand::Str(str_bytes)) = op.operands.first() {
                            let Some(fi) = fonts.get(&cur_font_cb) else {
                                continue;
                            };
                            let bt = cur_bt_op_cb;
                            if fi.bytes_per_char == 2 {
                                if str_bytes.len().is_multiple_of(2) {
                                    for chunk in str_bytes.chunks(2) {
                                        let gid = u16::from_be_bytes([chunk[0], chunk[1]]);
                                        if let Some(&ch) = fi.to_unicode.get(&gid) {
                                            bt_chars.push(BtChar { ch, bt_op: bt });
                                        }
                                    }
                                }
                            } else {
                                for &b in str_bytes.iter() {
                                    if let Some(&ch) = fi.to_unicode.get(&(b as u16)) {
                                        bt_chars.push(BtChar { ch, bt_op: bt });
                                    }
                                }
                            }
                        }
                    }
                    b"TJ" => {
                        if let Some(Operand::Array(arr)) = op.operands.first() {
                            let Some(fi) = fonts.get(&cur_font_cb) else {
                                continue;
                            };
                            let bt = cur_bt_op_cb;
                            for elem in arr {
                                if let ArrElem::Str(str_bytes) = elem {
                                    if fi.bytes_per_char == 2 {
                                        if str_bytes.len().is_multiple_of(2) {
                                            for chunk in str_bytes.chunks(2) {
                                                let gid = u16::from_be_bytes([chunk[0], chunk[1]]);
                                                if let Some(&ch) = fi.to_unicode.get(&gid) {
                                                    bt_chars.push(BtChar { ch, bt_op: bt });
                                                }
                                            }
                                        }
                                    } else {
                                        for &b in str_bytes.iter() {
                                            if let Some(&ch) = fi.to_unicode.get(&(b as u16)) {
                                                bt_chars.push(BtChar { ch, bt_op: bt });
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            let flat_chars: Vec<char> = bt_chars.iter().map(|c| c.ch).collect();
            let mut pos = 0usize;
            while pos + plen <= flat_chars.len() {
                if flat_chars[pos..pos + plen] == pattern_chars[..] {
                    if bt_chars[pos].bt_op != bt_chars[pos + plen - 1].bt_op {
                        total += 1;
                    }
                    pos += plen;
                } else {
                    pos += 1;
                }
            }
        }
    }

    Ok(total)
}

fn validate_chars_in_font(
    text: &str,
    font_name: &[u8],
    existing_fonts: &crate::extract::FontMap,
) -> crate::Result<()> {
    let Some(fi) = existing_fonts.get(font_name) else {
        return Ok(());
    };
    let char_to_gid: std::collections::HashMap<char, u16> =
        fi.to_unicode.iter().map(|(&gid, &ch)| (ch, gid)).collect();
    let font_name_str = String::from_utf8_lossy(font_name).into_owned();
    for ch in text.chars() {
        let gid = match char_to_gid.get(&ch) {
            Some(&g) => g,
            None => {
                return Err(crate::Error::FontCharNotMapped {
                    ch,
                    font_name: font_name_str,
                });
            }
        };
        // Simple fonts use 1-byte encoding; gid must fit in u8
        if fi.bytes_per_char == 1 && gid > 255 {
            return Err(crate::Error::FontCharNotMapped {
                ch,
                font_name: font_name_str,
            });
        }
    }
    Ok(())
}

/// Rewrite all content streams for a page, applying the given replacements.
/// Returns `(rewritten_bytes, fonts_used)` where `fonts_used` is the set of
/// `new_pdf_font_name` values that were actually emitted into the rewritten stream.
pub(crate) fn rewrite_page_streams(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
    resolved: &[ResolvedReplacement],
) -> (Vec<u8>, std::collections::HashSet<Vec<u8>>) {
    let existing_fonts = collect_fonts(doc, page_id);
    let streams = page_content_streams(doc, page_id);
    let mut out = Vec::new();
    let mut fonts_used = std::collections::HashSet::new();
    for bytes in &streams {
        let (rewritten, used) = rewrite_content_stream(bytes, resolved, &existing_fonts);
        out.extend_from_slice(&rewritten);
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        fonts_used.extend(used);
    }
    (out, fonts_used)
}

/// Rewrite Form XObject content streams referenced via the page's inherited /Resources.
///
/// Chrome/Skia PDFs place all text inside Form XObjects (invoked by `Do` from the main
/// page stream) rather than in the page stream itself.  This function discovers those
/// XObjects, rewrites each one's content stream with the given replacements, and returns
/// `(xobj_id, new_content, fonts_used_in_that_xobj)` for every XObject that was modified.
///
/// The caller is responsible for:
/// - Writing `new_content` back into the XObject stream object.
/// - Registering any fonts in `fonts_used_in_that_xobj` inside the XObject's own
///   `/Resources/Font` dictionary (not the page's resources).
pub(crate) fn rewrite_form_xobject_streams(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
    resolved: &[ResolvedReplacement],
) -> Vec<(lopdf::ObjectId, Vec<u8>, std::collections::HashSet<Vec<u8>>)> {
    use lopdf::Object;

    let xobj_ids = collect_inherited_xobject_ids(doc, page_id);
    let mut results = Vec::new();

    for xobj_id in xobj_ids {
        let Ok(xobj_obj) = doc.get_object(xobj_id) else {
            continue;
        };
        let Ok(xobj_stream) = xobj_obj.as_stream() else {
            continue;
        };

        let is_form = xobj_stream.dict.get(b"Subtype").ok().and_then(|o| {
            if let Object::Name(n) = o {
                Some(n.as_slice())
            } else {
                None
            }
        }) == Some(b"Form");
        if !is_form {
            continue;
        }

        let content = if xobj_stream.dict.get(b"Filter").is_ok() {
            let mut owned = xobj_stream.clone();
            if crate::limits::decompress(&mut owned).is_err() {
                continue;
            }
            owned.content
        } else {
            xobj_stream.content.clone()
        };

        let xobj_fonts = xobj_stream
            .dict
            .get(b"Resources")
            .ok()
            .and_then(|res_ref| resolve_dict(doc, res_ref))
            .map(|res_dict| collect_fonts_from_resources(doc, res_dict))
            .unwrap_or_default();

        if xobj_fonts.is_empty() {
            continue;
        }

        let (new_content, fonts_used) = rewrite_content_stream(&content, resolved, &xobj_fonts);
        if !fonts_used.is_empty() {
            results.push((xobj_id, new_content, fonts_used));
        }
    }

    results
}

pub(crate) fn rewrite_page_streams_preserve_font(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
    replacements: &[TextReplacePreserveOp],
    wrap_params_by_old_text: Option<&HashMap<String, crate::replace::WrapParams>>,
) -> crate::Result<Vec<u8>> {
    let existing_fonts = collect_fonts(doc, page_id);
    let streams = page_content_streams(doc, page_id);
    let mut out = Vec::new();
    for bytes in &streams {
        let rewritten = rewrite_stream_preserve_font(
            bytes,
            replacements,
            &existing_fonts,
            wrap_params_by_old_text,
        )?;
        out.extend_from_slice(&rewritten);
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }
    }
    Ok(out)
}

/// Preserve-font counterpart of [`rewrite_form_xobject_streams`]: rewrites
/// Form XObjects reached from the page's inherited resources with each form's
/// own fonts, returning `(xobj_id, new_content)` for every form that changed.
///
/// [`count_matches_in_page`] counts matches inside these forms, so without
/// this pass a preserve-font replacement could report a match yet leave the
/// form's text untouched.
pub(crate) fn rewrite_form_xobject_streams_preserve_font(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
    replacements: &[TextReplacePreserveOp],
) -> crate::Result<Vec<(lopdf::ObjectId, Vec<u8>)>> {
    use lopdf::Object;
    let mut results = Vec::new();
    let mut fonts = FontCache::new();
    for xobj_id in collect_inherited_xobject_ids(doc, page_id) {
        let Ok(xobj_stream) = doc.get_object(xobj_id).and_then(|o| o.as_stream()) else {
            continue;
        };
        let is_form = matches!(
            xobj_stream.dict.get(b"Subtype"),
            Ok(Object::Name(n)) if n.as_slice() == b"Form"
        );
        if !is_form {
            continue;
        }
        let content = if xobj_stream.dict.get(b"Filter").is_ok() {
            let mut owned = xobj_stream.clone();
            if crate::limits::decompress(&mut owned).is_err() {
                continue;
            }
            owned.content
        } else {
            xobj_stream.content.clone()
        };
        let xobj_fonts = xobj_stream
            .dict
            .get(b"Resources")
            .ok()
            .and_then(|res_ref| resolve_dict(doc, res_ref))
            .map(|res_dict| collect_fonts_from_resources_cached(doc, res_dict, &mut fonts))
            .unwrap_or_default();
        if xobj_fonts.is_empty() {
            continue;
        }
        let rewritten = rewrite_stream_preserve_font(&content, replacements, &xobj_fonts, None)?;
        if rewritten != content {
            results.push((xobj_id, rewritten));
        }
    }
    Ok(results)
}

fn rewrite_stream_preserve_font(
    bytes: &[u8],
    replacements: &[TextReplacePreserveOp],
    existing_fonts: &crate::extract::FontMap,
    wrap_params_by_old_text: Option<&HashMap<String, crate::replace::WrapParams>>,
) -> crate::Result<Vec<u8>> {
    if replacements.is_empty() {
        return Ok(bytes.to_vec());
    }
    let ops = parse_ops(bytes);
    let mode = engine::Mode::Preserve {
        reps: replacements,
        wrap: wrap_params_by_old_text,
    };
    let (out, _) = engine::rewrite(bytes, &ops, &mode, existing_fonts)?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Stream rewriter
// ---------------------------------------------------------------------------

/// Returns `(rewritten_bytes, fonts_used)`.
/// `fonts_used` contains the `new_pdf_font_name` values of replacements that were actually applied.
/// Matches may start/end anywhere inside a `Tj`/`TJ` and span several operators,
/// font switches and BT/ET blocks (see [`engine`]).
pub(crate) fn rewrite_content_stream(
    bytes: &[u8],
    replacements: &[ResolvedReplacement],
    existing_fonts: &crate::extract::FontMap,
) -> (Vec<u8>, std::collections::HashSet<Vec<u8>>) {
    if replacements.is_empty() {
        return (bytes.to_vec(), std::collections::HashSet::new());
    }
    // Pass 1: matches spanning BT/ET blocks (Chrome/Skia Type3 pattern).
    let (bytes, mut fonts_used) = rewrite_cross_bt(bytes, replacements, existing_fonts);
    // Pass 2: intra-BT line matches.  Text emitted by pass 1 uses the new font,
    // which is not in `existing_fonts`, so it cannot be matched again.
    let ops = parse_ops(&bytes);
    let mode = engine::Mode::NewFont(replacements);
    match engine::rewrite(&bytes, &ops, &mode, existing_fonts) {
        Ok((out, used)) => {
            fonts_used.extend(used);
            (out, fonts_used)
        }
        Err(_) => (bytes, fonts_used),
    }
}

/// Rewrite matches that span multiple BT/ET blocks.  Each match is condensed
/// into the first block; the remaining blocks of the match are dropped.
fn rewrite_cross_bt(
    bytes: &[u8],
    replacements: &[ResolvedReplacement],
    existing_fonts: &crate::extract::FontMap,
) -> (Vec<u8>, std::collections::HashSet<Vec<u8>>) {
    let mut fonts_used = std::collections::HashSet::new();
    let ops = parse_ops(bytes);
    let cross_bt = find_cross_bt_matches(&ops, replacements, existing_fonts);
    if cross_bt.is_empty() {
        return (bytes.to_vec(), fonts_used);
    }
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut last_copied = 0usize;
    let mut first_bt_to_cbt: HashMap<usize, usize> = HashMap::new();
    for (cbt_idx, cbt) in cross_bt.iter().enumerate() {
        first_bt_to_cbt.insert(cbt.first_bt_op, cbt_idx);
    }
    let mut skip_bt_end: Option<usize> = None;
    for (op_idx, op) in ops.iter().enumerate() {
        if let Some(skip_end) = skip_bt_end {
            if op_idx <= skip_end {
                continue;
            }
            skip_bt_end = None;
        }
        if op.keyword.as_slice() != b"BT" {
            continue;
        }
        let Some(&cbt_idx) = first_bt_to_cbt.get(&op_idx) else {
            continue;
        };
        let cbt = &cross_bt[cbt_idx];
        let r = &replacements[cbt.replacement_idx];
        out.extend_from_slice(&bytes[last_copied..op.start]);
        out.extend_from_slice(&bytes[op.start..ops[cbt.anchor_tj_op].start]);
        if !cbt.prefix_raw.is_empty() {
            out.extend_from_slice(&encode_str_hex(&cbt.prefix_raw));
            out.extend_from_slice(b" Tj\n");
        }
        let display_fs = r.display_size(cbt.font_size);
        let orig_w = cbt.orig_width * cbt.font_size;
        let new_w = effective_new_width(r, display_fs);
        out.extend_from_slice(&emit_replacement(
            r,
            &cbt.font_name,
            cbt.font_size,
            orig_w - new_w,
        ));
        if !cbt.suffix_raw.is_empty() {
            out.extend_from_slice(&encode_str_hex(&cbt.suffix_raw));
            out.extend_from_slice(b" Tj\n");
        }
        out.extend_from_slice(b"ET\n");
        fonts_used.insert(r.new_pdf_font_name.clone());
        last_copied = ops[cbt.last_et_op].end;
        skip_bt_end = Some(cbt.last_et_op);
    }
    out.extend_from_slice(&bytes[last_copied..]);
    (out, fonts_used)
}

// ---------------------------------------------------------------------------
// Replacement emission
// ---------------------------------------------------------------------------

fn emit_replacement(
    r: &ResolvedReplacement,
    orig_font_name: &[u8],
    stream_font_size: f32,
    width_delta: f32,
) -> Vec<u8> {
    // Use the override when set; otherwise keep the stream font size.
    let display_size = r.display_size(stream_font_size);
    let tc = r.tc(stream_font_size);
    let mut out = Vec::new();
    // Set character spacing when requested.
    if tc.abs() > 0.0001 {
        push_number(&mut out, tc);
        out.extend_from_slice(b" Tc\n");
    }
    // Switch to replacement font
    out.push(b'/');
    out.extend_from_slice(&r.new_pdf_font_name);
    out.push(b' ');
    push_number(&mut out, display_size);
    out.extend_from_slice(b" Tf\n");
    // Replacement text
    out.extend_from_slice(&gids_hex(r));
    out.extend_from_slice(b" Tj\n");
    // Restore character spacing to neutral.
    if tc.abs() > 0.0001 {
        out.extend_from_slice(b"0 Tc\n");
    }
    // Restore original font at the STREAM size (not the display size).
    out.push(b'/');
    out.extend_from_slice(orig_font_name);
    out.push(b' ');
    push_number(&mut out, stream_font_size);
    out.extend_from_slice(b" Tf\n");
    // Width compensation: a TJ kerning number moves the *current* position.
    // (`Td` would be relative to the line start and misplace what follows.)
    if width_delta.abs() > 0.01 && stream_font_size.abs() > 1e-6 && width_delta.is_finite() {
        out.push(b'[');
        push_number(&mut out, -width_delta / stream_font_size * 1000.0);
        out.extend_from_slice(b"] TJ\n");
    }
    out
}

// ---------------------------------------------------------------------------
// Width helpers
// ---------------------------------------------------------------------------

fn new_width(r: &ResolvedReplacement, font_size: f32) -> f32 {
    let upm = r.units_per_em as f32;
    r.new_text
        .chars()
        .map(|ch| {
            let gid = *r.char_to_gid.get(&ch).unwrap_or(&0);
            *r.gid_to_advance.get(&gid).unwrap_or(&1000) as f32 * font_size / upm
        })
        .sum()
}

/// Effective advance width of the replacement text at `font_size`, including Tc spacing.
fn effective_new_width(r: &ResolvedReplacement, font_size: f32) -> f32 {
    let natural = new_width(r, font_size);
    let tc = match r.char_spacing_em {
        Some(em) => em * font_size,
        None => r.char_spacing.unwrap_or(0.0),
    };
    if tc.abs() < 0.0001 {
        natural
    } else {
        natural + tc * r.new_text.chars().count() as f32
    }
}

// ---------------------------------------------------------------------------
// Encode helpers
// ---------------------------------------------------------------------------

fn gids_hex(r: &ResolvedReplacement) -> Vec<u8> {
    let mut out = vec![b'<'];
    for ch in r.new_text.chars() {
        let gid = *r.char_to_gid.get(&ch).unwrap_or(&0);
        let [hi, lo] = gid.to_be_bytes();
        out.push(hex_nibble(hi >> 4));
        out.push(hex_nibble(hi & 0xF));
        out.push(hex_nibble(lo >> 4));
        out.push(hex_nibble(lo & 0xF));
    }
    out.push(b'>');
    out
}

pub(crate) fn encode_str_hex(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![b'<'];
    for &b in bytes {
        out.push(hex_nibble(b >> 4));
        out.push(hex_nibble(b & 0xF));
    }
    out.push(b'>');
    out
}

fn hex_nibble(n: u8) -> u8 {
    b"0123456789ABCDEF"[n as usize]
}

pub(crate) fn push_number(out: &mut Vec<u8>, v: f32) {
    let v = if v.is_finite() { v } else { 0.0 };
    if v.fract() == 0.0 && v.abs() < 1e9 {
        let s = format!("{}", v as i64);
        out.extend_from_slice(s.as_bytes());
    } else {
        let s = format!("{:.4}", v);
        let s = s.trim_end_matches('0');
        let s = if s.ends_with('.') {
            format!("{}0", s)
        } else {
            s.to_string()
        };
        out.extend_from_slice(s.as_bytes());
    }
}

// ---------------------------------------------------------------------------
// Cross-operator text accumulation and matching
// ---------------------------------------------------------------------------

/// A single decoded character with its location in the content stream.
#[allow(dead_code)] // diagnostics read only `ch`; other fields aid debugging
pub(crate) struct CharEntry {
    pub ch: char,
    pub op_idx: usize,
    pub raw_bytes: Vec<u8>,
    pub font_name: Vec<u8>,
}

/// A text segment within a BT/ET block sharing the same font and size.
#[allow(dead_code)]
pub(crate) struct CharSegment {
    pub chars: Vec<CharEntry>,
    pub font_name: Vec<u8>,
    pub font_size: f32,
}

/// A replacement match that spans multiple BT/ET blocks (Chrome/Skia Type3 pattern:
/// one character per BT/Tj/ET).  The replacement condenses the matched blocks into
/// a single BT block using the setup from the first block.
struct CrossBtMatch {
    replacement_idx: usize,
    /// Op index of the `BT` that opens the first matched character's block.
    first_bt_op: usize,
    /// Op index of the `ET` that closes the last matched character's block.
    last_et_op: usize,
    /// Op index of the `Tj` (or TJ) inside the first block that contains the first char.
    anchor_tj_op: usize,
    /// Raw bytes of chars in the anchor Tj that appear before the match start.
    prefix_raw: Vec<u8>,
    /// Raw bytes of chars in the last Tj that appear after the match end.
    suffix_raw: Vec<u8>,
    font_name: Vec<u8>,
    font_size: f32,
    /// Sum of `advance_width(gid) / 1000` for all matched chars (for width compensation).
    orig_width: f32,
}

/// Find replacement matches that span multiple BT/ET blocks.
/// Only called when the intra-BT matchers failed, so these are strictly cross-BT.
fn find_cross_bt_matches(
    ops: &[Op],
    replacements: &[ResolvedReplacement],
    existing_fonts: &crate::extract::FontMap,
) -> Vec<CrossBtMatch> {
    if replacements.is_empty() {
        return Vec::new();
    }

    // Walk all ops, building a flat list of decoded chars with their BT-block origin.
    // We track: char, op_idx of the Tj, BT op index of the enclosing block.
    struct BtChar {
        ch: char,
        op_idx: usize,
        bt_op: usize,
        raw_bytes: Vec<u8>,
        font_name: Vec<u8>,
        font_size: f32,
    }

    let mut all_chars: Vec<BtChar> = Vec::new();
    let mut bt_to_et: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();

    let mut in_bt = false;
    let mut cur_bt_op = 0usize;
    let mut cur_font: Vec<u8> = Vec::new();
    let mut cur_size: f32 = 12.0;

    for (op_idx, op) in ops.iter().enumerate() {
        match op.keyword.as_slice() {
            b"BT" => {
                in_bt = true;
                cur_bt_op = op_idx;
                // Do NOT clear cur_font here: PDF text state (including font) persists
                // across BT/ET pairs, so a Tf before this BT is still in effect.
            }
            b"ET" => {
                if in_bt {
                    bt_to_et.insert(cur_bt_op, op_idx);
                }
                in_bt = false;
            }
            b"Tf" => {
                // No in_bt guard: Tf outside BT is legal and sets persistent text state.
                if let (Some(Operand::Name(name)), Some(Operand::Num(size))) =
                    (op.operands.first(), op.operands.get(1))
                {
                    cur_font = name.clone();
                    cur_size = *size;
                }
            }
            b"Tj" if in_bt => {
                if let Some(Operand::Str(str_bytes)) = op.operands.first() {
                    let Some(fi) = existing_fonts.get(&cur_font) else {
                        continue;
                    };
                    let bt = cur_bt_op;
                    let fs = cur_size;
                    let fn_ = cur_font.clone();
                    if fi.bytes_per_char == 2 {
                        if str_bytes.len().is_multiple_of(2) {
                            for chunk in str_bytes.chunks(2) {
                                let gid = u16::from_be_bytes([chunk[0], chunk[1]]);
                                if let Some(&ch) = fi.to_unicode.get(&gid) {
                                    all_chars.push(BtChar {
                                        ch,
                                        op_idx,
                                        bt_op: bt,
                                        raw_bytes: chunk.to_vec(),
                                        font_name: fn_.clone(),
                                        font_size: fs,
                                    });
                                }
                            }
                        }
                    } else {
                        for &b in str_bytes.iter() {
                            if let Some(&ch) = fi.to_unicode.get(&(b as u16)) {
                                all_chars.push(BtChar {
                                    ch,
                                    op_idx,
                                    bt_op: bt,
                                    raw_bytes: vec![b],
                                    font_name: fn_.clone(),
                                    font_size: fs,
                                });
                            }
                        }
                    }
                }
            }
            b"TJ" if in_bt => {
                if let Some(Operand::Array(arr)) = op.operands.first() {
                    let Some(fi) = existing_fonts.get(&cur_font) else {
                        continue;
                    };
                    let bt = cur_bt_op;
                    let fs = cur_size;
                    let fn_ = cur_font.clone();
                    for elem in arr {
                        if let ArrElem::Str(str_bytes) = elem {
                            if fi.bytes_per_char == 2 {
                                if str_bytes.len().is_multiple_of(2) {
                                    for chunk in str_bytes.chunks(2) {
                                        let gid = u16::from_be_bytes([chunk[0], chunk[1]]);
                                        if let Some(&ch) = fi.to_unicode.get(&gid) {
                                            all_chars.push(BtChar {
                                                ch,
                                                op_idx,
                                                bt_op: bt,
                                                raw_bytes: chunk.to_vec(),
                                                font_name: fn_.clone(),
                                                font_size: fs,
                                            });
                                        }
                                    }
                                }
                            } else {
                                for &b in str_bytes.iter() {
                                    if let Some(&ch) = fi.to_unicode.get(&(b as u16)) {
                                        all_chars.push(BtChar {
                                            ch,
                                            op_idx,
                                            bt_op: bt,
                                            raw_bytes: vec![b],
                                            font_name: fn_.clone(),
                                            font_size: fs,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if all_chars.is_empty() {
        return Vec::new();
    }

    let text_chars: Vec<char> = all_chars.iter().map(|c| c.ch).collect();
    let mut result: Vec<CrossBtMatch> = Vec::new();

    for (r_idx, r) in replacements.iter().enumerate() {
        let pattern_chars: Vec<char> = r.old_text.chars().collect();
        let plen = pattern_chars.len();
        if plen < 2 {
            continue; // single-char and empty: handled by intra-BT logic
        }

        let mut pos = 0usize;
        while pos + plen <= text_chars.len() {
            if text_chars[pos..pos + plen] == pattern_chars[..] {
                let first_bt = all_chars[pos].bt_op;
                let last_bt = all_chars[pos + plen - 1].bt_op;

                if first_bt != last_bt {
                    let last_et = match bt_to_et.get(&last_bt) {
                        Some(&et) => et,
                        None => {
                            pos += 1;
                            continue;
                        }
                    };

                    let anchor_tj = all_chars[pos].op_idx;
                    let last_tj = all_chars[pos + plen - 1].op_idx;

                    let prefix_raw: Vec<u8> = all_chars[..pos]
                        .iter()
                        .filter(|c| c.op_idx == anchor_tj && c.bt_op == first_bt)
                        .flat_map(|c| c.raw_bytes.iter().copied())
                        .collect();
                    let suffix_raw: Vec<u8> = all_chars[pos + plen..]
                        .iter()
                        .filter(|c| c.op_idx == last_tj && c.bt_op == last_bt)
                        .flat_map(|c| c.raw_bytes.iter().copied())
                        .collect();

                    let fi = existing_fonts.get(&all_chars[pos].font_name);
                    let orig_width: f32 = if let Some(fi) = fi {
                        all_chars[pos..pos + plen]
                            .iter()
                            .map(|c| {
                                let gid = if fi.bytes_per_char == 2 && c.raw_bytes.len() == 2 {
                                    u16::from_be_bytes([c.raw_bytes[0], c.raw_bytes[1]])
                                } else if !c.raw_bytes.is_empty() {
                                    c.raw_bytes[0] as u16
                                } else {
                                    0
                                };
                                fi.advance_width(gid) as f32 / 1000.0
                            })
                            .sum()
                    } else {
                        0.0
                    };

                    result.push(CrossBtMatch {
                        replacement_idx: r_idx,
                        first_bt_op: first_bt,
                        last_et_op: last_et,
                        anchor_tj_op: anchor_tj,
                        prefix_raw,
                        suffix_raw,
                        font_name: all_chars[pos].font_name.clone(),
                        font_size: all_chars[pos].font_size,
                        orig_width,
                    });
                }

                pos += plen;
            } else {
                pos += 1;
            }
        }
    }

    result
}

/// Append decoded characters from `str_bytes` (a Tj/TJ string operand) into `char_buf`.
fn push_chars_from_bytes(
    char_buf: &mut Vec<CharEntry>,
    str_bytes: &[u8],
    op_idx: usize,
    font_name: &[u8],
    existing_fonts: &crate::extract::FontMap,
) {
    let fi = match existing_fonts.get(font_name) {
        Some(fi) => fi,
        None => return,
    };
    if fi.bytes_per_char == 2 {
        if str_bytes.len().is_multiple_of(2) {
            for chunk in str_bytes.chunks(2) {
                let gid = u16::from_be_bytes([chunk[0], chunk[1]]);
                if let Some(&ch) = fi.to_unicode.get(&gid) {
                    char_buf.push(CharEntry {
                        ch,
                        op_idx,
                        raw_bytes: chunk.to_vec(),
                        font_name: font_name.to_vec(),
                    });
                }
            }
        }
    } else {
        for &b in str_bytes {
            if let Some(&ch) = fi.to_unicode.get(&(b as u16)) {
                char_buf.push(CharEntry {
                    ch,
                    op_idx,
                    raw_bytes: vec![b],
                    font_name: font_name.to_vec(),
                });
            }
        }
    }
}

/// Split the content stream into per-Tf character segments within each BT/ET block.
/// The buffer resets on each BT and on every Tf operator.
pub(crate) fn collect_char_segments(
    ops: &[Op],
    existing_fonts: &crate::extract::FontMap,
) -> Vec<CharSegment> {
    let mut segments: Vec<CharSegment> = Vec::new();
    let mut in_bt = false;
    let mut cur_font: Vec<u8> = Vec::new();
    let mut cur_size: f32 = 12.0;
    let mut cur_chars: Vec<CharEntry> = Vec::new();
    // Track the y-coordinate of the last Tm within a BT block.  If Tm moves
    // significantly in y (new visual line), we flush and start a fresh segment.
    let mut tm_y: Option<f32> = None;

    for (op_idx, op) in ops.iter().enumerate() {
        match op.keyword.as_slice() {
            b"BT" => {
                in_bt = true;
                cur_chars.clear();
                cur_font.clear();
                tm_y = None;
            }
            b"ET" => {
                if in_bt && !cur_chars.is_empty() {
                    segments.push(CharSegment {
                        chars: std::mem::take(&mut cur_chars),
                        font_name: cur_font.clone(),
                        font_size: cur_size,
                    });
                }
                in_bt = false;
            }
            b"Tf" if in_bt => {
                if let (Some(Operand::Name(name)), Some(Operand::Num(size))) =
                    (op.operands.first(), op.operands.get(1))
                {
                    if !cur_chars.is_empty() {
                        segments.push(CharSegment {
                            chars: std::mem::take(&mut cur_chars),
                            font_name: cur_font.clone(),
                            font_size: cur_size,
                        });
                    }
                    cur_font = name.clone();
                    cur_size = *size;
                }
            }
            b"Tm" if in_bt => {
                // Tm format: a b c d e f — f (6th operand) is the y translation.
                // Flush and start a new segment only when y changes significantly
                // (new visual line).  Horizontal Tm (same y) is a character-advance
                // and must NOT break the segment — Japanese PDF generators use it
                // to position every character individually on the same line.
                if let Some(Operand::Num(f)) = op.operands.get(5) {
                    let new_y = *f;
                    if let Some(prev_y) = tm_y
                        && (new_y - prev_y).abs() >= 1.0
                    {
                        if !cur_chars.is_empty() {
                            segments.push(CharSegment {
                                chars: std::mem::take(&mut cur_chars),
                                font_name: cur_font.clone(),
                                font_size: cur_size,
                            });
                        }
                        cur_font.clear();
                    }
                    tm_y = Some(new_y);
                }
            }
            b"Tj" if in_bt => {
                if let Some(Operand::Str(str_bytes)) = op.operands.first() {
                    push_chars_from_bytes(
                        &mut cur_chars,
                        str_bytes,
                        op_idx,
                        &cur_font,
                        existing_fonts,
                    );
                }
            }
            b"TJ" if in_bt => {
                if let Some(Operand::Array(arr)) = op.operands.first() {
                    for elem in arr {
                        if let ArrElem::Str(b) = elem {
                            push_chars_from_bytes(
                                &mut cur_chars,
                                b,
                                op_idx,
                                &cur_font,
                                existing_fonts,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
    segments
}

/// Collect chars across Tf boundaries within each BT/ET block.
/// Unlike `collect_char_segments`, this function does NOT reset on `Tf` —
/// it merges all chars in a visual line into one segment regardless of font switches.
/// Breaks on: ET, Tm (absolute position reset), vertical Td/TD (|ty| >= 0.01).
/// Segment `font_name` = last active font (used for restore after replacement).
/// Segment `font_size` = first Tf's size in the segment (used for replacement instruction).
fn collect_cross_tf_segments(
    ops: &[Op],
    existing_fonts: &crate::extract::FontMap,
) -> Vec<CharSegment> {
    let mut segments: Vec<CharSegment> = Vec::new();
    let mut in_bt = false;
    let mut cur_font: Vec<u8> = Vec::new();
    let mut cur_size: f32 = 12.0;
    let mut seg_first_size: f32 = 12.0;
    let mut cur_chars: Vec<CharEntry> = Vec::new();
    // Track the Tm y-coordinate so we can distinguish horizontal Tm (same line,
    // no flush) from vertical Tm (new line, flush).
    let mut seg_tm_y: Option<f32> = None;

    macro_rules! flush_seg {
        () => {
            if !cur_chars.is_empty() {
                segments.push(CharSegment {
                    chars: std::mem::take(&mut cur_chars),
                    font_name: cur_font.clone(),
                    font_size: seg_first_size,
                });
            }
        };
    }

    for (op_idx, op) in ops.iter().enumerate() {
        match op.keyword.as_slice() {
            b"BT" => {
                flush_seg!();
                in_bt = true;
                cur_chars.clear();
                cur_font.clear();
                seg_first_size = 12.0;
                seg_tm_y = None;
            }
            b"ET" => {
                flush_seg!();
                in_bt = false;
            }
            b"Tf" if in_bt => {
                if let (Some(Operand::Name(name)), Some(Operand::Num(size))) =
                    (op.operands.first(), op.operands.get(1))
                {
                    if cur_chars.is_empty() {
                        seg_first_size = *size;
                    }
                    cur_font = name.clone();
                    cur_size = *size;
                }
            }
            b"Tm" if in_bt => {
                // Flush only when y changes significantly (new visual line).
                // Horizontal Tm stays within the same segment so cross-Tf detection
                // can span per-character Tm-positioned text on the same line.
                if let Some(Operand::Num(f)) = op.operands.get(5) {
                    let new_y = *f;
                    let is_new_line = seg_tm_y.is_some_and(|prev_y| (new_y - prev_y).abs() >= 1.0);
                    if is_new_line {
                        flush_seg!();
                        cur_font.clear();
                        seg_first_size = 12.0;
                    }
                    seg_tm_y = Some(new_y);
                } else {
                    // Can't parse Tm operands — flush conservatively.
                    flush_seg!();
                    cur_font.clear();
                    seg_first_size = 12.0;
                }
            }
            b"Td" | b"TD" if in_bt => {
                let is_vertical = match (op.operands.first(), op.operands.get(1)) {
                    (Some(Operand::Num(_)), Some(Operand::Num(ty))) => ty.abs() >= 0.01,
                    _ => false,
                };
                if is_vertical {
                    flush_seg!();
                    seg_first_size = cur_size;
                }
            }
            b"Tj" if in_bt => {
                if let Some(Operand::Str(str_bytes)) = op.operands.first() {
                    push_chars_from_bytes(
                        &mut cur_chars,
                        str_bytes,
                        op_idx,
                        &cur_font,
                        existing_fonts,
                    );
                }
            }
            b"TJ" if in_bt => {
                if let Some(Operand::Array(arr)) = op.operands.first() {
                    for elem in arr {
                        if let ArrElem::Str(b) = elem {
                            push_chars_from_bytes(
                                &mut cur_chars,
                                b,
                                op_idx,
                                &cur_font,
                                existing_fonts,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
    segments
}

// ---------------------------------------------------------------------------
// Byte-offset-aware PDF operation parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) enum ArrElem {
    Str(Vec<u8>),
    Num(f32),
}

#[derive(Debug)]
pub(crate) enum Operand {
    Str(Vec<u8>),
    Num(f32),
    Name(Vec<u8>),
    Array(Vec<ArrElem>),
}

pub(crate) struct Op {
    pub start: usize,
    pub end: usize,
    pub keyword: Vec<u8>,
    pub operands: Vec<Operand>,
    /// Set when a quote text-showing operator is canonicalized to `Tj` for
    /// matching. The original operator is preserved unless its text is
    /// rewritten.
    quote_prefix: Option<QuotePrefix>,
}

#[derive(Clone, Copy, Debug)]
enum QuotePrefix {
    Single,
    Double {
        word_spacing: f32,
        char_spacing: f32,
    },
}

pub(crate) fn parse_ops(bytes: &[u8]) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut i = 0usize;
    let mut operands: Vec<Operand> = Vec::new();
    let mut op_start: Option<usize> = None;

    while i < bytes.len() {
        let b = bytes[i];

        if is_pdf_whitespace(b) {
            i += 1;
            continue;
        }
        if b == b'%' {
            while i < bytes.len() && bytes[i] != b'\r' && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        let token_start = i;
        if op_start.is_none() {
            op_start = Some(i);
        }

        match b {
            b'<' if i + 1 < bytes.len() && bytes[i + 1] == b'<' => {
                // Dictionary — skip to matching >>
                i += 2;
                let mut depth = 1i32;
                while i + 1 < bytes.len() {
                    if bytes[i] == b'<' && bytes[i + 1] == b'<' {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'>' && bytes[i + 1] == b'>' {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'<' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b'>' {
                    i += 1;
                }
                let hex = &bytes[start..i];
                if i < bytes.len() {
                    i += 1;
                }
                operands.push(Operand::Str(decode_hex_bytes(hex)));
            }
            b'/' => {
                i += 1;
                let start = i;
                while i < bytes.len() && !is_pdf_whitespace(bytes[i]) && !is_pdf_delimiter(bytes[i])
                {
                    i += 1;
                }
                operands.push(Operand::Name(bytes[start..i].to_vec()));
            }
            b'[' => {
                i += 1;
                let (arr, consumed) = parse_tj_array(&bytes[i..]);
                i += consumed;
                operands.push(Operand::Array(arr));
            }
            b']' => {
                i += 1;
            }
            b'(' => {
                let (s, end_i) = parse_literal_string(bytes, i + 1);
                i = end_i;
                operands.push(Operand::Str(s));
            }
            _ => {
                let start = i;
                while i < bytes.len() && !is_pdf_whitespace(bytes[i]) && !is_pdf_delimiter(bytes[i])
                {
                    i += 1;
                }
                let word = &bytes[start..i];
                if word.is_empty() {
                    i += 1;
                    continue;
                }
                if let Ok(s) = std::str::from_utf8(word)
                    && let Ok(n) = s.parse::<f32>()
                    && n.is_finite()
                {
                    operands.push(Operand::Num(n));
                } else {
                    ops.push(Op {
                        start: op_start.unwrap_or(token_start),
                        end: i,
                        keyword: word.to_vec(),
                        operands: std::mem::take(&mut operands),
                        quote_prefix: None,
                    });
                    op_start = None;
                }
            }
        }
    }

    canonicalize_quote_ops(ops)
}

/// Treat the quote text-showing operators as ordinary `Tj` operations for the
/// matching pipeline. Their implicit line move and spacing state are applied by
/// the extraction path; replacement preserves the original raw operator when a
/// match is not found and emits a regular `Tj` when it is rewritten.
fn canonicalize_quote_ops(mut ops: Vec<Op>) -> Vec<Op> {
    for op in &mut ops {
        if op.keyword == b"'" {
            op.quote_prefix = Some(QuotePrefix::Single);
            op.keyword = b"Tj".to_vec();
        } else if op.keyword == b"\""
            && let Some(string) = op.operands.iter().rev().find_map(|operand| match operand {
                Operand::Str(bytes) => Some(bytes.clone()),
                _ => None,
            })
        {
            let numbers: Vec<f32> = op
                .operands
                .iter()
                .filter_map(|operand| match operand {
                    Operand::Num(value) => Some(*value),
                    _ => None,
                })
                .collect();
            if numbers.len() >= 2 {
                op.quote_prefix = Some(QuotePrefix::Double {
                    word_spacing: numbers[0],
                    char_spacing: numbers[1],
                });
            }
            op.operands = vec![Operand::Str(string)];
            op.keyword = b"Tj".to_vec();
        }
    }
    ops
}

/// Emit the state changes implicit in `'` / `"` before a rewritten string.
/// The explicit form has the same persistent text state as the original
/// operator, while allowing the replacement itself to use the normal rewriter.
fn emit_quote_prefix(out: &mut Vec<u8>, prefix: Option<QuotePrefix>) {
    match prefix {
        Some(QuotePrefix::Single) => out.extend_from_slice(b"T*\n"),
        Some(QuotePrefix::Double {
            word_spacing,
            char_spacing,
        }) => {
            push_number(out, word_spacing);
            out.extend_from_slice(b" Tw\n");
            push_number(out, char_spacing);
            out.extend_from_slice(b" Tc\nT*\n");
        }
        None => {}
    }
}

fn parse_tj_array(bytes: &[u8]) -> (Vec<ArrElem>, usize) {
    let mut elems = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if is_pdf_whitespace(b) {
            i += 1;
            continue;
        }
        if b == b']' {
            i += 1;
            return (elems, i);
        }
        match b {
            b'<' if !(i + 1 < bytes.len() && bytes[i + 1] == b'<') => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b'>' {
                    i += 1;
                }
                let hex = &bytes[start..i];
                if i < bytes.len() {
                    i += 1;
                }
                elems.push(ArrElem::Str(decode_hex_bytes(hex)));
            }
            b'(' => {
                let (s, end_i) = parse_literal_string(bytes, i + 1);
                i = end_i;
                elems.push(ArrElem::Str(s));
            }
            _ => {
                let start = i;
                while i < bytes.len() && !is_pdf_whitespace(bytes[i]) && !is_pdf_delimiter(bytes[i])
                {
                    i += 1;
                }
                let word = &bytes[start..i];
                if word.is_empty() {
                    i += 1;
                    continue;
                }
                if let Ok(s) = std::str::from_utf8(word)
                    && let Ok(n) = s.parse::<f32>()
                {
                    elems.push(ArrElem::Num(n));
                }
                // Non-numeric token in TJ array: skip
            }
        }
    }

    (elems, i)
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Classify why `old_text` was not matched in any content stream of the page.
/// Used by harumi-ai for debug logging in the InPlace fallback branch.
pub(crate) fn diagnose_match_failure(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
    old_text: &str,
) -> &'static str {
    let existing_fonts = collect_fonts(doc, page_id);
    for bytes in page_content_streams(doc, page_id).iter() {
        let ops = parse_ops(bytes);
        // Merged view (cross-Tf): text found here means Req1 did not fire.
        for seg in collect_cross_tf_segments(&ops, &existing_fonts) {
            let text: String = seg.chars.iter().map(|e| e.ch).collect();
            if text.contains(old_text) {
                return "cross-Tf";
            }
        }
        // Same-font view: text found but blocked by vertical-Td or Tm.
        for seg in collect_char_segments(&ops, &existing_fonts) {
            let text: String = seg.chars.iter().map(|e| e.ch).collect();
            if text.contains(old_text) {
                return "vertical-Td-or-Tm";
            }
        }
        // Cross-BT view: Chrome/Skia Type3 fonts emit one character per BT/Tj/ET
        // block, so segments never hold more than one char. Concatenate all decoded
        // chars (tracking the active font across BT boundaries) and check for
        // the target string.
        {
            let mut cur_font: Vec<u8> = Vec::new();
            let mut cross_bt_chars: Vec<CharEntry> = Vec::new();
            for (op_idx, op) in ops.iter().enumerate() {
                match op.keyword.as_slice() {
                    b"Tf" => {
                        if let Some(Operand::Name(name)) = op.operands.first() {
                            cur_font = name.clone();
                        }
                    }
                    b"Tj" => {
                        if let Some(Operand::Str(b)) = op.operands.first() {
                            push_chars_from_bytes(
                                &mut cross_bt_chars,
                                b,
                                op_idx,
                                &cur_font,
                                &existing_fonts,
                            );
                        }
                    }
                    b"TJ" => {
                        if let Some(Operand::Array(arr)) = op.operands.first() {
                            for elem in arr {
                                if let ArrElem::Str(b) = elem {
                                    push_chars_from_bytes(
                                        &mut cross_bt_chars,
                                        b,
                                        op_idx,
                                        &cur_font,
                                        &existing_fonts,
                                    );
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            let cross_bt: String = cross_bt_chars.iter().map(|e| e.ch).collect();
            if cross_bt.contains(old_text) {
                return "type3-char-per-tj";
            }
        }
    }
    "text-not-in-stream"
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn make_font(gid_to_char: &[(u16, char)], bytes_per_char: u8) -> FontInfo {
        let to_unicode: BTreeMap<u16, char> = gid_to_char.iter().copied().collect();
        let to_unicode_text = to_unicode
            .iter()
            .map(|(&gid, &ch)| (gid, ch.to_string()))
            .collect();
        FontInfo {
            to_unicode,
            to_unicode_text,
            dw: 1000,
            w_runs: vec![],
            bytes_per_char,
            identity_fallback: false,
            base_font: String::new(),
            is_bold: false,
            is_italic: false,
            font_family: String::new(),
            vertical: false,
            vertical_default: -880,
            vertical_runs: vec![],
            vertical_origin: 880,
            ascent: crate::extract::DEFAULT_ASCENT,
            descent: crate::extract::DEFAULT_DESCENT,
            code_to_cid: None,
            predefined: None,
            embedded_cmap: None,
            missing_table: None,
            space_code: Default::default(),
            legacy_cids: None,
            unicode_cids: None,
            wide_to_unicode: BTreeMap::new(),
        }
    }

    fn scaled_replacement(
        font_scale: Option<f32>,
        font_size_override: Option<f32>,
        char_spacing_em: Option<f32>,
    ) -> ResolvedReplacement {
        ResolvedReplacement {
            old_text: "X".into(),
            new_text: "AA".into(),
            new_pdf_font_name: b"F9".to_vec(),
            char_to_gid: [('A', 0x0041u16)].into_iter().collect(),
            gid_to_advance: [(0x0041u16, 500u16)].into_iter().collect(),
            units_per_em: 1000,
            font_size_override,
            char_spacing: None,
            font_scale,
            char_spacing_em,
            fit: None,
        }
    }

    #[test]
    fn font_scale_is_relative_to_stream_tf() {
        // `/F1 1 Tf` inside `10 0 0 10 x y Tm`: a 0.8 scale must emit `0.8 Tf`,
        // not an absolute visual size that the matrix would multiply again.
        let r = scaled_replacement(Some(0.8), Some(8.0), None);
        assert!((r.display_size(1.0) - 0.8).abs() < 1e-6);
        let out = String::from_utf8(emit_replacement(&r, b"F1", 1.0, 0.0)).unwrap();
        assert!(out.contains("/F9 0.8 Tf"), "{out}");
        assert!(out.contains("/F1 1 Tf"), "{out}");
    }

    #[test]
    fn absolute_override_kept_without_scale() {
        let r = scaled_replacement(None, Some(8.0), None);
        assert!((r.display_size(10.0) - 8.0).abs() < 1e-6);
    }

    #[test]
    fn char_spacing_em_converts_to_text_space() {
        let r = scaled_replacement(Some(1.0), None, Some(-0.05));
        // Tf = 1 → Tc = -0.05 text-space units (= -0.5pt after a 10× Tm).
        assert!((r.tc(1.0) + 0.05).abs() < 1e-6);
        assert!((effective_new_width(&r, 1.0) - (1.0 - 0.1)).abs() < 1e-6);
    }

    #[test]
    fn push_number_integer() {
        let mut out = Vec::new();
        push_number(&mut out, 12.0);
        assert_eq!(out, b"12");
    }

    #[test]
    fn push_number_float() {
        let mut out = Vec::new();
        push_number(&mut out, 1.5);
        assert_eq!(std::str::from_utf8(&out).unwrap(), "1.5");
    }

    #[test]
    fn gids_hex_basic() {
        let r = ResolvedReplacement {
            old_text: "X".into(),
            new_text: "A".into(),
            new_pdf_font_name: b"F1".to_vec(),
            char_to_gid: [('A', 0x0041u16)].into_iter().collect(),
            gid_to_advance: [(0x0041u16, 500u16)].into_iter().collect(),
            units_per_em: 1000,
            font_size_override: None,
            char_spacing: None,
            font_scale: None,
            char_spacing_em: None,
            fit: None,
        };
        let hex = gids_hex(&r);
        assert_eq!(hex, b"<0041>");
    }

    #[test]
    fn rewrite_tj_no_match() {
        // Stream with a Tj that doesn't match any replacement → verbatim copy
        let stream = b"BT\n/F0 12 Tf\n<0041> Tj\nET\n";
        let fonts: crate::extract::FontMap = HashMap::new();
        let replacements: Vec<ResolvedReplacement> = vec![ResolvedReplacement {
            old_text: "B".into(),
            new_text: "X".into(),
            new_pdf_font_name: b"F1".to_vec(),
            char_to_gid: BTreeMap::new(),
            gid_to_advance: BTreeMap::new(),
            units_per_em: 1000,
            font_size_override: None,
            char_spacing: None,
            font_scale: None,
            char_spacing_em: None,
            fit: None,
        }];
        let (result, fonts_used) = rewrite_content_stream(stream, &replacements, &fonts);
        assert_eq!(result, stream);
        assert!(fonts_used.is_empty());
    }

    #[test]
    fn parse_ops_basic() {
        let stream = b"BT\n/F0 12 Tf\n<0041> Tj\nET\n";
        let ops = parse_ops(stream);
        let keywords: Vec<&[u8]> = ops.iter().map(|o| o.keyword.as_slice()).collect();
        assert!(keywords.contains(&b"BT".as_slice()));
        assert!(keywords.contains(&b"Tf".as_slice()));
        assert!(keywords.contains(&b"Tj".as_slice()));
        assert!(keywords.contains(&b"ET".as_slice()));
    }

    // ── per-char Td+Tj matching (⑤-b) ──────────────────────────────────────

    /// A PDF where each character has its own Tj with a horizontal Td between
    /// each pair — common in Japanese per-character PDFs.
    /// Verify that the cross-op matcher finds the match across Td operators.
    #[test]
    fn per_char_td_match_found() {
        // Simulate: (A) Tj  12 0 Td  (B) Tj  12 0 Td  (C) Tj
        // GIDs: A=0x0041, B=0x0042, C=0x0043  (2-byte CID encoding)
        let stream = b"BT\n/F0 12 Tf\n<0041> Tj\n12 0 Td\n<0042> Tj\n12 0 Td\n<0043> Tj\nET\n";
        let fi = make_font(&[(0x0041, 'A'), (0x0042, 'B'), (0x0043, 'C')], 2);
        let mut fonts: crate::extract::FontMap = HashMap::new();
        fonts.insert(b"F0".to_vec(), std::rc::Rc::new(fi));

        let ops = parse_ops(stream);
        let segs = collect_char_segments(&ops, &fonts);
        // All three characters should be in one segment.
        assert_eq!(segs.len(), 1);
        let text: String = segs[0].chars.iter().map(|e| e.ch).collect();
        assert_eq!(text, "ABC");

        // The cross-op matcher should find "ABC" spanning the Td operators.
        let r = TextReplacePreserveOp {
            old_text: "ABC".into(),
            new_text: "ABC".into(),
            fit: None,
        };
        let lines = engine::collect_lines(&ops, &fonts);
        let matches = engine::find_line_matches(&lines, &[r.old_text.as_str()]);
        assert_eq!(
            matches.len(),
            1,
            "expected 1 cross-op match across Td operators"
        );
        let m = &matches[0];
        // first_op and last_op should differ (it's a cross-op match).
        assert_ne!(m.first_op, m.last_op);
    }

    /// Vertical Td (ty ≠ 0) must NOT be allowed in cross-op matches.
    #[test]
    fn vertical_td_blocks_cross_op_match() {
        // (A) Tj  0 -14 Td  (B) Tj — vertical Td means new line, not part of same match.
        let stream = b"BT\n/F0 12 Tf\n<0041> Tj\n0 -14 Td\n<0042> Tj\nET\n";
        let fi = make_font(&[(0x0041, 'A'), (0x0042, 'B')], 2);
        let mut fonts: crate::extract::FontMap = HashMap::new();
        fonts.insert(b"F0".to_vec(), std::rc::Rc::new(fi));

        let ops = parse_ops(stream);
        let r = TextReplacePreserveOp {
            old_text: "AB".into(),
            new_text: "AB".into(),
            fit: None,
        };
        let lines = engine::collect_lines(&ops, &fonts);
        let matches = engine::find_line_matches(&lines, &[r.old_text.as_str()]);
        assert_eq!(
            matches.len(),
            0,
            "vertical Td should block cross-op matching"
        );
    }

    /// When a per-char stream is rewritten, the intermediate glyphs are removed
    /// but the positioning `Td` is kept *after* the replacement so that the
    /// line matrix (and thus everything that follows) is unchanged.
    #[test]
    fn per_char_td_rewrite_keeps_intermediate_td_after_replacement() {
        // CID stream: (日)Tj  7 0 Td  (本)Tj — replace "日本" → "AB"
        // GIDs: 日=0x65E5, 本=0x672C; A=0x0041, B=0x0042
        // Use a distinctive "7 0 Td" for the intermediate so we can tell it apart
        // from any width-compensation Td the rewriter might emit later.
        let stream = b"BT\n/F0 12 Tf\n<65E5> Tj\n7 0 Td\n<672C> Tj\nET\n";
        let fi_orig = make_font(&[(0x65E5, '日'), (0x672C, '本')], 2);
        let mut fonts: crate::extract::FontMap = HashMap::new();
        fonts.insert(b"F0".to_vec(), std::rc::Rc::new(fi_orig));

        let r = ResolvedReplacement {
            old_text: "日本".into(),
            new_text: "AB".into(),
            new_pdf_font_name: b"HR0".to_vec(),
            char_to_gid: [('A', 0x0041u16), ('B', 0x0042u16)].into_iter().collect(),
            gid_to_advance: [(0x0041u16, 500u16), (0x0042u16, 500u16)]
                .into_iter()
                .collect(),
            units_per_em: 1000,
            font_size_override: None,
            char_spacing: None,
            font_scale: None,
            char_spacing_em: None,
            fit: None,
        };

        let (out, _) = rewrite_content_stream(stream, &[r], &fonts);
        let out_str = String::from_utf8_lossy(&out);

        let td = out_str.find("7 0 Td").expect("Td kept");
        let new_text = out_str.find("<00410042> Tj").expect("replacement emitted");
        assert!(
            new_text < td,
            "replacement must precede the kept Td: {out_str}"
        );
        assert!(
            !out_str.contains("65E5") && !out_str.contains("672C"),
            "original glyphs removed: {out_str}"
        );
        // The replacement font should be used.
        assert!(
            out_str.contains("HR0"),
            "replacement font HR0 should appear: {out_str}"
        );
        // The replacement GIDs should appear.
        assert!(
            out_str.contains("0041") && out_str.contains("0042"),
            "replacement GIDs should appear: {out_str}"
        );
    }
}
