//! Line-based text matching and position-exact replacement emission.
//!
//! The rewriter models the PDF text state the same way a viewer does:
//!
//! * `Td`/`TD`/`Tm`/`T*` move the *line matrix* (`Tlm`); text-showing operators
//!   only advance the *text matrix* (`Tm`).  A `Td` emitted after a `Tj` is
//!   therefore relative to the start of the line, not to the current position,
//!   so width compensation must never be expressed with `Td`.  Instead the
//!   rewriter uses a TJ kerning number, which moves the current position.
//! * `Tc`, `Tw`, `Tz` and the font are part of the graphics state and persist
//!   across `BT`/`ET`; `q`/`Q` save and restore them.
//!
//! Matching works on *lines*: the decoded characters of consecutive text
//! operators inside one `BT` block that share a baseline.  A match may start or
//! end anywhere inside a `Tj` or a `TJ` array (including between kerned array
//! elements) and may span several operators and font switches.  Operators
//! between the first and last matched glyph that are not text-showing (`Td`,
//! `Tm`, `Tf`, `Tc`, colour, marked content, ...) are kept, so the state after
//! the replacement is identical to the original.

use std::collections::{HashMap, HashSet};

use super::{
    ArrElem, FontInfo, Op, Operand, ResolvedReplacement, TextReplacePreserveOp, WrapParams,
    emit_quote_prefix, encode_str_hex, gids_hex, push_number,
};
use crate::font::face::Face;

// ---------------------------------------------------------------------------
// Text state
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct TextState {
    pub font: Vec<u8>,
    pub size: f32,
    /// Character spacing (`Tc`), unscaled text space units.
    pub tc: f32,
    /// Word spacing (`Tw`), unscaled text space units.
    pub tw: f32,
    /// Horizontal scaling (`Tz`) as a fraction (1.0 = 100 %).
    pub th: f32,
    /// Leading (`TL`), unscaled text space units.
    pub tl: f32,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            font: Vec::new(),
            size: 12.0,
            tc: 0.0,
            tw: 0.0,
            th: 1.0,
            tl: 0.0,
        }
    }
}

/// Simulates the effect of the *original* content stream on the text state and
/// on the horizontal offset from the start of the current line (`x`).
#[derive(Default)]
pub(crate) struct Tracker {
    pub st: TextState,
    stack: Vec<TextState>,
    /// Horizontal displacement of `Tm` from `Tlm`, in unscaled text space
    /// (i.e. already multiplied by `Th`).
    pub x: f32,
}

fn num(op: &Op, i: usize) -> Option<f32> {
    match op.operands.get(i) {
        Some(Operand::Num(n)) => Some(*n),
        _ => None,
    }
}

impl Tracker {
    /// Apply a non-text-showing operator.  Returns `true` when the operator
    /// resets the text position to the (new) line start.
    pub fn apply(&mut self, op: &Op) -> bool {
        match op.keyword.as_slice() {
            b"q" => {
                self.stack.push(self.st.clone());
                false
            }
            b"Q" => {
                if let Some(s) = self.stack.pop() {
                    self.st = s;
                }
                false
            }
            b"BT" => {
                self.x = 0.0;
                true
            }
            b"Tf" => {
                if let (Some(Operand::Name(name)), Some(Operand::Num(size))) =
                    (op.operands.first(), op.operands.get(1))
                {
                    self.st.font = name.clone();
                    self.st.size = *size;
                }
                false
            }
            b"Tc" => {
                if let Some(v) = num(op, 0) {
                    self.st.tc = v;
                }
                false
            }
            b"Tw" => {
                if let Some(v) = num(op, 0) {
                    self.st.tw = v;
                }
                false
            }
            b"Tz" => {
                if let Some(v) = num(op, 0) {
                    self.st.th = v / 100.0;
                }
                false
            }
            b"TL" => {
                if let Some(v) = num(op, 0) {
                    self.st.tl = v;
                }
                false
            }
            b"TD" => {
                if let Some(ty) = num(op, 1) {
                    self.st.tl = -ty;
                }
                self.x = 0.0;
                true
            }
            b"Td" | b"Tm" | b"T*" => {
                self.x = 0.0;
                true
            }
            _ => false,
        }
    }

