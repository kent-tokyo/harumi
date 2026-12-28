//! True redaction: removing text, images and annotations from the page, not
//! only covering them.

use std::collections::{HashMap, HashSet};

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Object, ObjectId, Stream, StringFormat};

use super::helpers::deflate;
use super::page::PageHandle;
use super::structure::{read_annotations, remove_annotation_indices};
use super::types::Document;
use crate::error::{Error, Result};
use crate::extract::{
    FontCache, collect_fonts_from_resources_cached, page_content_streams, page_geometry,
    resolve_dict, shown_glyphs, transform_page_point,
};

/// How deeply Form XObjects are followed.
const MAX_FORM_DEPTH: usize = 12;

/// What [`PageHandle::redact_content`] removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RedactionReport {
    /// Glyphs removed from text-showing operators.
    pub glyphs_removed: usize,
    /// Image draws removed. An image that only partly overlaps a rectangle is
    /// removed as a whole.
    pub images_removed: usize,
    /// Filled or stroked paths removed because they lie inside a rectangle.
    pub paths_removed: usize,
    /// Annotations (including form widgets) removed.
    pub annotations_removed: usize,
}

type Matrix = [f32; 6];
/// A graphics state name and the bits of the matrix it was set under.
type MaskKey = (Vec<u8>, [u32; 6]);
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m` applied first, then `base`.
fn concat(base: Matrix, m: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = base;
    [
        a * m[0] + c * m[1],
        b * m[0] + d * m[1],
        a * m[2] + c * m[3],
        b * m[2] + d * m[3],
        a * m[4] + c * m[5] + e,
        b * m[4] + d * m[5] + f,
    ]
}

fn apply(m: Matrix, x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// `[x0, y0, x1, y1]`
type Bounds = [f32; 4];

fn bounds_of(m: Matrix, corners: &[(f32, f32)]) -> Bounds {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for &(x, y) in corners {
        let (px, py) = apply(m, x, y);
        b = [b[0].min(px), b[1].min(py), b[2].max(px), b[3].max(py)];
    }
    b
}

fn overlaps(areas: &[Bounds], b: Bounds) -> bool {
    areas
        .iter()
        .any(|r| b[0] < r[2] && b[2] > r[0] && b[1] < r[3] && b[3] > r[1])
}

fn contains(areas: &[Bounds], b: Bounds) -> bool {
    areas
        .iter()
        .any(|r| b[0] >= r[0] && b[2] <= r[2] && b[1] >= r[1] && b[3] <= r[3])
}

fn number(o: &Object) -> Option<f32> {
    match o {
        Object::Integer(v) => Some(*v as f32),
        Object::Real(v) => Some(*v as f32),
        _ => None,
    }
}

fn numbers<const N: usize>(operands: &[Object]) -> Option<[f32; N]> {
    let start = operands.len().checked_sub(N)?;
    let mut out = [0.0; N];
    for (slot, o) in out.iter_mut().zip(&operands[start..]) {
        *slot = number(o)?;
    }
    Some(out)
}

fn refuse(why: impl std::fmt::Display) -> Error {
    Error::InvalidInput(format!("redact_content() cannot redact this page: {why}"))
}

#[derive(Clone)]
struct State {
    ctm: Matrix,
    font: Vec<u8>,
    size: f32,
    char_spacing: f32,
    word_spacing: f32,
    scale: f32,
    leading: f32,
    rise: f32,
    /// Patterns set as the fill and stroke colours.
    fill_pattern: Option<Vec<u8>>,
    stroke_pattern: Option<Vec<u8>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            ctm: IDENTITY,
            font: Vec::new(),
            size: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            fill_pattern: None,
            stroke_pattern: None,
        }
    }
}

struct Redactor<'a> {
    doc: &'a mut lopdf::Document,
    areas: Vec<Bounds>,
    report: RedactionReport,
    /// Form XObjects rewritten so far.
    forms: usize,
    /// Fonts read so far; redaction only adds objects, so they stay valid.
    fonts: FontCache,
    /// Graphics states used by forms that have no resources of their own, so
    /// they must stay in the page's resources.
    inherited_states: HashSet<Vec<u8>>,
    /// XObjects replaced or dropped.
    originals: HashSet<ObjectId>,
    /// Replacement text of removed content.
    texts: HashSet<Vec<u8>>,
}

/// Whether every number in `object` is finite.
fn is_finite(object: &Object) -> bool {
    match object {
        Object::Real(v) => v.is_finite(),
        Object::Array(items) => items.iter().all(is_finite),
        Object::Dictionary(dict) => dict.iter().all(|(_, v)| is_finite(v)),
        _ => true,
    }
}

/// The rewritten operations of one content stream.
struct Rewritten {
    content: Vec<u8>,
    resources: Dictionary,
    changed: bool,
    /// `q` operators left without a `Q`.
    open_saves: usize,
    /// Whether `content` must be read back to be sure it can be.
    verify: bool,
}

/// Fonts of one resource dictionary that glyph positions can be computed for.
struct Fonts {
    info: crate::extract::FontMap,
    unmeasurable: HashSet<Vec<u8>>,
}

fn sub_dict(doc: &lopdf::Document, res: &Dictionary, key: &[u8]) -> Option<Dictionary> {
    res.get(key)
        .ok()
        .and_then(|o| resolve_dict(doc, o))
        .cloned()
}

fn load_fonts(doc: &lopdf::Document, res: &Dictionary, cache: &mut FontCache) -> Fonts {
    let info = collect_fonts_from_resources_cached(doc, res, cache);
    let mut unmeasurable = HashSet::new();
    if let Some(fonts) = sub_dict(doc, res, b"Font") {
        for (name, value) in fonts.iter() {
            let Some(dict) = resolve_dict(doc, value) else {
                continue;
            };
            let subtype = dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok());
            let base = dict
                .get(b"BaseFont")
                .ok()
                .and_then(|o| o.as_name().ok())
                .and_then(|n| std::str::from_utf8(n).ok())
                .unwrap_or("");
            // Without widths (and no standard metrics) positions are guesses;
            // Type3 widths are in their own glyph space.
            let simple = matches!(subtype, Some(b"Type1" | b"MMType1" | b"TrueType"));
            let no_widths = simple
                && !dict.has(b"Widths")
                && crate::std_metrics::StdFont::from_base_font(base).is_none();
            if no_widths || subtype == Some(b"Type3") {
                unmeasurable.insert(name.clone());
            }
        }
    }
    Fonts { info, unmeasurable }
}

impl Redactor<'_> {
    /// Rewrites one content stream, starting from `state`.
    fn rewrite(
        &mut self,
        content: &[u8],
        mut resources: Dictionary,
        mut state: State,
        depth: usize,
    ) -> Result<Rewritten> {
        let operations = Content::decode_strict(content)
            .map_err(|e| refuse(format!("unreadable content stream ({e})")))?
            .operations;
        let fonts = load_fonts(self.doc, &resources, &mut self.fonts);
        let mut xobjects = sub_dict(self.doc, &resources, b"XObject").unwrap_or_default();
        let mut extgstates = sub_dict(self.doc, &resources, b"ExtGState").unwrap_or_default();
        // Soft masks already handled, by graphics state name and matrix.
        let mut masks: HashMap<MaskKey, Option<Vec<u8>>> = HashMap::new();
        let mut replaced_states: HashSet<Vec<u8>> = HashSet::new();
        let mut stack: Vec<State> = Vec::new();
        let (mut tm, mut tlm) = (IDENTITY, IDENTITY);
        let mut out: Vec<Operation> = Vec::with_capacity(operations.len());
        let mut changed = false;
        // Indices in `out` of the open BDC/BMC operators, and those that
        // enclose removed content.
        let mut marked: Vec<usize> = Vec::new();
        let mut tainted: HashSet<usize> = HashSet::new();
        // The path under construction.
        let mut path_start: Option<usize> = None;
        let mut path: Vec<(f32, f32)> = Vec::new();
        let mut clips = false;
        let mut dropped_names: HashSet<Vec<u8>> = HashSet::new();
        let mut patterns = sub_dict(self.doc, &resources, b"Pattern").unwrap_or_default();
        let mut dropped_patterns: HashSet<Vec<u8>> = HashSet::new();
        let mut kept_patterns: HashSet<Vec<u8>> = HashSet::new();

        for op in operations {
            let name = op.operator.as_str();
            let args = &op.operands;
            let mut removed_here = false;
            match name {
                "q" => stack.push(state.clone()),
                "Q" => {
                    if let Some(s) = stack.pop() {
                        state = s;
                    }
                }
                "cm" => {
                    if let Some(m) = numbers::<6>(args) {
                        state.ctm = concat(state.ctm, m);
                    }
                }
                "BT" => (tm, tlm) = (IDENTITY, IDENTITY),
                "cs" | "g" | "rg" | "k" => state.fill_pattern = None,
                "CS" | "G" | "RG" | "K" => state.stroke_pattern = None,
                "scn" => {
                    state.fill_pattern = args.last().and_then(|o| o.as_name().ok()).map(Vec::from);
                }
                "SCN" => {
                    state.stroke_pattern =
                        args.last().and_then(|o| o.as_name().ok()).map(Vec::from);
                }
                "Tc" => state.char_spacing = numbers::<1>(args).map_or(0.0, |v| v[0]),
                "Tw" => state.word_spacing = numbers::<1>(args).map_or(0.0, |v| v[0]),
                "Tz" => state.scale = numbers::<1>(args).map_or(1.0, |v| v[0] / 100.0),
                "TL" => state.leading = numbers::<1>(args).map_or(0.0, |v| v[0]),
                "Ts" => state.rise = numbers::<1>(args).map_or(0.0, |v| v[0]),
                "Tf" => {
                    if let [.., Object::Name(font), size] = args.as_slice() {
                        state.font = font.clone();
                        state.size = number(size).unwrap_or(0.0);
                    }
                }
                "gs" => {
                    if let Some(Object::Name(gs)) = args.first()
                        && let Some(dict) = extgstates
                            .get(gs)
                            .ok()
                            .and_then(|o| resolve_dict(self.doc, o))
                            .cloned()
                    {
                        if dict.has(b"Font") {
                            return Err(refuse("a graphics state dictionary sets the font"));
                        }
                        // The group of a soft mask is drawn where `gs` sets it.
                        let key = (gs.clone(), state.ctm.map(f32::to_bits));
                        let replacement = match masks.get(&key) {
                            Some(known) => known.clone(),
                            None => {
                                let new_name = match self
                                    .soft_mask(&dict, &resources, &state, depth)?
                                {
                                    Some(new) => {
                                        let new_name = unused_name(&extgstates, "HrG");
                                        extgstates.set(new_name.clone(), Object::Dictionary(new));
                                        Some(new_name)
                                    }
                                    None => None,
                                };
                                masks.insert(key, new_name.clone());
                                new_name
                            }
                        };
                        if let Some(new_name) = replacement {
                            replaced_states.insert(gs.clone());
                            out.push(Operation::new("gs", vec![Object::Name(new_name)]));
                            changed = true;
                            continue;
                        }
                    }
                }
                "Td" | "TD" => {
                    if let Some([x, y]) = numbers::<2>(args) {
                        if name == "TD" {
                            state.leading = -y;
                        }
                        tlm = concat(tlm, [1.0, 0.0, 0.0, 1.0, x, y]);
                        tm = tlm;
                    }
                }
                "Tm" => {
                    if let Some(m) = numbers::<6>(args) {
                        (tm, tlm) = (m, m);
                    }
                }
                "T*" => {
                    tlm = concat(tlm, [1.0, 0.0, 0.0, 1.0, 0.0, -state.leading]);
                    tm = tlm;
                }
                "Tj" | "TJ" | "'" | "\"" => {
                    // `'` and `"` move to the next line first.
                    let mut prefix = Vec::new();
                    if name == "\""
                        && let [aw, ac, _] = args.as_slice()
                    {
                        state.word_spacing = number(aw).unwrap_or(0.0);
                        state.char_spacing = number(ac).unwrap_or(0.0);
                        prefix.push(Operation::new("Tw", vec![aw.clone()]));
                        prefix.push(Operation::new("Tc", vec![ac.clone()]));
                    }
                    if name == "'" || name == "\"" {
                        tlm = concat(tlm, [1.0, 0.0, 0.0, 1.0, 0.0, -state.leading]);
                        tm = tlm;
                        prefix.push(Operation::new("T*", vec![]));
                    }
                    let items = match args.last() {
                        Some(Object::Array(a)) if name == "TJ" => a.clone(),
                        Some(s @ Object::String(..)) => vec![s.clone()],
                        _ => Vec::new(),
                    };
                    let (items, removed) = self.show(&items, &state, &mut tm, &fonts)?;
                    if removed > 0 {
                        self.report.glyphs_removed += removed;
                        out.append(&mut prefix);
                        out.push(Operation::new("TJ", vec![Object::Array(items)]));
                        tainted.extend(marked.iter().copied());
                        changed = true;
                        continue;
                    }
                }
                "Do" => {
                    if let Some(Object::Name(xname)) = args.first() {
                        match self.draw(xname, &xobjects, &resources, &state, depth)? {
                            Draw::Keep => {}
                            Draw::Drop => {
                                removed_here = true;
                                dropped_names.insert(xname.clone());
                            }
                            Draw::Replace(id) => {
                                let new_name = unused_name(&xobjects, "HrR");
                                xobjects.set(new_name.clone(), Object::Reference(id));
                                dropped_names.insert(xname.clone());
                                out.push(Operation::new("Do", vec![Object::Name(new_name)]));
                                tainted.extend(marked.iter().copied());
                                changed = true;
                                continue;
                            }
                        }
                    }
                }
                "BI" => {
                    // An inline image covers the unit square.
                    let unit = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
                    if overlaps(&self.areas, bounds_of(state.ctm, &unit)) {
                        self.report.images_removed += 1;
                        removed_here = true;
                    }
                }
                "BMC" | "BDC" => marked.push(out.len()),
                "EMC" => {
                    marked.pop();
                }
                "m" | "l" | "c" | "v" | "y" | "re" | "h" => {
                    path_start.get_or_insert(out.len());
                    if name == "re" {
                        if let Some([x, y, w, h]) = numbers::<4>(args) {
                            for (px, py) in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
                                path.push(apply(state.ctm, px, py));
                            }
                        }
                    } else {
                        for pair in args.chunks(2) {
                            if let [x, y] = pair
                                && let (Some(x), Some(y)) = (number(x), number(y))
                            {
                                path.push(apply(state.ctm, x, y));
                            }
                        }
                    }
                }
                "W" | "W*" => clips = true,
                "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "n" => {
                    let start = path_start.take();
                    let inside =
                        !path.is_empty() && contains(&self.areas, bounds_of(IDENTITY, &path));
                    let touched =
                        !path.is_empty() && overlaps(&self.areas, bounds_of(IDENTITY, &path));
                    path.clear();
                    // The patterns this operator paints with.
                    let fills = !matches!(name, "S" | "s" | "n");
                    let strokes = matches!(name, "S" | "s" | "B" | "B*" | "b" | "b*");
                    let painted: Vec<Vec<u8>> = [
                        fills.then(|| state.fill_pattern.clone()).flatten(),
                        strokes.then(|| state.stroke_pattern.clone()).flatten(),
                    ]
                    .into_iter()
                    .flatten()
                    .collect();
                    // A tile's text shows wherever the pattern is painted, so
                    // the whole paint goes; a clip set by the path stays.
                    if touched && painted.iter().any(|p| self.pattern_has_text(&patterns, p)) {
                        clips = false;
                        dropped_patterns.extend(painted);
                        out.push(Operation::new("n", vec![]));
                        if op.operator != "n" {
                            self.report.paths_removed += 1;
                        }
                        changed = true;
                        continue;
                    }
                    kept_patterns.extend(painted);
                    if std::mem::take(&mut clips) {
                        // Clipping paths affect what follows; keep them.
                    } else if inside
                        && name != "n"
                        && let Some(start) = start
                    {
                        out.truncate(start);
                        self.report.paths_removed += 1;
                        changed = true;
                        continue;
                    }
                }
                _ => {}
            }
            if removed_here {
                tainted.extend(marked.iter().copied());
                changed = true;
                continue;
            }
            out.push(op);
        }

        // Marked content around removed text may repeat it as replacement or
        // alternate text: keep the tag, drop its properties.
        let properties = sub_dict(self.doc, &resources, b"Properties");
        let mut dropped_properties: HashSet<Vec<u8>> = HashSet::new();
        for index in tainted {
            if let Some(op) = out.get_mut(index)
                && op.operator == "BDC"
            {
                match op.operands.get(1) {
                    Some(Object::Name(n)) => {
                        dropped_properties.insert(n.clone());
                        if let Some(list) = properties
                            .as_ref()
                            .and_then(|p| p.get(n).ok())
                            .and_then(|o| resolve_dict(self.doc, o))
                        {
                            self.texts.extend(replacement_texts(list));
                        }
                    }
                    Some(Object::Dictionary(list)) => self.texts.extend(replacement_texts(list)),
                    _ => {}
                }
                op.operator = "BMC".into();
                op.operands.truncate(1);
            }
        }
        if let Some(mut properties) = properties
            && !dropped_properties.is_empty()
        {
            for op in &out {
                if let ("BDC" | "DP", Some(Object::Name(n))) =
                    (op.operator.as_str(), op.operands.get(1))
                {
                    dropped_properties.remove(n);
                }
            }
            for name in &dropped_properties {
                properties.remove(name);
            }
            resources.set("Properties", Object::Dictionary(properties));
        }

        let unpainted: Vec<&Vec<u8>> = dropped_patterns.difference(&kept_patterns).collect();
        if !unpainted.is_empty() {
            for name in unpainted {
                if let Some(Ok(id)) = patterns.remove(name).map(|o| o.as_reference()) {
                    self.originals.insert(id);
                }
            }
            resources.set("Pattern", Object::Dictionary(patterns));
        }

        // A form the page never draws can still hold the removed text.
        if depth == 0 {
            let drawn: HashSet<&[u8]> = out
                .iter()
                .filter(|op| op.operator == "Do")
                .filter_map(|op| op.operands.first()?.as_name().ok())
                .collect();
            let unused: Vec<Vec<u8>> = xobjects
                .iter()
                .filter(|(name, value)| {
                    !drawn.contains(name.as_slice())
                        && value
                            .as_reference()
                            .ok()
                            .and_then(|id| self.doc.get_object(id).and_then(Object::as_stream).ok())
                            .and_then(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok())
                            == Some(b"Form")
                })
                .map(|(name, _)| name.clone())
                .collect();
            for name in unused {
                if let Some(Ok(id)) = xobjects.remove(&name).map(|o| o.as_reference()) {
                    self.originals.insert(id);
                }
                changed = true;
            }
        }

        let used_states: HashSet<Vec<u8>> = out
            .iter()
            .filter(|op| op.operator == "gs")
            .filter_map(|op| op.operands.first()?.as_name().ok().map(<[u8]>::to_vec))
            .collect();
        // A soft mask the page never sets can still hold the removed text.
        if depth == 0 {
            let unused: Vec<Vec<u8>> = extgstates
                .iter()
                .filter(|(name, value)| {
                    !used_states.contains(name.as_slice())
                        && !self.inherited_states.contains(name.as_slice())
                        && resolve_dict(self.doc, value)
                            .is_some_and(|d| mask_of(self.doc, d).is_some())
                })
                .map(|(name, _)| name.clone())
                .collect();
            for name in unused {
                if let Some(state) = extgstates.remove(&name)
                    && let Some(mask) =
                        resolve_dict(self.doc, &state).and_then(|d| mask_of(self.doc, d))
                    && let Ok(id) = mask.get(b"G").and_then(Object::as_reference)
                {
                    self.originals.insert(id);
                }
                changed = true;
            }
        }

        if changed {
            for name in replaced_states.difference(&used_states) {
                if !self.inherited_states.contains(name.as_slice()) {
                    extgstates.remove(name);
                }
            }
            if !extgstates.is_empty() || resources.has(b"ExtGState") {
                resources.set("ExtGState", Object::Dictionary(extgstates));
            }
            let still_drawn: HashSet<Vec<u8>> = out
                .iter()
                .filter(|op| op.operator == "Do")
                .filter_map(|op| op.operands.first()?.as_name().ok().map(<[u8]>::to_vec))
                .collect();
            for name in dropped_names.difference(&still_drawn) {
                xobjects.remove(name);
            }
            if !xobjects.is_empty() || resources.has(b"XObject") {
                resources.set("XObject", Object::Dictionary(xobjects));
            }
        }
        let open_saves = out
            .iter()
            .fold(0usize, |depth, op| match op.operator.as_str() {
                "q" => depth + 1,
                "Q" => depth.saturating_sub(1),
                _ => depth,
            });
        // Operators and operands that were read once write back readably,
        // except perhaps inline images and numbers that are not finite.
        let verify = out
            .iter()
            .any(|op| op.operator == "BI" || !op.operands.iter().all(is_finite));
        let content = Content { operations: out }
            .encode()
            .map_err(|e| refuse(format!("could not re-encode content ({e})")))?;
        Ok(Rewritten {
            content,
            resources,
            changed,
            open_saves,
            verify,
        })
    }

    /// Whether the tiling pattern `name` shows text, or draws a form that may.
    fn pattern_has_text(&self, patterns: &Dictionary, name: &[u8]) -> bool {
        let Some(stream) = patterns
            .get(name)
            .and_then(Object::as_reference)
            .and_then(|id| self.doc.get_object(id))
            .and_then(Object::as_stream)
            .ok()
        else {
            // A shading pattern has no content.
            return false;
        };
        let content = if stream.dict.has(b"Filter") {
            crate::limits::decompressed(stream)
        } else {
            Ok(stream.content.clone())
        };
        let Ok(content) = content
            .map_err(drop)
            .and_then(|c| Content::decode(&c).map_err(drop))
        else {
            // Unreadable: it may.
            return true;
        };
        let xobjects = sub_dict(self.doc, &stream.dict, b"Resources")
            .and_then(|r| sub_dict(self.doc, &r, b"XObject"))
            .unwrap_or_default();
        content
            .operations
            .iter()
            .any(|op| match op.operator.as_str() {
                "Tj" | "TJ" | "'" | "\"" => true,
                "Do" => op
                    .operands
                    .first()
                    .and_then(|o| o.as_name().ok())
                    .and_then(|n| xobjects.get(n).and_then(Object::as_reference).ok())
                    .and_then(|id| self.doc.get_object(id).and_then(Object::as_stream).ok())
                    .is_some_and(|x| {
                        x.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form")
                    }),
                _ => false,
            })
    }

    /// Advances `tm` over the strings of a text-showing operator and returns
    /// its `TJ` array without the glyphs inside the areas.
    fn show(
        &self,
        items: &[Object],
        state: &State,
        tm: &mut Matrix,
        fonts: &Fonts,
    ) -> Result<(Vec<Object>, usize)> {
        let mut out = Vec::new();
        let mut removed = 0;
        let mut shift = 0.0f32;
        for item in items {
            let Object::String(bytes, format) = item else {
                if let Some(kern) = number(item) {
                    let font = fonts.info.get(&state.font);
                    let t = -kern / 1000.0 * state.size;
                    *tm = concat(
                        *tm,
                        if font.is_some_and(|f| f.vertical) {
                            [1.0, 0.0, 0.0, 1.0, 0.0, t]
                        } else {
                            [1.0, 0.0, 0.0, 1.0, t * state.scale, 0.0]
                        },
                    );
                    out.push(item.clone());
                }
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            let name = String::from_utf8_lossy(&state.font).into_owned();
            if fonts.unmeasurable.contains(&state.font) {
                return Err(refuse(format!(
                    "glyph positions of font /{name} are unknown"
                )));
            }
            let Some(font) = fonts.info.get(&state.font) else {
                return Err(refuse(format!("text uses the unsupported font /{name}")));
            };
            let glyphs = shown_glyphs(bytes, font);
            if glyphs.iter().map(|g| g.len).sum::<usize>() != bytes.len() {
                return Err(refuse(format!(
                    "a string of font /{name} cannot be split into glyphs"
                )));
            }
            let mut offset = 0;
            let mut kept: Vec<u8> = Vec::new();
            for g in &glyphs {
                let code = &bytes[offset..offset + g.len];
                offset += g.len;
                let spacing =
                    state.char_spacing + if g.is_space { state.word_spacing } else { 0.0 };
                let size = state.size;
                let (dx, dy, corners) = if font.vertical {
                    let height = g.w1y * size;
                    let corners = [
                        (-size * 0.5, 0.0),
                        (size * 0.5, 0.0),
                        (-size * 0.5, height),
                        (size * 0.5, height),
                    ];
                    (0.0, height + spacing, corners)
                } else {
                    let width = g.w0 * size * state.scale;
                    let bottom = state.rise + font.descent.min(-0.2) * size;
                    let top = state.rise + font.ascent.max(0.8) * size;
                    let corners = [(0.0, bottom), (width, bottom), (0.0, top), (width, top)];
                    ((g.w0 * size + spacing) * state.scale, 0.0, corners)
                };
                let bounds = bounds_of(concat(state.ctm, *tm), &corners);
                *tm = concat(*tm, [1.0, 0.0, 0.0, 1.0, dx, dy]);
                // A zero-width glyph still occupies its position.
                let bounds = [
                    bounds[0],
                    bounds[1],
                    bounds[2].max(bounds[0] + 0.01),
                    bounds[3].max(bounds[1] + 0.01),
                ];
                if overlaps(&self.areas, bounds) {
                    removed += 1;
                    if !kept.is_empty() {
                        out.push(Object::String(std::mem::take(&mut kept), *format));
                    }
                    // Keep the following glyphs where they were.
                    if size != 0.0 {
                        let advance = if font.vertical {
                            dy
                        } else {
                            g.w0 * size + spacing
                        };
                        shift -= advance * 1000.0 / size;
                    }
                } else {
                    if shift != 0.0 {
                        out.push(crate::pdf_real(shift));
                        shift = 0.0;
                    }
                    kept.extend_from_slice(code);
                }
            }
            if !kept.is_empty() {
                out.push(Object::String(kept, *format));
            }
        }
        if shift != 0.0 {
            out.push(crate::pdf_real(shift));
        }
        if out.is_empty() {
            out.push(Object::String(Vec::new(), StringFormat::Literal));
        }
        Ok((out, removed))
    }

    /// Rewrites a form XObject drawn with `state`, and returns the new copy
    /// if anything in it was removed.
    fn form(
        &mut self,
        mut stream: Stream,
        resources: &Dictionary,
        state: &State,
        depth: usize,
    ) -> Result<Option<ObjectId>> {
        if depth >= MAX_FORM_DEPTH {
            return Err(refuse("form XObjects are nested too deeply"));
        }
        self.forms += 1;
        if self.forms > crate::limits::MAX_FORM_INVOCATIONS {
            return Err(refuse("too many form XObject invocations"));
        }
        if stream.dict.has(b"Filter") {
            crate::limits::decompress(&mut stream)
                .map_err(|e| refuse(format!("unreadable form XObject ({e})")))?;
        }
        let matrix = stream
            .dict
            .get(b"Matrix")
            .and_then(Object::as_array)
            .ok()
            .and_then(|a| numbers::<6>(a))
            .unwrap_or(IDENTITY);
        let own = stream
            .dict
            .get(b"Resources")
            .ok()
            .and_then(|o| resolve_dict(self.doc, o))
            .cloned();
        if own.is_none()
            && let Ok(content) = Content::decode_strict(&stream.content)
        {
            self.inherited_states.extend(
                content
                    .operations
                    .iter()
                    .filter(|op| op.operator == "gs")
                    .filter_map(|op| op.operands.first()?.as_name().ok().map(<[u8]>::to_vec)),
            );
        }
        let mut inner = state.clone();
        inner.ctm = concat(state.ctm, matrix);
        let result = self.rewrite(
            &stream.content,
            own.unwrap_or_else(|| resources.clone()),
            inner,
            depth + 1,
        )?;
        if !result.changed {
            return Ok(None);
        }
        let mut dict = stream.dict.clone();
        dict.remove(b"Filter");
        dict.remove(b"DecodeParms");
        dict.set("Resources", Object::Dictionary(result.resources));
        let mut new = Stream::new(dict, result.content);
        deflate(&mut new);
        Ok(Some(self.doc.add_object(Object::Stream(new))))
    }

    /// Rewrites the group of the soft mask a graphics state dictionary sets,
    /// and returns a copy of the dictionary if anything was removed.
    fn soft_mask(
        &mut self,
        graphics_state: &Dictionary,
        resources: &Dictionary,
        state: &State,
        depth: usize,
    ) -> Result<Option<Dictionary>> {
        let Some(mut mask) = mask_of(self.doc, graphics_state).cloned() else {
            return Ok(None);
        };
        let Ok(id) = mask.get(b"G").and_then(Object::as_reference) else {
            return Ok(None);
        };
        let Ok(group) = self.doc.get_object(id).and_then(Object::as_stream).cloned() else {
            return Ok(None);
        };
        let Some(new) = self.form(group, resources, state, depth)? else {
            return Ok(None);
        };
        self.originals.insert(id);
        mask.set("G", Object::Reference(new));
        let mut graphics_state = graphics_state.clone();
        graphics_state.set("SMask", Object::Dictionary(mask));
        Ok(Some(graphics_state))
    }

    /// Decides what happens to a `Do` of `name`.
    fn draw(
        &mut self,
        name: &[u8],
        xobjects: &Dictionary,
        resources: &Dictionary,
        state: &State,
        depth: usize,
    ) -> Result<Draw> {
        let Ok(id) = xobjects.get(name).and_then(Object::as_reference) else {
            return Ok(Draw::Keep);
        };
        let Ok(stream) = self.doc.get_object(id).and_then(Object::as_stream) else {
            return Ok(Draw::Keep);
        };
        let stream = stream.clone();
        match stream.dict.get(b"Subtype").and_then(Object::as_name) {
            Ok(b"Image") => {
                let unit = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
                if overlaps(&self.areas, bounds_of(state.ctm, &unit)) {
                    self.report.images_removed += 1;
                    self.originals.insert(id);
                    return Ok(Draw::Drop);
                }
                Ok(Draw::Keep)
            }
            Ok(b"Form") => Ok(match self.form(stream, resources, state, depth)? {
                Some(new) => {
                    self.originals.insert(id);
                    Draw::Replace(new)
                }
                None => Draw::Keep,
            }),
            _ => Ok(Draw::Keep),
        }
    }
}

