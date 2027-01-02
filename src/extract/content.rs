//! Text state machine over the content stream tokens.

use super::fonts::{FontCache, FontInfo, FontMap};
use super::glyphs::{GlyphPlacement, ShowContext, decode_chars_to_fragment, shown_glyphs};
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
    /// Fonts read so far for this page.
    pub(super) font_cache: FontCache,
    pub(super) cur_color: [f32; 3],
    pub(super) cur_opacity: f32,
    pub(super) cur_render_mode: u8,
    /// CTM at the most recent `Do` invocation (used as fallback by XObject extraction).
    pub(super) ctm: [f32; 6],
    /// Per-Do CTM map: each entry is `(xobj_name, ctm_at_do_time)` in stream order.
    /// `extract_text_from_xobjects` uses this so every XObject gets the CTM that was
    /// active at the specific `Do` that invoked it, not the last one in the stream.
    pub(super) do_ctm_map: Vec<(Vec<u8>, [f32; 6])>,
    /// Form XObject invocations followed so far on this page.
    pub(super) forms_followed: usize,
    /// CTM stack shared across multiple content streams on the same page.
    /// Per the PDF spec, multiple streams in a Contents array share the same graphics
    /// state — so q/Q depth and cm transformations must persist across stream calls.
    pub(super) ctm_stack: Vec<[f32; 6]>,
    /// The other graphics state parameters saved by `q`, paired with `ctm_stack`.
    pub(super) saved_states: Vec<SavedState>,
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
            forms_followed: 0,
            ctm_stack: vec![IDENTITY_CTM],
            saved_states: Vec::new(),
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
            font_cache: FontCache::new(),
        }
    }
}

/// What `q` saves and `Q` restores besides the CTM: the colour, the opacity and
/// the text state (PDF spec §8.4.1).
pub(super) struct SavedState {
    color: [f32; 3],
    opacity: f32,
    render_mode: u8,
    font_name: Vec<u8>,
    tf_font_size: f32,
    text_leading: f32,
    char_spacing: f32,
    word_spacing: f32,
    horizontal_scale: f32,
    text_rise: f32,
}

/// Where the operators being parsed come from, recorded on each fragment.
#[derive(Clone, Copy)]
pub(super) struct StreamSource {
    pub(super) stream: Option<usize>,
    pub(super) xobject: Option<(u32, u16)>,
}

pub(super) type Operands<'a> = Vec<Token<'a>>;

fn pop_number(operands: &mut Operands) -> Option<f32> {
    match operands.pop() {
        Some(Token::Number(v)) => Some(v),
        _ => None,
    }
}

fn pop_name(operands: &mut Operands) -> Option<Vec<u8>> {
    match operands.pop() {
        Some(Token::Name(name)) => Some(name),
        _ => None,
    }
}

/// The last `N` operands in written order, if all of them are numbers.
fn pop_numbers<const N: usize>(operands: &mut Operands) -> Option<[f32; N]> {
    let mut values = [None; N];
    for value in values.iter_mut().rev() {
        *value = pop_number(operands);
    }
    let mut numbers = [0.0; N];
    for (number, value) in numbers.iter_mut().zip(values) {
        *number = value?;
    }
    Some(numbers)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_content_stream<'a>(
    bytes: &'a [u8],
    // Operands an earlier stream of the same page left for this one: streams of
    // a `/Contents` array may be split between any two tokens.
    operands: &mut Operands<'a>,
    fonts: &FontMap,
    extgstates: &HashMap<Vec<u8>, f32>,
    state: &mut ParseCarryState,
    out: &mut Vec<TextFragment>,
    stream_idx: Option<usize>,
    xobj_id: Option<(u32, u16)>,
) {
    let source = StreamSource {
        stream: stream_idx,
        xobject: xobj_id,
    };
    let mut carried = !operands.is_empty();
    for (token, position) in expand_quote_operators(tokenize(bytes)) {
        let Token::Keyword(keyword) = token else {
            operands.push(token);
            continue;
        };
        // Text whose string lies in an earlier stream cannot be edited in place.
        let source = if std::mem::take(&mut carried) {
            StreamSource {
                stream: None,
                xobject: None,
            }
        } else {
            source
        };
        match keyword {
            b"Tj" if state.in_bt => {
                if let Some(item @ (Token::HexStr(_) | Token::LitStr(_))) = operands.pop() {
                    state.show_text(&[item], position, source, fonts, out);
                }
            }
            b"TJ" if state.in_bt => {
                if let Some(Token::Array(items)) = operands.pop() {
                    state.show_text(&items, position, source, fonts, out);
                }
            }
            operator => {
                if !state.apply_text_operator(operator, operands) {
                    state.apply_graphics_operator(operator, operands, extgstates);
                }
            }
        }
        // Every operator consumes its operands, handled or not.
        operands.clear();
    }
}