    /// Apply the implicit state changes of a canonicalised `'` / `"` operator.
    pub fn apply_quote(&mut self, op: &Op) {
        match op.quote_prefix {
            Some(super::QuotePrefix::Single) => self.x = 0.0,
            Some(super::QuotePrefix::Double {
                word_spacing,
                char_spacing,
            }) => {
                self.st.tw = word_spacing;
                self.st.tc = char_spacing;
                self.x = 0.0;
            }
            None => {}
        }
    }

    /// Displacement of one item under the current state.
    pub fn advance(&self, it: &Item) -> f32 {
        match it {
            Item::Code { w0, space, .. } => {
                let tw = if *space { self.st.tw } else { 0.0 };
                (w0 / 1000.0 * self.st.size + self.st.tc + tw) * self.st.th
            }
            Item::Kern(n) => -n / 1000.0 * self.st.size * self.st.th,
        }
    }
}

// ---------------------------------------------------------------------------
// Items: the codes and kerning numbers of one text-showing operator
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) enum Item {
    Code {
        bytes: Vec<u8>,
        idx: usize,
        /// Glyph advance in 1/1000 em.
        w0: f32,
        /// Single-byte code 32 (word spacing applies).
        space: bool,
    },
    Kern(f32),
}

fn is_text_op(op: &Op) -> bool {
    matches!(op.keyword.as_slice(), b"Tj" | b"TJ")
}

pub(crate) fn op_items(op: &Op, fi: Option<&FontInfo>) -> Vec<Item> {
    let bpc = fi.map(|f| f.bytes_per_char.max(1) as usize).unwrap_or(1);
    let mut items = Vec::new();
    let mut idx = 0usize;
    let mixed = fi.and_then(FontInfo::mixed_cmap);
    let mut push_str = |items: &mut Vec<Item>, s: &[u8]| {
        if let Some(m) = mixed {
            for code in m.split(s) {
                let w0 = fi.map(|f| f.advance_width(code) as f32).unwrap_or(0.0);
                items.push(Item::Code {
                    bytes: crate::cjk_cid::MixedCMap::code_bytes(code),
                    idx,
                    w0,
                    space: code == 32,
                });
                idx += 1;
            }
            return;
        }
        for chunk in s.chunks(bpc) {
            if chunk.len() != bpc {
                break;
            }
            let code = if bpc == 2 {
                u16::from_be_bytes([chunk[0], chunk[1]])
            } else {
                chunk[0] as u16
            };
            let w0 = fi.map(|f| f.advance_width(code) as f32).unwrap_or(0.0);
            items.push(Item::Code {
                bytes: chunk.to_vec(),
                idx,
                w0,
                space: bpc == 1 && code == 32,
            });
            idx += 1;
        }
    };
    match (op.keyword.as_slice(), op.operands.first()) {
        (b"Tj", Some(Operand::Str(s))) => push_str(&mut items, s),
        (b"TJ", Some(Operand::Array(arr))) => {
            for e in arr {
                match e {
                    ArrElem::Str(s) => push_str(&mut items, s),
                    ArrElem::Num(n) => items.push(Item::Kern(*n)),
                }
            }
        }
        _ => {}
    }
    items
}

fn decode_code(fi: &FontInfo, code: u16) -> Option<String> {
    let raw = decode_code_raw(fi, code)?;
    let mut out = String::with_capacity(raw.len());
    crate::extract::push_expanding_ligatures(&mut out, &raw);
    Some(out)
}