/// The replacement, alternate and expansion text of a property list.
fn replacement_texts(list: &Dictionary) -> impl Iterator<Item = Vec<u8>> + '_ {
    [b"ActualText".as_slice(), b"Alt", b"E"]
        .into_iter()
        .filter_map(|key| list.get(key).and_then(Object::as_str).ok())
        .filter(|text| !text.is_empty())
        .map(<[u8]>::to_vec)
}

/// Removes XFA form data from the AcroForm.
pub(super) fn remove_xfa(doc: &mut lopdf::Document) -> bool {
    let Some(id) = super::helpers::acroform_id(doc) else {
        return false;
    };
    let Ok(form) = doc.get_object_mut(id).and_then(Object::as_dict_mut) else {
        return false;
    };
    form.remove(b"NeedsRendering");
    form.remove(b"XFA").is_some()
}

/// Which XObjects the pages, their annotations, patterns and Type3 glyphs can
/// draw.
#[derive(Default)]
struct Uses {
    used: HashSet<ObjectId>,
    /// Forms walked; `None` when they bring their own resources.
    seen: HashSet<(ObjectId, Option<usize>)>,
    budget: usize,
}

impl Uses {
    fn walk(
        &mut self,
        doc: &lopdf::Document,
        content: &[u8],
        resources: &Dictionary,
        page: usize,
        depth: usize,
    ) {
        if depth > MAX_FORM_DEPTH || self.budget == 0 {
            return;
        }
        self.budget -= 1;
        let xobjects = sub_dict(doc, resources, b"XObject").unwrap_or_default();
        let states = sub_dict(doc, resources, b"ExtGState").unwrap_or_default();
        match Content::decode(content) {
            Ok(content) => {
                for op in &content.operations {
                    let Some(Object::Name(name)) = op.operands.first() else {
                        continue;
                    };
                    let target = match op.operator.as_str() {
                        "Do" => xobjects.get(name).and_then(Object::as_reference).ok(),
                        "gs" => states
                            .get(name)
                            .ok()
                            .and_then(|o| resolve_dict(doc, o))
                            .and_then(|d| mask_of(doc, d))
                            .and_then(|m| m.get(b"G").and_then(Object::as_reference).ok()),
                        _ => None,
                    };
                    if let Some(id) = target {
                        self.object(doc, id, resources, page, depth);
                    }
                }
            }
            // Unreadable: anything it names may be drawn.
            Err(_) => {
                for (_, value) in xobjects.iter() {
                    if let Ok(id) = value.as_reference() {
                        self.object(doc, id, resources, page, depth);
                    }
                }
            }
        }
        for (_, pattern) in sub_dict(doc, resources, b"Pattern")
            .unwrap_or_default()
            .iter()
        {
            if let Ok(id) = pattern.as_reference() {
                self.object(doc, id, resources, page, depth);
            }
        }
        for (_, font) in sub_dict(doc, resources, b"Font").unwrap_or_default().iter() {
            let Some(font) = resolve_dict(doc, font) else {
                continue;
            };
            let Some(procs) = sub_dict(doc, font, b"CharProcs") else {
                continue;
            };
            let own = sub_dict(doc, font, b"Resources").unwrap_or_else(|| resources.clone());
            for (_, proc) in procs.iter() {
                if let Ok(id) = proc.as_reference() {
                    self.object(doc, id, &own, page, depth);
                }
            }
        }
    }