impl ParseCarryState {
    /// Handles the text object, text state and text positioning operators.
    /// Returns `false` for any other operator.
    fn apply_text_operator(&mut self, operator: &[u8], operands: &mut Operands) -> bool {
        match operator {
            b"BT" => self.begin_text(),
            b"ET" => self.in_bt = false,
            b"TL" => self.text_leading = pop_number(operands).unwrap_or(self.text_leading),
            b"Tc" => self.char_spacing = pop_number(operands).unwrap_or(self.char_spacing),
            b"Tw" => self.word_spacing = pop_number(operands).unwrap_or(self.word_spacing),
            b"Tz" => {
                if let Some(v) = pop_number(operands)
                    && v.is_finite()
                    && v > 0.0
                {
                    self.horizontal_scale = v / 100.0;
                }
            }
            b"Ts" => {
                if let Some(v) = pop_number(operands)
                    && v.is_finite()
                {
                    self.text_rise = v;
                }
            }
            // Text state operators are valid outside BT…ET (PDF spec §9.3).
            b"Tf" => {
                let size = pop_number(operands);
                if let (Some(size), Some(name)) = (size, pop_name(operands)) {
                    self.font_name = name;
                    self.tf_font_size = size;
                    // Per PDF spec, the text rendering matrix combines Tf size with
                    // the current Tm y-scale.  A Tf operator does not reset the Tm
                    // matrix, so the effective font size must stay tf × tm_y_scale.
                    self.font_size = size * self.tm_y_scale;
                }
            }
            b"Td" | b"TD" if self.in_bt => {
                if let Some([tx, ty]) = pop_numbers(operands) {
                    self.move_line(tx, ty);
                    // TD also sets the text leading: TL = -ty (PDF spec §9.4.1).
                    if operator == b"TD" {
                        self.text_leading = -ty;
                    }
                }
            }
            b"T*" if self.in_bt => {
                // T* ≡ `0 -TL Td` (PDF spec §9.4.1).
                self.tm_lm_x -= self.text_leading * self.tm_matrix[2];
                self.tm_lm_y -= self.text_leading * self.tm_matrix[3];
                self.text_x = self.tm_lm_x;
                self.text_y = self.tm_lm_y;
            }
            b"Tm" if self.in_bt => self.set_text_matrix(operands),
            _ => return false,
        }
        true
    }

    /// Handles the colour, render mode and graphics state operators.
    fn apply_graphics_operator(
        &mut self,
        operator: &[u8],
        operands: &mut Operands,
        extgstates: &HashMap<Vec<u8>, f32>,
    ) {
        match operator {
            b"Tr" => {
                if let Some(mode) = pop_number(operands) {
                    self.cur_render_mode = mode as u8;
                }
            }
            b"rg" => {
                if let Some(color) = pop_numbers(operands) {
                    self.cur_color = color;
                }
            }
            b"g" => {
                if let Some(gray) = pop_number(operands) {
                    self.cur_color = [gray; 3];
                }
            }
            b"q" => {
                self.ctm_stack.push(self.current_ctm());
                self.saved_states.push(self.save());
            }
            b"Q" => {
                if self.ctm_stack.len() > 1 {
                    self.ctm_stack.pop();
                }
                if let Some(saved) = self.saved_states.pop() {
                    self.restore(saved);
                }
            }
            b"gs" => {
                if let Some(name) = pop_name(operands)
                    && let Some(opacity) = extgstates.get(&name)
                {
                    self.cur_opacity = *opacity;
                }
            }
            b"Do" => {
                let ctm = self.current_ctm();
                self.ctm = ctm;
                // Record the XObject name (top of stack) paired with the CTM active
                // at this invocation so extract_text_from_xobjects() can apply the
                // correct per-Do CTM rather than the last one in the stream.
                if let Some(Token::Name(name)) = operands.last() {
                    self.do_ctm_map.push((name.clone(), ctm));
                }
            }
            b"cm" => {
                if let Some(matrix) = pop_numbers(operands) {
                    let top = self.ctm_stack.last_mut().unwrap();
                    *top = multiply_ctm(*top, matrix);
                }
            }
            _ => {}
        }
    }

