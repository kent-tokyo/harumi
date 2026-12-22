//! Text state machine over the content stream tokens.

use super::fonts::FontInfo;
use super::glyphs::{GlyphPlacement, decode_chars_to_fragment, shown_glyphs};
use super::matrix::{IDENTITY_CTM, apply_ctm, ctm_scale, multiply_ctm};
use super::tokenizer::{Token, expand_quote_operators, tokenize};
use super::types::{TextChar, TextFragment};
use std::collections::HashMap;

/// Graphics and text state carried across multiple content streams on the same page.
///
/// Per the PDF spec, the graphics state (colour, render mode, CTM, etc.) persists
/// across streams when a page `/Contents` is an array of streams.  Text state also
/// persists: some generators (PScript5.dll/Distiller) split a single BT…ET block
/// across stream boundaries, so `in_bt`, the current font, and text position must
/// survive stream transitions too.
pub(super) struct ParseCarryState {
    pub(super) cur_color: [f32; 3],
    pub(super) cur_opacity: f32,
    pub(super) cur_render_mode: u8,
    /// CTM at the most recent `Do` invocation (used as fallback by XObject extraction).
    pub(super) ctm: [f32; 6],
    /// Per-Do CTM map: each entry is `(xobj_name, ctm_at_do_time)` in stream order.
    /// `extract_text_from_xobjects` uses this so every XObject gets the CTM that was
    /// active at the specific `Do` that invoked it, not the last one in the stream.
    pub(super) do_ctm_map: Vec<(Vec<u8>, [f32; 6])>,
    /// CTM stack shared across multiple content streams on the same page.
    /// Per the PDF spec, multiple streams in a Contents array share the same graphics
    /// state — so q/Q depth and cm transformations must persist across stream calls.
    pub(super) ctm_stack: Vec<[f32; 6]>,
    /// Non-stroking opacity stack paired with `q`/`Q` graphics-state saves.
    pub(super) opacity_stack: Vec<f32>,
    /// Whether we are inside an open BT…ET block that was not closed before the
    /// stream ended.  Distiller/PScript5 PDFs occasionally split one logical BT block
    /// across several stream objects; carrying this flag lets following streams treat
    /// bare Tj/TJ operators as valid rather than silently dropping them.
    pub(super) in_bt: bool,
    /// Current font name (set by `Tf`), carried so bare Tj in subsequent streams can
    /// still resolve a font when `in_bt` was inherited from a previous stream.
    pub(super) font_name: Vec<u8>,
    /// Raw font size from the last `Tf` operator.
    pub(super) tf_font_size: f32,
    /// Effective font size after Tm y-scale.
    pub(super) font_size: f32,
    /// Y-axis scale from the last `Tm` matrix.
    pub(super) tm_y_scale: f32,
    /// Linear part of the most recent text matrix: `[a, b, c, d]`.
    pub(super) tm_matrix: [f32; 4],
    /// Current text X position.
    pub(super) text_x: f32,
    /// Current text Y position.
    pub(super) text_y: f32,
    /// X coordinate from the most recent `Tm` operator (column anchor).
    /// Updated only on `Tm`, never on `Td`/`TD` or after glyph advances.
    /// Carried across stream boundaries alongside `text_x/y`.
    pub(super) tm_origin_x: f32,
    /// Y coordinate from the most recent `Tm` operator.
    pub(super) tm_origin_y: f32,
    /// `true` once a `Tm` operator has been seen in the current BT block.
    /// Reset to `false` on `BT`.  When `false`, `tm_origin_x/y` are not exposed
    /// in `TextFragment::tm_origin_x` (both remain `None`).
    pub(super) tm_origin_set: bool,
    /// X-scale from the most recent `Tm` matrix: √(a² + b²).
    /// Reset to 1.0 on `BT`.  Used to scale glyph widths.
    pub(super) tm_x_scale: f32,
    /// Text line matrix (T_lm) x translation.  Updated by `Tm` and by `Td` per PDF spec.
    /// On `Td`, T_m is reset to T_lm_new; accumulated glyph advances are cleared.
    pub(super) tm_lm_x: f32,
    /// Text line matrix (T_lm) y translation.  Paired with `tm_lm_x`.
    pub(super) tm_lm_y: f32,
    /// Current text leading (set by `TL` and as side-effect of `TD`).
    /// Used by `T*` (≡ `0 -TL Td`).  Persists across BT/ET and content streams.
    pub(super) text_leading: f32,
    /// Character spacing added after each glyph (set by `Tc`, default 0).
    pub(super) char_spacing: f32,
    /// Word spacing added after each space glyph (set by `Tw`, default 0).
    pub(super) word_spacing: f32,
    /// Horizontal text scaling as a multiplier (set by `Tz`, default 1.0).
    pub(super) horizontal_scale: f32,
    /// Text rise in text space points (set by `Ts`, default 0).
    pub(super) text_rise: f32,
    /// Per-glyph output, collected only by `extract_text_chars`.
    pub(super) chars: Option<Vec<TextChar>>,
}