    /// Marks the stream `id` drawn and walks what it draws itself.
    fn object(
        &mut self,
        doc: &lopdf::Document,
        id: ObjectId,
        resources: &Dictionary,
        page: usize,
        depth: usize,
    ) {
        self.used.insert(id);
        let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) else {
            return;
        };
        if matches!(
            stream.dict.get(b"Subtype").and_then(Object::as_name),
            Ok(b"Image")
        ) {
            return;
        }
        let own = sub_dict(doc, &stream.dict, b"Resources");
        let key = (id, own.is_none().then_some(page));
        if !self.seen.insert(key) {
            return;
        }
        let content = if stream.dict.has(b"Filter") {
            crate::limits::decompressed(stream).unwrap_or_default()
        } else {
            stream.content.clone()
        };
        let resources = own.unwrap_or_else(|| resources.clone());
        self.walk(doc, &content, &resources, page, depth + 1);
    }
}

fn used_xobjects(doc: &lopdf::Document) -> HashSet<ObjectId> {
    let mut uses = Uses {
        budget: 100_000,
        ..Uses::default()
    };
    for (page, page_id) in doc.get_pages().into_values().enumerate() {
        let content = page_content_streams(doc, page_id).join(&b'\n');
        let resources = page_resources(doc, page_id);
        uses.walk(doc, &content, &resources, page, 0);
        let annots = doc
            .get_dictionary(page_id)
            .ok()
            .and_then(|p| p.get(b"Annots").ok())
            .and_then(|o| doc.dereference(o).ok())
            .and_then(|(_, o)| o.as_array().ok());
        for annot in annots.into_iter().flatten() {
            let Some(ap) = resolve_dict(doc, annot).and_then(|d| sub_dict(doc, d, b"AP")) else {
                continue;
            };
            for (_, entry) in ap.iter() {
                match entry {
                    Object::Reference(id)
                        if doc.get_object(*id).and_then(Object::as_stream).is_ok() =>
                    {
                        uses.object(doc, *id, &resources, page, 0);
                    }
                    other => {
                        for (_, state) in
                            resolve_dict(doc, other).into_iter().flat_map(|d| d.iter())
                        {
                            if let Ok(id) = state.as_reference() {
                                uses.object(doc, id, &resources, page, 0);
                            }
                        }
                    }
                }
            }
        }
    }
    uses.used
}