fn decode_code_raw(fi: &FontInfo, code: u16) -> Option<String> {
    if let Some(s) = fi.to_unicode_text.get(&code)
        && !s.is_empty()
    {
        return Some(s.clone());
    }
    if let Some(&ch) = fi.to_unicode.get(&code) {
        return Some(ch.to_string());
    }
    None
}

// ---------------------------------------------------------------------------
// Lines and matches
// ---------------------------------------------------------------------------

pub(crate) struct LineChar {
    pub ch: char,
    pub op_idx: usize,
    pub code_idx: usize,
    /// First / last char decoded from its code (ligatures decode to several).
    pub code_first: bool,
    pub code_last: bool,
    pub font: Vec<u8>,
}

/// Split the stream into visual lines of decoded characters.
///
/// A line ends at `BT`/`ET`, `T*`, quote operators, vertical `Td`/`TD` and
/// `Tm` operators that change the baseline.
pub(crate) fn collect_lines(ops: &[Op], fonts: &crate::extract::FontMap) -> Vec<Vec<LineChar>> {
    let mut lines: Vec<Vec<LineChar>> = Vec::new();
    let mut cur: Vec<LineChar> = Vec::new();
    let mut tr = Tracker::default();
    let mut in_bt = false;
    let mut tm_y: Option<f32> = None;

    let flush = |cur: &mut Vec<LineChar>, lines: &mut Vec<Vec<LineChar>>| {
        if !cur.is_empty() {
            lines.push(std::mem::take(cur));
        }
    };

    for (op_idx, op) in ops.iter().enumerate() {
        match op.keyword.as_slice() {
            b"BT" => {
                flush(&mut cur, &mut lines);
                in_bt = true;
                tm_y = None;
            }
            b"ET" => {
                flush(&mut cur, &mut lines);
                in_bt = false;
            }
            b"T*" => flush(&mut cur, &mut lines),
            b"Td" | b"TD" => {
                if num(op, 1).is_none_or(|ty| ty.abs() >= 0.01) {
                    flush(&mut cur, &mut lines);
                }
            }
            b"Tm" => match num(op, 5) {
                Some(f) => {
                    if tm_y.is_some_and(|y| (f - y).abs() >= 1.0) {
                        flush(&mut cur, &mut lines);
                    }
                    tm_y = Some(f);
                }
                None => flush(&mut cur, &mut lines),
            },
            _ => {}
        }
        tr.apply(op);
        if !in_bt || !is_text_op(op) {
            continue;
        }
        if op.quote_prefix.is_some() {
            flush(&mut cur, &mut lines);
        }
        let Some(fi) = fonts.get(&tr.st.font) else {
            continue;
        };
        for it in op_items(op, Some(fi)) {
            let Item::Code { bytes, idx, .. } = it else {
                continue;
            };
            let code = if bytes.len() == 2 {
                u16::from_be_bytes([bytes[0], bytes[1]])
            } else {
                bytes[0] as u16
            };
            let Some(text) = decode_code(fi, code) else {
                continue;
            };
            let n = text.chars().count();
            for (i, ch) in text.chars().enumerate() {
                cur.push(LineChar {
                    ch,
                    op_idx,
                    code_idx: idx,
                    code_first: i == 0,
                    code_last: i + 1 == n,
                    font: tr.st.font.clone(),
                });
            }
        }
    }
    flush(&mut cur, &mut lines);
    lines
}

#[derive(Clone, Debug)]
pub(crate) struct LineMatch {
    pub r_idx: usize,
    pub first_op: usize,
    pub start_code: usize,
    pub last_op: usize,
    /// Code index of the last matched code in `last_op` (inclusive).
    pub end_code: usize,
    /// Font of the first matched character.
    pub font: Vec<u8>,
}