    fn save(&self) -> SavedState {
        SavedState {
            color: self.cur_color,
            opacity: self.cur_opacity,
            render_mode: self.cur_render_mode,
            font_name: self.font_name.clone(),
            tf_font_size: self.tf_font_size,
            text_leading: self.text_leading,
            char_spacing: self.char_spacing,
            word_spacing: self.word_spacing,
            horizontal_scale: self.horizontal_scale,
            text_rise: self.text_rise,
        }
    }

    fn restore(&mut self, saved: SavedState) {
        self.cur_color = saved.color;
        self.cur_opacity = saved.opacity;
        self.cur_render_mode = saved.render_mode;
        self.font_name = saved.font_name;
        self.tf_font_size = saved.tf_font_size;
        // The text matrix is not part of the graphics state.
        self.font_size = saved.tf_font_size * self.tm_y_scale;
        self.text_leading = saved.text_leading;
        self.char_spacing = saved.char_spacing;
        self.word_spacing = saved.word_spacing;
        self.horizontal_scale = saved.horizontal_scale;
        self.text_rise = saved.text_rise;
    }

    fn current_ctm(&self) -> [f32; 6] {
        *self.ctm_stack.last().unwrap_or(&IDENTITY_CTM)
    }

    fn begin_text(&mut self) {
        self.in_bt = true;
        self.text_x = 0.0;
        self.text_y = 0.0;
        self.tm_origin_set = false;
        self.tm_x_scale = 1.0;
        self.tm_y_scale = 1.0;
        self.font_size = self.tf_font_size;
        self.tm_matrix = [1.0, 0.0, 0.0, 1.0];
        self.tm_lm_x = 0.0;
        self.tm_lm_y = 0.0;
    }

    /// `Td`: translate along the text line matrix's axes and reset Tm to Tlm.
    fn move_line(&mut self, tx: f32, ty: f32) {
        let [a, b, c, d] = self.tm_matrix;
        self.tm_lm_x += tx * a + ty * c;
        self.tm_lm_y += tx * b + ty * d;
        self.text_x = self.tm_lm_x;
        self.text_y = self.tm_lm_y;
    }

    /// `a b c d e f Tm`. Each operand pair takes effect if both are numbers.
    fn set_text_matrix(&mut self, operands: &mut Operands) {
        let mut popped = [None; 6];
        for value in popped.iter_mut().rev() {
            *value = pop_number(operands);
        }
        let [a, b, c, d, e, f] = popped;
        if let (Some(e), Some(f)) = (e, f) {
            self.text_x = e;
            self.text_y = f;
            // Record the Tm-set position as the BT-block column anchor.
            // tm_origin_x is NOT updated by Td; it stays at the Tm value.
            self.tm_origin_x = e;
            self.tm_origin_y = f;
            self.tm_origin_set = true;
            // Also reset T_lm to the Tm translation (Td will update from here).
            self.tm_lm_x = e;
            self.tm_lm_y = f;
        }
        if let (Some(a), Some(b), Some(c), Some(d)) = (a, b, c, d) {
            self.tm_matrix = [a, b, c, d];
        }
        // Compute effective font size from the Tm y-scale:
        // y_scale = sqrt(c² + d²) handles both scaling and rotation.
        if let (Some(c), Some(d)) = (c, d) {
            let y_scale = (c * c + d * d).sqrt();
            if y_scale > 0.0 {
                self.font_size = self.tf_font_size * y_scale;
                self.tm_y_scale = y_scale;
            }
        }
        // Compute x-scale from the Tm a/b components: sqrt(a² + b²).
        if let (Some(a), Some(b)) = (a, b) {
            let x_scale = (a * a + b * b).sqrt();
            if x_scale > 0.0 {
                self.tm_x_scale = x_scale;
            }
        }
    }