/// Removes entries repeating removed replacement text.
fn erase_texts(object: &mut Object, texts: &HashSet<Vec<u8>>) {
    let dict = match object {
        Object::Dictionary(d) => d,
        Object::Stream(s) => &mut s.dict,
        Object::Array(a) => {
            a.iter_mut().for_each(|o| erase_texts(o, texts));
            return;
        }
        _ => return,
    };
    for key in [b"ActualText".as_slice(), b"Alt", b"E"] {
        if dict
            .get(key)
            .and_then(Object::as_str)
            .is_ok_and(|t| texts.contains(t))
        {
            dict.remove(key);
        }
    }
    dict.iter_mut().for_each(|(_, o)| erase_texts(o, texts));
}

/// Blanks the XObjects of `originals` that nothing draws any more, erases
/// `texts`, and drops what became unreachable.
pub(super) fn scrub(
    doc: &mut lopdf::Document,
    originals: &HashSet<ObjectId>,
    texts: &HashSet<Vec<u8>>,
) {
    if !originals.is_empty() {
        let used = used_xobjects(doc);
        for id in originals.difference(&used) {
            if let Some(object) = doc.objects.get_mut(id) {
                *object = Object::Null;
            }
        }
    }
    if !texts.is_empty() {
        doc.objects.values_mut().for_each(|o| erase_texts(o, texts));
    }
    super::structure::prune_unreachable(doc);
}