/// Find non-overlapping matches of `old_texts` in `lines`.  At the same start
/// position the earlier pattern wins.
pub(crate) fn find_line_matches(lines: &[Vec<LineChar>], old_texts: &[&str]) -> Vec<LineMatch> {
    let patterns: Vec<Vec<char>> = old_texts.iter().map(|t| t.chars().collect()).collect();
    let mut out = Vec::new();
    for line in lines {
        let chars: Vec<char> = line.iter().map(|c| c.ch).collect();
        let mut pos = 0usize;
        while pos < chars.len() {
            let mut found = None;
            if line[pos].code_first {
                for (r_idx, p) in patterns.iter().enumerate() {
                    let plen = p.len();
                    if plen == 0 || pos + plen > chars.len() {
                        continue;
                    }
                    if chars[pos..pos + plen] == p[..] && line[pos + plen - 1].code_last {
                        found = Some((r_idx, plen));
                        break;
                    }
                }
            }
            match found {
                Some((r_idx, plen)) => {
                    let a = &line[pos];
                    let b = &line[pos + plen - 1];
                    out.push(LineMatch {
                        r_idx,
                        first_op: a.op_idx,
                        start_code: a.code_idx,
                        last_op: b.op_idx,
                        end_code: b.code_idx,
                        font: a.font.clone(),
                    });
                    pos += plen;
                }
                None => pos += 1,
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Replacement modes
// ---------------------------------------------------------------------------

pub(crate) enum Mode<'a> {
    /// Switch to a newly embedded font for the replacement text.
    NewFont(&'a [ResolvedReplacement]),
    /// Re-encode the replacement in the font already active at the match.
    Preserve {
        reps: &'a [TextReplacePreserveOp],
        wrap: Option<&'a HashMap<String, WrapParams>>,
    },
}

impl Mode<'_> {
    fn old_texts(&self) -> Vec<&str> {
        match self {
            Mode::NewFont(r) => r.iter().map(|r| r.old_text.as_str()).collect(),
            Mode::Preserve { reps, .. } => reps.iter().map(|r| r.old_text.as_str()).collect(),
        }
    }
}

/// Width information passed to the replacement emitter.
#[derive(Clone, Copy)]
struct Fit {
    /// Original advance for the legacy automatic `Tz` fit of multi-operator
    /// matches (only when no explicit sizing is requested).
    auto_tz: Option<f32>,
    /// Visual width of the original text (for `FitParams`).
    span: f32,
}

struct Active {
    m_idx: usize,
    /// Tracker `x` just before the first matched code.
    x_start: f32,
    /// Advance of the emitted replacement, measured from `x_start`.
    new_adv: f32,
    /// A positioning operator was passed through after the replacement, or
    /// the replacement itself re-established the line start (wrapping).
    from_line_start: bool,
    vertical: bool,
}

/// Geometry of the original text covered by one match.
#[derive(Clone, Copy, Default)]
struct Measure {
    /// Advance since the last positioning operator inside the match (or since
    /// the match start when there is none).
    adv: f32,
    /// A positioning operator lies inside the match.
    has_pos: bool,
    /// Visual width from the first glyph's origin to the end of the last
    /// glyph.  Horizontal `Td`/`TD` gaps are included; when a `Tm` occurs
    /// inside the match the plain glyph advance sum is used instead.
    span: f32,
}

fn measure(ops: &[Op], matches: &[LineMatch], fonts: &crate::extract::FontMap) -> Vec<Measure> {
    let mut res = vec![Measure::default(); matches.len()];
    let starts: HashMap<(usize, usize), usize> = matches
        .iter()
        .enumerate()
        .map(|(i, m)| ((m.first_op, m.start_code), i))
        .collect();
    let mut tr = Tracker::default();
    // (match index, position relative to match start, line start relative to
    // match start, glyph sum, saw Tm)
    let mut active: Option<(usize, f32, f32, f32, bool)> = None;
    for (op_idx, op) in ops.iter().enumerate() {
        if !is_text_op(op) {
            let tx = num(op, 0).unwrap_or(0.0);
            if tr.apply(op)
                && let Some((i, pos, tlm, _, saw_tm)) = active.as_mut()
            {
                res[*i].has_pos = true;
                res[*i].adv = 0.0;
                match op.keyword.as_slice() {
                    b"Td" | b"TD" => {
                        *tlm += tx;
                        *pos = *tlm;
                    }
                    _ => *saw_tm = true,
                }
            }
            continue;
        }
        tr.apply_quote(op);
        for it in op_items(op, fonts.get(&tr.st.font).map(|f| &**f)) {
            if let Item::Code { idx, .. } = &it
                && active.is_none()
                && let Some(&i) = starts.get(&(op_idx, *idx))
            {
                active = Some((i, 0.0, -tr.x, 0.0, false));
            }
            let adv = tr.advance(&it);
            tr.x += adv;
            if let Some((i, pos, _, sum, saw_tm)) = active.as_mut() {
                res[*i].adv += adv;
                *pos += adv;
                *sum += adv;
                let m = &matches[*i];
                if let Item::Code { idx, .. } = &it
                    && op_idx == m.last_op
                    && *idx == m.end_code
                {
                    res[*i].span = if *saw_tm { *sum } else { *pos };
                    active = None;
                }
            }
        }
    }
    res
}

fn touched_ops(matches: &[LineMatch]) -> HashSet<usize> {
    let mut s = HashSet::new();
    for m in matches {
        for i in m.first_op..=m.last_op {
            s.insert(i);
        }
    }
    s
}

fn flush_items(out: &mut Vec<u8>, pend: &mut Vec<Item>) {
    if pend.is_empty() {
        return;
    }
    // Group consecutive codes into one string; keep kerning numbers.
    let mut tokens: Vec<Vec<u8>> = Vec::new();
    let mut hex: Vec<u8> = Vec::new();
    for it in pend.iter() {
        match it {
            Item::Code { bytes, .. } => hex.extend_from_slice(bytes),
            Item::Kern(n) => {
                if !hex.is_empty() {
                    tokens.push(encode_str_hex(&hex));
                    hex.clear();
                }
                let mut t = Vec::new();
                push_number(&mut t, *n);
                tokens.push(t);
            }
        }
    }
    if !hex.is_empty() {
        tokens.push(encode_str_hex(&hex));
    }
    if pend.iter().all(|i| matches!(i, Item::Code { .. })) {
        out.extend_from_slice(&tokens[0]);
        out.extend_from_slice(b" Tj\n");
    } else {
        out.push(b'[');
        out.extend_from_slice(&tokens.join(&b' '));
        out.extend_from_slice(b"] TJ\n");
    }
    pend.clear();
}

/// Kerning number that moves the current position by `dx` (unscaled text
/// space) under the state `st`.
fn kern_for(dx: f32, st: &TextState) -> Option<f32> {
    let denom = st.size * st.th;
    if denom.abs() < 1e-6 || !dx.is_finite() {
        return None;
    }
    let k = (-dx / denom * 1000.0).clamp(-1.0e7, 1.0e7);
    (k.abs() > 0.01).then_some(k)
}

/// Rewrite one content stream.  Returns the new bytes and the set of new
/// font resource names that were referenced (NewFont mode only).
pub(crate) fn rewrite(
    bytes: &[u8],
    ops: &[Op],
    mode: &Mode<'_>,
    fonts: &crate::extract::FontMap,
) -> crate::Result<(Vec<u8>, HashSet<Vec<u8>>)> {
    let lines = collect_lines(ops, fonts);
    let old_texts = mode.old_texts();
    let matches = find_line_matches(&lines, &old_texts);
    let mut fonts_used = HashSet::new();
    if matches.is_empty() {
        return Ok((bytes.to_vec(), fonts_used));
    }

    // Validate glyph coverage up-front in preserve mode.
    let mut char_maps: HashMap<Vec<u8>, HashMap<char, u16>> = HashMap::new();
    if let Mode::Preserve { reps, .. } = mode {
        for m in &matches {
            let Some(fi) = fonts.get(&m.font) else {
                continue;
            };
            let map = char_maps
                .entry(m.font.clone())
                .or_insert_with(|| fi.to_unicode.iter().map(|(&g, &c)| (c, g)).collect());
            for ch in reps[m.r_idx].new_text.chars() {
                let ok = map
                    .get(&ch)
                    .is_some_and(|&g| fi.bytes_per_char == 2 || g <= 255);
                if !ok {
                    return Err(crate::Error::FontCharNotMapped {
                        ch,
                        font_name: String::from_utf8_lossy(&m.font).into_owned(),
                    });
                }
            }
        }
    }

    let measured = measure(ops, &matches, fonts);
    let starts: HashMap<(usize, usize), usize> = matches
        .iter()
        .enumerate()
        .map(|(i, m)| ((m.first_op, m.start_code), i))
        .collect();
    let touched = touched_ops(&matches);

    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() + bytes.len() / 4);
    let mut last_copied = 0usize;
    let mut tr = Tracker::default();
    let mut active: Option<Active> = None;

    for (op_idx, op) in ops.iter().enumerate() {
        if !is_text_op(op) {
            if tr.apply(op)
                && let Some(a) = active.as_mut()
            {
                a.from_line_start = true;
            }
            continue;
        }
        if !touched.contains(&op_idx) {
            tr.apply_quote(op);
            for it in op_items(op, fonts.get(&tr.st.font).map(|f| &**f)) {
                tr.x += tr.advance(&it);
            }
            continue;
        }

        // Touched text operator: re-emit it item by item.
        out.extend_from_slice(&bytes[last_copied..op.start]);
        last_copied = op.end;
        emit_quote_prefix(&mut out, op.quote_prefix);
        tr.apply_quote(op);
        let fi = fonts.get(&tr.st.font);
        let mut pend: Vec<Item> = Vec::new();
        for it in op_items(op, fi.map(|f| &**f)) {
            if active.is_none()
                && let Item::Code { idx, .. } = &it
                && let Some(&mi) = starts.get(&(op_idx, *idx))
            {
                flush_items(&mut out, &mut pend);
                let m = &matches[mi];
                let x_start = tr.x;
                let meas = measured[mi];
                let multi_op = m.first_op != m.last_op;
                let (new_adv, from_line_start) = emit_replacement(
                    &mut out,
                    mode,
                    m,
                    &tr.st,
                    fonts,
                    &char_maps,
                    Fit {
                        auto_tz: (multi_op && !meas.has_pos).then_some(meas.adv),
                        span: meas.span,
                    },
                    &mut fonts_used,
                );
                active = Some(Active {
                    m_idx: mi,
                    x_start,
                    new_adv,
                    from_line_start,
                    vertical: fonts.get(&m.font).is_some_and(|f| f.vertical),
                });
            }
            match active.as_ref() {
                Some(a) => {
                    tr.x += tr.advance(&it);
                    let m = &matches[a.m_idx];
                    if let Item::Code { idx, .. } = &it
                        && op_idx == m.last_op
                        && *idx == m.end_code
                    {
                        // End of match: move to where the original ended.
                        let cur = if a.from_line_start {
                            0.0
                        } else {
                            a.x_start + a.new_adv
                        };
                        if !a.vertical
                            && let Some(k) = kern_for(tr.x - cur, &tr.st)
                        {
                            pend.push(Item::Kern(k));
                        }
                        active = None;
                    }
                }
                None => {
                    tr.x += tr.advance(&it);
                    pend.push(it);
                }
            }
        }
        flush_items(&mut out, &mut pend);
    }

    out.extend_from_slice(&bytes[last_copied..]);
    Ok((out, fonts_used))
}

/// Emit the replacement text at the current position.  Returns the advance of
/// the emitted text (unscaled text space) and whether the emission ends at the
/// line start instead (wrapped output).
#[allow(clippy::too_many_arguments)]
fn emit_replacement(
    out: &mut Vec<u8>,
    mode: &Mode<'_>,
    m: &LineMatch,
    st: &TextState,
    fonts: &crate::extract::FontMap,
    char_maps: &HashMap<Vec<u8>, HashMap<char, u16>>,
    fit: Fit,
    fonts_used: &mut HashSet<Vec<u8>>,
) -> (f32, bool) {
    match mode {
        Mode::NewFont(reps) => {
            let r = &reps[m.r_idx];
            let mut ds = r.display_size(st.size);
            let tc_override = r.char_spacing.is_some() || r.char_spacing_em.is_some();
            let tc_new = if tc_override { r.tc(st.size) } else { st.tc };
            let upm = (r.units_per_em.max(1)) as f32;
            let n = r.new_text.chars().count() as f32;
            let glyph_em: f32 = r
                .new_text
                .chars()
                .map(|ch| {
                    let gid = *r.char_to_gid.get(&ch).unwrap_or(&0);
                    *r.gid_to_advance.get(&gid).unwrap_or(&1000) as f32 / upm
                })
                .sum();
            let mut natural = glyph_em * ds + tc_new * n;
            let mut th_new = st.th;
            let mut tz_set = false;
            if let Some(fp) = r.fit {
                // Explicit fit into the original width: Tz first, then size.
                let (_, f) = fp.solve(natural * st.th, fit.span * fp.width_factor);
                if f < 1.0 {
                    ds *= f;
                    natural = glyph_em * ds + tc_new * n;
                }
                let (h, _) = fp.solve(natural * st.th, fit.span * fp.width_factor);
                let h = h.max(fp.min_h_scale.clamp(0.1, 1.0));
                if h < 0.9995 {
                    th_new = st.th * h;
                    tz_set = true;
                }
            } else if let Some(orig) = fit.auto_tz
                && !r.has_size_or_spacing_override()
                && natural > 0.0
                && st.th > 0.0
            {
                // Legacy: auto-fit multi-operator matches with Tz (70–130 %)
                // when the caller did not request explicit sizing.
                let s = orig / (natural * st.th);
                if (0.7..=1.3).contains(&s) {
                    th_new = st.th * s;
                    tz_set = true;
                }
            }
            if tc_override {
                push_number(out, tc_new);
                out.extend_from_slice(b" Tc\n");
            }
            if tz_set {
                push_number(out, th_new * 100.0);
                out.extend_from_slice(b" Tz\n");
            }
            out.push(b'/');
            out.extend_from_slice(&r.new_pdf_font_name);
            out.push(b' ');
            push_number(out, ds);
            out.extend_from_slice(b" Tf\n");
            out.extend_from_slice(&gids_hex(r));
            out.extend_from_slice(b" Tj\n");
            if tc_override {
                push_number(out, st.tc);
                out.extend_from_slice(b" Tc\n");
            }
            out.push(b'/');
            out.extend_from_slice(&st.font);
            out.push(b' ');
            push_number(out, st.size);
            out.extend_from_slice(b" Tf\n");
            if tz_set {
                push_number(out, st.th * 100.0);
                out.extend_from_slice(b" Tz\n");
            }
            fonts_used.insert(r.new_pdf_font_name.clone());
            (natural * th_new, false)
        }
        Mode::Preserve { reps, wrap } => {
            let r = &reps[m.r_idx];
            let Some(fi) = fonts.get(&st.font) else {
                return (0.0, false);
            };
            let empty = HashMap::new();
            let map = char_maps.get(&st.font).unwrap_or(&empty);
            let encode = |text: &str| -> Vec<Item> {
                let mut v = Vec::new();
                for (idx, ch) in text.chars().enumerate() {
                    let gid = map.get(&ch).copied().unwrap_or(0);
                    let bytes = if fi.mixed_cmap().is_some() {
                        crate::cjk_cid::MixedCMap::code_bytes(gid)
                    } else if fi.bytes_per_char == 2 {
                        gid.to_be_bytes().to_vec()
                    } else {
                        vec![gid as u8]
                    };
                    v.push(Item::Code {
                        w0: fi.advance_width(gid) as f32,
                        space: (fi.bytes_per_char == 1 || fi.mixed_cmap().is_some()) && gid == 32,
                        bytes,
                        idx,
                    });
                }
                v
            };
            let measure_items = |items: &[Item], st: &TextState| -> f32 {
                let t = Tracker {
                    st: st.clone(),
                    ..Default::default()
                };
                items.iter().map(|i| t.advance(i)).sum()
            };
            if let Some(wp) = wrap.and_then(|w| w.get(&r.old_text))
                && let Ok(face) = Face::parse(&wp.font_bytes, 0)
            {
                let max_w = wp.max_width.unwrap_or(fit.span);
                let lh = wp.line_height.unwrap_or(if st.tl.abs() > 1e-3 {
                    st.tl
                } else {
                    st.size * 1.2
                });
                let lines = if max_w > 0.0 {
                    crate::wrap_paragraph(&r.new_text, &face, st.size, max_w)
                } else {
                    Vec::new()
                };
                if lines.len() > 1 {
                    for (i, line) in lines.iter().enumerate() {
                        if i > 0 {
                            out.extend_from_slice(b"0 ");
                            push_number(out, -lh);
                            out.extend_from_slice(b" Td\n");
                        }
                        let mut items = encode(line);
                        flush_items(out, &mut items);
                    }
                    // Return the line matrix to the original line start so the
                    // text that follows is not shifted down.
                    out.extend_from_slice(b"0 ");
                    push_number(out, lh * (lines.len() - 1) as f32);
                    out.extend_from_slice(b" Td\n");
                    return (0.0, true);
                }
            }
            let mut items = encode(&r.new_text);
            let mut adv = measure_items(&items, st);
            let mut size = st.size;
            let mut h = 1.0f32;
            if let Some(fp) = r.fit {
                let (_, f) = fp.solve(adv, fit.span * fp.width_factor);
                if f < 1.0 {
                    let mut st2 = st.clone();
                    st2.size = st.size * f;
                    size = st2.size;
                    adv = measure_items(&items, &st2);
                }
                let (h2, _) = fp.solve(adv, fit.span * fp.width_factor);
                h = h2.max(fp.min_h_scale.clamp(0.1, 1.0));
                if h >= 0.9995 {
                    h = 1.0;
                }
            }
            if h < 1.0 {
                push_number(out, st.th * h * 100.0);
                out.extend_from_slice(b" Tz\n");
            }
            if size != st.size {
                out.push(b'/');
                out.extend_from_slice(&st.font);
                out.push(b' ');
                push_number(out, size);
                out.extend_from_slice(b" Tf\n");
            }
            flush_items(out, &mut items);
            if size != st.size {
                out.push(b'/');
                out.extend_from_slice(&st.font);
                out.push(b' ');
                push_number(out, st.size);
                out.extend_from_slice(b" Tf\n");
            }
            if h < 1.0 {
                push_number(out, st.th * 100.0);
                out.extend_from_slice(b" Tz\n");
            }
            (adv * h, false)
        }
    }
}

/// Count matches the rewriter would apply (intra-BT only), validating glyph
/// coverage of `new_text` against the font at each match when given.
pub(crate) fn count_line_matches(
    ops: &[Op],
    fonts: &crate::extract::FontMap,
    old_text: &str,
    new_text: Option<&str>,
) -> crate::Result<usize> {
    let lines = collect_lines(ops, fonts);
    let matches = find_line_matches(&lines, &[old_text]);
    if let Some(new) = new_text {
        for m in &matches {
            super::validate_chars_in_font(new, &m.font, fonts)?;
        }
    }
    Ok(matches.len())
}