    /// Text state shared by every string of one `Tj`/`TJ` operator.
    fn show_context(&self, position: usize, source: StreamSource) -> ShowContext {
        let ctm = self.current_ctm();
        let scale = ctm_scale(ctm);
        let anchored = |x, y| self.tm_origin_set.then(|| apply_ctm(ctm, x, y));
        ShowContext {
            placement: GlyphPlacement {
                ctm,
                tm_matrix: self.tm_matrix,
                tf_font_size: self.tf_font_size,
                horizontal_scale: self.horizontal_scale,
                char_spacing: self.char_spacing,
                word_spacing: self.word_spacing,
                invisible: self.cur_render_mode == 3,
            },
            scale,
            font_size: self.font_size * scale,
            // x_font_size uses the Tm x-scale for width; font_size (y-scale)
            // is kept for height.  For uniform Tm they are equal.
            x_font_size: self.tf_font_size * self.tm_x_scale * self.horizontal_scale * scale,
            color: self.cur_color,
            opacity: self.cur_opacity,
            render_mode: self.cur_render_mode,
            tm_y_scale: self.tm_y_scale,
            source,
            // `Tj` and `TJ` are both 2 bytes.
            op_range: (position, position + 2),
            tm_origin: anchored(self.tm_origin_x, self.tm_origin_y),
            tm_x_scale: self.tm_origin_set.then_some(self.tm_x_scale),
            tm_line_origin: anchored(self.tm_lm_x, self.tm_lm_y),
        }
    }

    /// Shows the strings and kerning numbers of a `Tj`/`TJ` operand, moving the
    /// text cursor past them.
    fn show_text(
        &mut self,
        items: &[Token],
        position: usize,
        source: StreamSource,
        fonts: &FontMap,
        out: &mut Vec<TextFragment>,
    ) {
        let context = self.show_context(position, source);
        let font = fonts.get(self.font_name.as_slice()).map(|f| &**f);
        let vertical = font.is_some_and(|f| f.vertical);
        let exact_advance = font.is_some_and(|f| context.placement.requires_glyph_advance(f));
        for item in items {
            let (dx, dy) = match item {
                Token::HexStr(bytes) | Token::LitStr(bytes) => {
                    self.show_string(bytes, &context, font, exact_advance, out)
                }
                Token::Number(kern) => {
                    let shift = -kern / 1000.0 * context.placement.tf_font_size;
                    if vertical {
                        context.placement.user_offset(0.0, shift)
                    } else {
                        let shift = shift * context.placement.horizontal_scale;
                        context.placement.user_offset(shift, 0.0)
                    }
                }
                _ => continue,
            };
            self.text_x += dx;
            self.text_y += dy;
        }
    }

    /// Emits the fragment for one string and returns the cursor advance.
    fn show_string(
        &mut self,
        bytes: &[u8],
        context: &ShowContext,
        font: Option<&FontInfo>,
        exact_advance: bool,
        out: &mut Vec<TextFragment>,
    ) -> (f32, f32) {
        let placement = &context.placement;
        let origin = (self.text_x, self.text_y + self.text_rise);
        let (x, y) = apply_ctm(placement.ctm, origin.0, origin.1);
        let Some(font) = font else {
            return (0.0, 0.0);
        };
        let Some(mut fragment) =
            decode_chars_to_fragment(bytes, &self.font_name, font, (x, y), context)
        else {
            return placement.user_advance(&shown_glyphs(bytes, font), font.vertical);
        };
        let mut glyphs = (exact_advance || self.chars.is_some()).then(|| shown_glyphs(bytes, font));
        if let (Some(chars), Some(glyphs)) = (self.chars.as_mut(), glyphs.as_mut()) {
            placement.emit(chars, out.len(), glyphs, origin, font);
        }
        let advance = match glyphs {
            Some(glyphs) if exact_advance => placement.user_advance(&glyphs, font.vertical),
            _ => {
                // fragment.width is page-space (x-axis); reverse CTM scale to get
                // local-space advance for the x cursor.
                let local = if context.scale > 0.0 {
                    fragment.width / context.scale
                } else {
                    fragment.width
                };
                // Apply Tc/Tw spacing (in unscaled text space → user space via tm_x_scale).
                let n_chars = fragment.text.chars().count() as f32;
                let n_spaces = fragment.text.chars().filter(|&c| c == ' ').count() as f32;
                let advance = local
                    + self.char_spacing * self.tm_x_scale * self.horizontal_scale * n_chars
                    + self.word_spacing * self.tm_x_scale * self.horizontal_scale * n_spaces;
                // The text reaches as far as the cursor moved, spacing included:
                // without it, justified lines seem to have gaps inside words.
                // The spacing after the last glyph is not part of the text.
                let trailing = self.char_spacing * self.tm_x_scale * self.horizontal_scale;
                fragment.width = (advance - trailing)
                    * if context.scale > 0.0 {
                        context.scale
                    } else {
                        1.0
                    };
                (advance, 0.0)
            }
        };
        out.push(fragment);
        advance
    }
}