impl Document {
    /// [`scrub`] with what redaction recorded.
    pub(super) fn scrub_redacted(&mut self) {
        let originals = std::mem::take(&mut self.redacted_originals);
        let texts = std::mem::take(&mut self.redacted_texts);
        scrub(&mut self.inner, &originals, &texts);
    }
}

/// The soft mask dictionary a graphics state sets, unless it is `/None`.
fn mask_of<'a>(doc: &'a lopdf::Document, graphics_state: &'a Dictionary) -> Option<&'a Dictionary> {
    resolve_dict(doc, graphics_state.get(b"SMask").ok()?)
}

/// The first of `prefix0`, `prefix1`, … that `dict` does not use.
fn unused_name(dict: &Dictionary, prefix: &str) -> Vec<u8> {
    let mut n = 0;
    loop {
        let name = format!("{prefix}{n}").into_bytes();
        if !dict.has(&name) {
            return name;
        }
        n += 1;
    }
}

enum Draw {
    Keep,
    Drop,
    Replace(ObjectId),
}

/// The page's `/Resources`, inherited from an ancestor if need be.
fn page_resources(doc: &lopdf::Document, page_id: ObjectId) -> Dictionary {
    let mut current = page_id;
    for _ in 0..32 {
        let Ok(dict) = doc.get_object(current).and_then(Object::as_dict) else {
            break;
        };
        if let Ok(res) = dict.get(b"Resources") {
            return resolve_dict(doc, res).cloned().unwrap_or_default();
        }
        let Ok(parent) = dict.get(b"Parent").and_then(Object::as_reference) else {
            break;
        };
        current = parent;
    }
    Dictionary::new()
}