impl Default for ParseCarryState {
    fn default() -> Self {
        Self {
            cur_color: [0.0, 0.0, 0.0],
            cur_opacity: 1.0,
            cur_render_mode: 0,
            ctm: IDENTITY_CTM,
            do_ctm_map: Vec::new(),
            ctm_stack: vec![IDENTITY_CTM],
            opacity_stack: vec![1.0],
            in_bt: false,
            font_name: Vec::new(),
            tf_font_size: 12.0,
            font_size: 12.0,
            tm_y_scale: 1.0,
            tm_matrix: [1.0, 0.0, 0.0, 1.0],
            text_x: 0.0,
            text_y: 0.0,
            tm_origin_x: 0.0,
            tm_origin_y: 0.0,
            tm_origin_set: false,
            tm_x_scale: 1.0,
            tm_lm_x: 0.0,
            tm_lm_y: 0.0,
            text_leading: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            horizontal_scale: 1.0,
            text_rise: 0.0,
            chars: None,
        }
    }
}

pub(super) fn parse_content_stream(
    bytes: &[u8],
    fonts: &HashMap<Vec<u8>, FontInfo>,
    extgstates: &HashMap<Vec<u8>, f32>,
    state: &mut ParseCarryState,
    out: &mut Vec<TextFragment>,
    stream_idx: Option<usize>,
    xobj_id: Option<(u32, u16)>,
) {
    let tokens = expand_quote_operators(tokenize(bytes));
    let mut stack: Vec<(Token, usize)> = Vec::new();
    // Read text state from carry so that BT blocks split across stream boundaries
    // (a Distiller/PScript5 pattern) are handled correctly.
    let mut in_bt = state.in_bt;
    let mut font_name = state.font_name.clone();
    let mut tf_font_size = state.tf_font_size;
    let mut font_size = state.font_size;
    let mut tm_y_scale = state.tm_y_scale;
    let mut tm_matrix = state.tm_matrix;
    let mut tm_x_scale = state.tm_x_scale;
    let mut tm_lm_x = state.tm_lm_x;
    let mut tm_lm_y = state.tm_lm_y;
    let mut x = state.text_x;
    let mut y = state.text_y;
    let mut tm_origin_set = state.tm_origin_set;
    let mut text_leading = state.text_leading;
    let mut char_spacing = state.char_spacing;
    let mut word_spacing = state.word_spacing;
    let mut horizontal_scale = state.horizontal_scale;
    let mut text_rise = state.text_rise;
    // CTM stack lives in state.ctm_stack so it persists across multiple content
    // streams on the same page (PDF spec: Contents array streams share graphics state).

    for (token, tok_pos) in tokens {
        match token {
            Token::Keyword(kw) => match kw.as_slice() {
                b"BT" => {
                    in_bt = true;
                    x = 0.0;
                    y = 0.0;
                    tm_origin_set = false;
                    tm_x_scale = 1.0;
                    tm_y_scale = 1.0;
                    tm_matrix = [1.0, 0.0, 0.0, 1.0];
                    tm_lm_x = 0.0;
                    tm_lm_y = 0.0;
                    stack.clear();
                }
                b"ET" => {
                    in_bt = false;
                    stack.clear();
                }
                b"TL" => {
                    if let Some((Token::Number(tl), _)) = stack.pop() {
                        text_leading = tl;
                    }
                    stack.clear();
                }
                b"Tc" => {
                    if let Some((Token::Number(v), _)) = stack.pop() {
                        char_spacing = v;
                    }
                    stack.clear();
                }
                b"Tw" => {
                    if let Some((Token::Number(v), _)) = stack.pop() {
                        word_spacing = v;
                    }
                    stack.clear();
                }
                b"Tz" => {
                    if let Some((Token::Number(v), _)) = stack.pop()
                        && v.is_finite()
                        && v > 0.0
                    {
                        horizontal_scale = v / 100.0;
                    }
                    stack.clear();
                }
                b"Ts" => {
                    if let Some((Token::Number(v), _)) = stack.pop()
                        && v.is_finite()
                    {
                        text_rise = v;
                    }
                    stack.clear();
                }
                b"Tf" if in_bt => {
                    let top = stack.pop();
                    let second = stack.pop();
                    if let (Some((Token::Number(size), _)), Some((Token::Name(name), _))) =
                        (top, second)
                    {
                        font_name = name;
                        tf_font_size = size;
                        // Per PDF spec, the text rendering matrix combines Tf size with
                        // the current Tm y-scale.  A Tf operator does not reset the Tm
                        // matrix, so the effective font size must stay tf × tm_y_scale.
                        font_size = size * tm_y_scale;
                    }
                    stack.clear();
                }
                b"Td" | b"TD" if in_bt => {
                    let top = stack.pop();
                    let second = stack.pop();
                    if let (Some((Token::Number(ty), _)), Some((Token::Number(tx), _))) =
                        (top, second)
                    {
                        // Translate along the text line matrix's axes and reset Tm to Tlm.
                        let [a, b, c, d] = tm_matrix;
                        tm_lm_x += tx * a + ty * c;
                        tm_lm_y += tx * b + ty * d;
                        x = tm_lm_x;
                        y = tm_lm_y;
                        // TD also sets the text leading: TL = -ty (PDF spec §9.4.1).
                        if kw.as_slice() == b"TD" {
                            text_leading = -ty;
                        }
                    }
                    stack.clear();
                }
                b"T*" if in_bt => {
                    // T* ≡ `0 -TL Td` (PDF spec §9.4.1).
                    tm_lm_x -= text_leading * tm_matrix[2];
                    tm_lm_y -= text_leading * tm_matrix[3];
                    x = tm_lm_x;
                    y = tm_lm_y;
                    stack.clear();
                }
                b"Tm" if in_bt => {
                    // Tm: a b c d e f Tm (stack top = f)
                    let pop_f = stack.pop(); // f = y translation
                    let pop_e = stack.pop(); // e = x translation
                    let pop_d = stack.pop(); // d = y-axis component of scale/rotation
                    let pop_c = stack.pop(); // c = y-axis component of skew/rotation
                    let pop_b = stack.pop(); // b = x-axis vertical component
                    let pop_a = stack.pop(); // a = x-axis horizontal component
                    if let (Some((Token::Number(fy), _)), Some((Token::Number(ex), _))) =
                        (pop_f, pop_e)
                    {
                        x = ex;
                        y = fy;
                        // Record the Tm-set position as the BT-block column anchor.
                        // tm_origin_x is NOT updated by Td; it stays at the Tm value.
                        state.tm_origin_x = ex;
                        state.tm_origin_y = fy;
                        tm_origin_set = true;
                        // Also reset T_lm to the Tm translation (Td will update from here).
                        tm_lm_x = ex;
                        tm_lm_y = fy;
                    }
                    if let (
                        Some((Token::Number(av), _)),
                        Some((Token::Number(bv), _)),
                        Some((Token::Number(cv), _)),
                        Some((Token::Number(dv), _)),
                    ) = (
                        pop_a.as_ref(),
                        pop_b.as_ref(),
                        pop_c.as_ref(),
                        pop_d.as_ref(),
                    ) {
                        tm_matrix = [*av, *bv, *cv, *dv];
                    }
                    // Compute effective font size from the Tm y-scale:
                    // y_scale = sqrt(c² + d²) handles both scaling and rotation.
                    if let (Some((Token::Number(dv), _)), Some((Token::Number(cv), _))) =
                        (pop_d, pop_c)
                    {
                        let y_scale = (cv * cv + dv * dv).sqrt();
                        if y_scale > 0.0 {
                            font_size = tf_font_size * y_scale;
                            tm_y_scale = y_scale;
                        }
                    }
                    // Compute x-scale from the Tm a/b components: sqrt(a² + b²).
                    if let (Some((Token::Number(av), _)), Some((Token::Number(bv), _))) =
                        (pop_a, pop_b)
                    {
                        let x_scale = (av * av + bv * bv).sqrt();
                        if x_scale > 0.0 {
                            tm_x_scale = x_scale;
                            state.tm_x_scale = x_scale;
                        }
                    }
                    stack.clear();
                }
                b"Tr" => {
                    if let Some((Token::Number(mode), _)) = stack.pop() {
                        state.cur_render_mode = mode as u8;
                    }
                    stack.clear();
                }
                b"rg" => {
                    let b_val = stack.pop();
                    let g_val = stack.pop();
                    let r_val = stack.pop();
                    if let (
                        Some((Token::Number(bv), _)),
                        Some((Token::Number(gv), _)),
                        Some((Token::Number(rv), _)),
                    ) = (b_val, g_val, r_val)
                    {
                        state.cur_color = [rv, gv, bv];
                    }
                    stack.clear();
                }
                b"g" => {
                    if let Some((Token::Number(gray), _)) = stack.pop() {
                        state.cur_color = [gray, gray, gray];
                    }
                    stack.clear();
                }
                b"q" => {
                    state
                        .ctm_stack
                        .push(*state.ctm_stack.last().unwrap_or(&IDENTITY_CTM));
                    state.opacity_stack.push(state.cur_opacity);
                    stack.clear();
                }
                b"Q" => {
                    if state.ctm_stack.len() > 1 {
                        state.ctm_stack.pop();
                    }
                    if let Some(opacity) = state.opacity_stack.pop() {
                        state.cur_opacity = opacity;
                    }
                    stack.clear();
                }
                b"gs" => {
                    if let Some((Token::Name(name), _)) = stack.pop()
                        && let Some(opacity) = extgstates.get(&name)
                    {
                        state.cur_opacity = *opacity;
                    }
                    stack.clear();
                }
                b"Do" => {
                    let ctm = *state.ctm_stack.last().unwrap_or(&IDENTITY_CTM);
                    state.ctm = ctm;
                    // Record the XObject name (top of stack) paired with the CTM active
                    // at this invocation so extract_text_from_xobjects() can apply the
                    // correct per-Do CTM rather than the last one in the stream.
                    if let Some((Token::Name(name), _)) = stack.last() {
                        state.do_ctm_map.push((name.clone(), ctm));
                    }
                    stack.clear();
                }
                b"cm" => {
                    // Stack layout (bottom→top): a b c d e f  then  cm
                    let fv = stack.pop();
                    let ev = stack.pop();
                    let dv = stack.pop();
                    let cv = stack.pop();
                    let bv = stack.pop();
                    let av = stack.pop();
                    if let (
                        Some((Token::Number(f), _)),
                        Some((Token::Number(e), _)),
                        Some((Token::Number(d), _)),
                        Some((Token::Number(c), _)),
                        Some((Token::Number(b), _)),
                        Some((Token::Number(a), _)),
                    ) = (fv, ev, dv, cv, bv, av)
                    {
                        let mat = [a, b, c, d, e, f];
                        let top = state.ctm_stack.last_mut().unwrap();
                        *top = multiply_ctm(*top, mat);
                    }
                    stack.clear();
                }
                b"Tj" if in_bt => {
                    let op_start = Some(tok_pos);
                    let op_end = Some(tok_pos + 2); // "Tj" is 2 bytes
                    let bytes_opt = match stack.pop() {
                        Some((Token::HexStr(b), _)) => Some(b),
                        Some((Token::LitStr(b), _)) => Some(b),
                        _ => None,
                    };
                    if let Some(char_bytes) = bytes_opt {
                        let ctm = *state.ctm_stack.last().unwrap_or(&IDENTITY_CTM);
                        let (px, py) = apply_ctm(ctm, x, y + text_rise);
                        let scale = ctm_scale(ctm);
                        let (tm_ox, tm_oy) = if tm_origin_set {
                            let (ox, oy) = apply_ctm(ctm, state.tm_origin_x, state.tm_origin_y);
                            (Some(ox), Some(oy))
                        } else {
                            (None, None)
                        };
                        let tm_xs = if tm_origin_set {
                            Some(tm_x_scale)
                        } else {
                            None
                        };
                        let (tm_lm_ox, tm_lm_oy) = if tm_origin_set {
                            let (lx, ly) = apply_ctm(ctm, tm_lm_x, tm_lm_y);
                            (Some(lx), Some(ly))
                        } else {
                            (None, None)
                        };
                        // x_font_size uses the Tm x-scale for width; font_size (y-scale)
                        // is kept for height.  For uniform Tm they are equal.
                        let x_font_size = tf_font_size * tm_x_scale * horizontal_scale * scale;
                        let placement = GlyphPlacement {
                            ctm,
                            tm_matrix,
                            tf_font_size,
                            horizontal_scale,
                            char_spacing,
                            word_spacing,
                            invisible: state.cur_render_mode == 3,
                        };
                        if let Some(frag) = decode_chars_to_fragment(
                            &char_bytes,
                            &font_name,
                            font_size * scale,
                            x_font_size,
                            px,
                            py,
                            ctm,
                            tm_matrix,
                            horizontal_scale,
                            fonts,
                            state.cur_color,
                            state.cur_opacity,
                            state.cur_render_mode,
                            tf_font_size,
                            tm_y_scale,
                            stream_idx,
                            op_start,
                            op_end,
                            xobj_id,
                            tm_ox,
                            tm_oy,
                            tm_xs,
                            tm_lm_ox,
                            tm_lm_oy,
                        ) {
                            let fi = fonts.get(font_name.as_slice());
                            let exact_advance =
                                fi.is_some_and(|f| placement.requires_glyph_advance(f));
                            let glyphs = fi
                                .filter(|_| exact_advance || state.chars.is_some())
                                .map(|f| shown_glyphs(&char_bytes, f));
                            if let (Some(chars), Some(f), Some(g)) =
                                (state.chars.as_mut(), fi, glyphs.as_ref())
                            {
                                placement.emit(chars, out.len(), g, (x, y + text_rise), f);
                            }
                            if exact_advance && let (Some(f), Some(g)) = (fi, glyphs.as_ref()) {
                                let (dx, dy) = placement.user_advance(g, f.vertical);
                                x += dx;
                                y += dy;
                                out.push(frag);
                                stack.clear();
                                continue;
                            }
                            // frag.width is page-space (x-axis); reverse CTM scale to get
                            // local-space advance for the x cursor.
                            let local_advance = if scale > 0.0 {
                                frag.width / scale
                            } else {
                                frag.width
                            };
                            // Apply Tc/Tw spacing (in unscaled text space → user space via tm_x_scale).
                            let n_chars = frag.text.chars().count() as f32;
                            let n_spaces = frag.text.chars().filter(|&c| c == ' ').count() as f32;
                            x += local_advance
                                + char_spacing * tm_x_scale * horizontal_scale * n_chars
                                + word_spacing * tm_x_scale * horizontal_scale * n_spaces;
                            out.push(frag);
                        } else {
                            if let Some(f) = fonts.get(font_name.as_slice()) {
                                let (dx, dy) = placement
                                    .user_advance(&shown_glyphs(&char_bytes, f), f.vertical);
                                x += dx;
                                y += dy;
                            }
                        }
                    }
                    stack.clear();
                }
                b"TJ" if in_bt => {
                    let op_start = Some(tok_pos);
                    let op_end = Some(tok_pos + 2); // "TJ" is 2 bytes
                    if let Some((Token::Array(items), _)) = stack.pop() {
                        let ctm = *state.ctm_stack.last().unwrap_or(&IDENTITY_CTM);
                        let scale = ctm_scale(ctm);
                        let (tm_ox, tm_oy) = if tm_origin_set {
                            let (ox, oy) = apply_ctm(ctm, state.tm_origin_x, state.tm_origin_y);
                            (Some(ox), Some(oy))
                        } else {
                            (None, None)
                        };
                        let tm_xs = if tm_origin_set {
                            Some(tm_x_scale)
                        } else {
                            None
                        };
                        let (tm_lm_ox, tm_lm_oy) = if tm_origin_set {
                            let (lx, ly) = apply_ctm(ctm, tm_lm_x, tm_lm_y);
                            (Some(lx), Some(ly))
                        } else {
                            (None, None)
                        };
                        let x_font_size = tf_font_size * tm_x_scale * horizontal_scale * scale;
                        let mut cur_x = x; // local-space cursor
                        let mut cur_y = y;
                        let fi = fonts.get(font_name.as_slice());
                        let vertical = fi.is_some_and(|f| f.vertical);
                        let placement = GlyphPlacement {
                            ctm,
                            tm_matrix,
                            tf_font_size,
                            horizontal_scale,
                            char_spacing,
                            word_spacing,
                            invisible: state.cur_render_mode == 3,
                        };
                        let exact_advance = fi.is_some_and(|f| placement.requires_glyph_advance(f));
                        for item in items {
                            match item {
                                Token::HexStr(ref b) | Token::LitStr(ref b) => {
                                    let (px, py) = apply_ctm(ctm, cur_x, cur_y + text_rise);
                                    if let Some(frag) = decode_chars_to_fragment(
                                        b,
                                        &font_name,
                                        font_size * scale,
                                        x_font_size,
                                        px,
                                        py,
                                        ctm,
                                        tm_matrix,
                                        horizontal_scale,
                                        fonts,
                                        state.cur_color,
                                        state.cur_opacity,
                                        state.cur_render_mode,
                                        tf_font_size,
                                        tm_y_scale,
                                        stream_idx,
                                        op_start,
                                        op_end,
                                        xobj_id,
                                        tm_ox,
                                        tm_oy,
                                        tm_xs,
                                        tm_lm_ox,
                                        tm_lm_oy,
                                    ) {
                                        let glyphs = fi
                                            .filter(|_| exact_advance || state.chars.is_some())
                                            .map(|f| shown_glyphs(b, f));
                                        if let (Some(chars), Some(f), Some(g)) =
                                            (state.chars.as_mut(), fi, glyphs.as_ref())
                                        {
                                            placement.emit(
                                                chars,
                                                out.len(),
                                                g,
                                                (cur_x, cur_y + text_rise),
                                                f,
                                            );
                                        }
                                        if exact_advance && let Some(g) = glyphs.as_ref() {
                                            let (dx, dy) = placement.user_advance(g, vertical);
                                            cur_x += dx;
                                            cur_y += dy;
                                            out.push(frag);
                                            continue;
                                        }
                                        let local_advance = if scale > 0.0 {
                                            frag.width / scale
                                        } else {
                                            frag.width
                                        };
                                        let n_chars = frag.text.chars().count() as f32;
                                        let n_spaces =
                                            frag.text.chars().filter(|&c| c == ' ').count() as f32;
                                        cur_x += local_advance
                                            + char_spacing
                                                * tm_x_scale
                                                * horizontal_scale
                                                * n_chars
                                            + word_spacing
                                                * tm_x_scale
                                                * horizontal_scale
                                                * n_spaces;
                                        out.push(frag);
                                    } else if let Some(f) = fi {
                                        let (dx, dy) =
                                            placement.user_advance(&shown_glyphs(b, f), vertical);
                                        cur_x += dx;
                                        cur_y += dy;
                                    }
                                }
                                Token::Number(kern) => {
                                    let shift = -kern / 1000.0 * tf_font_size;
                                    let (dx, dy) = if vertical {
                                        placement.user_offset(0.0, shift)
                                    } else {
                                        placement.user_offset(shift * horizontal_scale, 0.0)
                                    };
                                    cur_x += dx;
                                    cur_y += dy;
                                }
                                _ => {}
                            }
                        }
                        x = cur_x;
                        y = cur_y;
                    }
                    stack.clear();
                }
                _ => {
                    stack.clear();
                }
            },
            other => {
                stack.push((other, tok_pos));
            }
        }
    }

    // Write text state back so the next stream on this page inherits it.
    state.in_bt = in_bt;
    state.font_name = font_name;
    state.tf_font_size = tf_font_size;
    state.font_size = font_size;
    state.tm_y_scale = tm_y_scale;
    state.tm_matrix = tm_matrix;
    state.tm_x_scale = tm_x_scale;
    state.tm_lm_x = tm_lm_x;
    state.tm_lm_y = tm_lm_y;
    state.text_x = x;
    state.text_y = y;
    state.tm_origin_set = tm_origin_set;
    state.text_leading = text_leading;
    state.char_spacing = char_spacing;
    state.word_spacing = word_spacing;
    state.horizontal_scale = horizontal_scale;
    state.text_rise = text_rise;
}