impl PageHandle<'_> {
    /// Permanently removes what lies inside `rects` from the page and paints
    /// those areas black.
    ///
    /// Each rectangle is `[x, y, width, height]` in the page's user space, as
    /// for [`add_rect`](Self::add_rect). Removed: every glyph whose box touches
    /// a rectangle (the following text does not move), every image that touches
    /// one (the whole image), filled or stroked paths lying inside one,
    /// annotations and form fields overlapping one, and the same inside Form
    /// XObjects and the groups of soft masks. A path painted with a tiling
    /// pattern that shows text loses its paint when it touches a rectangle.
    /// Marked-content replacement text around removed content, the
    /// document's structure tree and the page thumbnail are dropped too. The
    /// next [`save`](crate::Document::save) discards the old objects;
    /// [`save_incremental`](crate::Document::save_incremental) is refused,
    /// because it would keep the original bytes.
    ///
    /// Not covered: bookmarks, document metadata and attachments (see
    /// [`Document::sanitize`](crate::Document::sanitize)), and vector outlines that only partly overlap a rectangle.
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] without changing the page when the
    /// content cannot be read reliably (for example a font whose glyph
    /// positions are unknown), rather than leaving text behind.
    ///
    /// # Example
    /// ```no_run
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = harumi::Document::from_file("in.pdf")?;
    /// doc.page(1)?.redact_content(&[[72.0, 700.0, 200.0, 14.0]])?;
    /// doc.save("redacted.pdf")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn redact_content(&mut self, rects: &[[f32; 4]]) -> Result<RedactionReport> {
        for r in rects {
            if !r.iter().all(|v| v.is_finite()) || r[2] <= 0.0 || r[3] <= 0.0 {
                return Err(Error::InvalidInput(
                    "redact_content() needs finite rectangles with a positive size".into(),
                ));
            }
        }
        let page_id = self.page_id;
        let areas: Vec<Bounds> = rects
            .iter()
            .map(|r| [r[0], r[1], r[0] + r[2], r[1] + r[3]])
            .collect();
        let content = page_content_streams(&self.doc.inner, page_id).join(&b'\n');
        let resources = page_resources(&self.doc.inner, page_id);
        // Objects added by a refused attempt are dropped again.
        let max_id = self.doc.inner.max_id;

        let mut redactor = Redactor {
            doc: &mut self.doc.inner,
            areas: areas.clone(),
            report: RedactionReport::default(),
            forms: 0,
            fonts: FontCache::new(),
            inherited_states: HashSet::new(),
            originals: HashSet::new(),
            texts: HashSet::new(),
        };
        let result = redactor.rewrite(&content, resources, State::default(), 0);
        let mut report = redactor.report;
        let (originals, texts) = (redactor.originals, redactor.texts);
        let rewritten = match result {
            Ok(r) => r,
            Err(e) => {
                self.doc.inner.objects.retain(|id, _| id.0 <= max_id);
                return Err(e);
            }
        };

        // Restore the initial graphics state, then paint the areas.
        let mut content = b"q\n".to_vec();
        content.extend_from_slice(&rewritten.content);
        if rewritten.verify {
            Content::decode_strict(&rewritten.content)
                .map_err(|e| refuse(format!("unreadable content stream ({e})")))?;
        }
        let open = rewritten.open_saves;
        content.extend_from_slice("\nQ".repeat(open + 1).as_bytes());
        content.extend_from_slice(b"\nq 0 g\n");
        for r in rects {
            content.extend_from_slice(
                format!("{} {} {} {} re f\n", r[0], r[1], r[2], r[3]).as_bytes(),
            );
        }
        content.extend_from_slice(b"Q\n");

        let mut stream = Stream::new(Dictionary::new(), content);
        deflate(&mut stream);
        let content_id = self.doc.inner.add_object(Object::Stream(stream));

        // Annotation rectangles are reported in page-local coordinates.
        let geometry = page_geometry(&self.doc.inner, page_id);
        let local: Vec<Bounds> = areas
            .iter()
            .map(|a| {
                let p = transform_page_point(geometry, a[0], a[1]);
                let q = transform_page_point(geometry, a[2], a[3]);
                [p.0.min(q.0), p.1.min(q.1), p.0.max(q.0), p.1.max(q.1)]
            })
            .collect();
        let annotations: HashSet<usize> = read_annotations(&self.doc.inner, page_id)
            .iter()
            .filter(|a| {
                let [x, y, w, h] = a.rect;
                overlaps(&local, [x, y, x + w, y + h])
            })
            .map(|a| a.index)
            .collect();
        if !annotations.is_empty() {
            report.annotations_removed =
                remove_annotation_indices(&mut self.doc.inner, page_id, &annotations);
        }

        let page = self.doc.inner.get_object_mut(page_id)?.as_dict_mut()?;
        page.set("Contents", Object::Reference(content_id));
        page.set("Resources", Object::Dictionary(rewritten.resources));
        page.remove(b"Thumb");
        page.remove(b"PieceInfo");
        if report != RedactionReport::default()
            && let Ok(root) = self
                .doc
                .inner
                .trailer
                .get(b"Root")
                .and_then(Object::as_reference)
            && let Ok(catalog) = self.doc.inner.get_object_mut(root)?.as_dict_mut()
        {
            // The structure tree can repeat the removed text.
            catalog.remove(b"StructTreeRoot");
            catalog.remove(b"MarkInfo");
        }
        if report != RedactionReport::default() {
            // XFA forms repeat field values.
            remove_xfa(&mut self.doc.inner);
        }
        self.doc.redacted = true;
        self.doc.redacted_originals.extend(originals);
        self.doc.redacted_texts.extend(texts);
        Ok(report)
    }
}
