//! Text objects (§9.4) and glyph rendering.

use std::sync::Arc;

use lopdf::{Object, content::Operation};
use tiny_skia::{FillRule, PathBuilder, Transform};

use super::font::{Glyph, LoadedFont};
use super::interp::{Frame, Renderer};
use super::obj::{Resources, op_num};

/// Text state parameters (§9.3) carried in the graphics state.
#[derive(Clone)]
pub(crate) struct TextState {
    pub(crate) char_spacing: f32,
    pub(crate) word_spacing: f32,
    /// `Tz / 100`.
    pub(crate) h_scale: f32,
    pub(crate) leading: f32,
    pub(crate) font: Option<(Arc<LoadedFont>, usize)>,
    pub(crate) size: f32,
    pub(crate) mode: u8,
    pub(crate) rise: f32,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            char_spacing: 0.0,
            word_spacing: 0.0,
            h_scale: 1.0,
            leading: 0.0,
            font: None,
            size: 0.0,
            mode: 0,
            rise: 0.0,
        }
    }
}

/// Per text object state (not part of the graphics state).
#[derive(Default)]
pub(crate) struct TextObject {
    pub(crate) tm: Transform,
    pub(crate) tlm: Transform,
    /// Glyph outlines (device space) collected for clip modes 4–7.
    pub(crate) clip: Option<PathBuilder>,
}

/// Maximum nesting of Type3 glyph procedures.
const MAX_TYPE3_DEPTH: u32 = 6;

impl<'a> Renderer<'a> {
    pub(crate) fn text_op(&mut self, op: &Operation, frame: Frame<'a>) {
        let n = |i: usize| op.operands.get(i).and_then(op_num);
        match op.operator.as_str() {
            "BT" => {
                self.text = TextObject::default();
            }
            "ET" => {
                if let Some(pb) = self.text.clip.take() {
                    match pb.finish() {
                        Some(path) => {
                            self.clip_path(&path, FillRule::Winding, Transform::identity())
                        }
                        None => self.clip_empty(),
                    }
                }
            }
            "Tc" => {
                if let Some(v) = n(0) {
                    self.gs.text.char_spacing = v;
                }
            }
            "Tw" => {
                if let Some(v) = n(0) {
                    self.gs.text.word_spacing = v;
                }
            }
            "Tz" => {
                if let Some(v) = n(0) {
                    self.gs.text.h_scale = v / 100.0;
                }
            }
            "TL" => {
                if let Some(v) = n(0) {
                    self.gs.text.leading = v;
                }
            }
            "Ts" => {
                if let Some(v) = n(0) {
                    self.gs.text.rise = v;
                }
            }
            "Tr" => {
                if let Some(v) = n(0) {
                    self.gs.text.mode = (v as i32).clamp(0, 7) as u8;
                }
            }
            "Tf" => {
                let name = op.operands.first().and_then(|o| o.as_name().ok());
                if let Some(size) = n(1) {
                    self.gs.text.size = size;
                }
                match name.and_then(|nm| frame.resources.lookup(&self.res, b"Font", nm)) {
                    Some(obj) => self.gs.text.font = self.load_font(obj),
                    None => {
                        self.gs.text.font = None;
                        self.warn(Some("Tf"), "unknown font resource");
                    }
                }
            }
            "Td" => {
                if let (Some(x), Some(y)) = (n(0), n(1)) {
                    self.text.tlm = self.text.tlm.pre_translate(x, y);
                    self.text.tm = self.text.tlm;
                }
            }
            "TD" => {
                if let (Some(x), Some(y)) = (n(0), n(1)) {
                    self.gs.text.leading = -y;
                    self.text.tlm = self.text.tlm.pre_translate(x, y);
                    self.text.tm = self.text.tlm;
                }
            }
            "Tm" => {
                let v: Vec<f32> = op.operands.iter().filter_map(op_num).collect();
                if v.len() == 6 {
                    self.text.tlm = Transform::from_row(v[0], v[1], v[2], v[3], v[4], v[5]);
                    self.text.tm = self.text.tlm;
                }
            }
            "T*" => self.next_line(),
            "Tj" => {
                if let Some(Object::String(s, _)) = op.operands.first() {
                    self.show_text(s, frame);
                }
            }
            "'" => {
                self.next_line();
                if let Some(Object::String(s, _)) = op.operands.last() {
                    self.show_text(s, frame);
                }
            }
            "\"" => {
                if let (Some(aw), Some(ac)) = (n(0), n(1)) {
                    self.gs.text.word_spacing = aw;
                    self.gs.text.char_spacing = ac;
                }
                self.next_line();
                if let Some(Object::String(s, _)) = op.operands.get(2) {
                    self.show_text(s, frame);
                }
            }
            "TJ" => {
                let Some(Object::Array(items)) = op.operands.first() else {
                    return;
                };
                let vertical = self
                    .gs
                    .text
                    .font
                    .as_ref()
                    .is_some_and(|(f, _)| f.is_vertical());
                for item in items {
                    match item {
                        Object::String(s, _) => self.show_text(s, frame),
                        other => {
                            if let Some(adj) = op_num(other) {
                                let ts = &self.gs.text;
                                let d = -adj / 1000.0 * ts.size;
                                self.text.tm = if vertical {
                                    self.text.tm.pre_translate(0.0, d)
                                } else {
                                    self.text.tm.pre_translate(d * ts.h_scale, 0.0)
                                };
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn next_line(&mut self) {
        self.text.tlm = self.text.tlm.pre_translate(0.0, -self.gs.text.leading);
        self.text.tm = self.text.tlm;
    }

    fn load_font(&mut self, obj: &'a Object) -> Option<(Arc<LoadedFont>, usize)> {
        let id = obj.as_reference().ok();
        if let Some(id) = id
            && let Some(hit) = self.font_cache.get(&id)
        {
            return Some(hit.clone());
        }
        let dict = self.res.dict(obj)?;
        let font = match id.and_then(|i| self.cache.font(i)) {
            Some(f) => f,
            None => {
                let f = Arc::new(LoadedFont::load(&self.res, dict, self.fonts));
                if let Some(i) = id {
                    self.cache.insert_font(i, f.clone(), f.program_len());
                }
                f
            }
        };
        if font.missing && !font.is_type3() {
            let name = dict
                .get(b"BaseFont")
                .ok()
                .and_then(|o| self.res.name(o))
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .unwrap_or_default();
            self.warn(
                Some("Tf"),
                format!("font {name} is not embedded and no fallback font is configured; its text is skipped"),
            );
        } else if font.substituted {
            self.warn(Some("Tf"), "non-embedded font drawn with a fallback font");
        }
        self.font_dicts.push(dict);
        let entry = (font, self.font_dicts.len() - 1);
        if let Some(id) = id {
            self.font_cache.insert(id, entry.clone());
        }
        Some(entry)
    }

    pub(crate) fn ext_gstate_font(&mut self, value: &'a Object) {
        let Some(arr) = self.res.resolve(value).and_then(|o| o.as_array().ok()) else {
            return;
        };
        if let (Some(f), Some(size)) = (
            arr.first(),
            arr.get(1).and_then(|o| super::obj::num(&self.res, o)),
        ) {
            self.gs.text.size = size;
            self.gs.text.font = self.load_font(f);
        }
    }

    pub(crate) fn glyph_metrics_op(&mut self, op: &Operation) {
        if op.operator == "d1" && self.type3_depth > 0 {
            self.uncoloured_glyph = true;
        }
    }

    fn show_text(&mut self, bytes: &[u8], frame: Frame<'a>) {
        let Some((font, slot)) = self.gs.text.font.clone() else {
            self.warn(Some("Tj"), "text shown without a font");
            return;
        };
        let glyphs = font.decode(bytes);
        let ts = self.gs.text.clone();
        let mode = ts.mode;
        let fill = matches!(mode, 0 | 2 | 4 | 6);
        let stroke = matches!(mode, 1 | 2 | 5 | 6);
        let clip = mode >= 4;
        let draw = !self.is_hidden() && !font.missing && (fill || stroke || clip);
        for g in &glyphs {
            if draw {
                self.draw_glyph(&font, slot, g, &ts, fill, stroke, clip, frame);
            }
            self.advance(g, &ts);
        }
    }

    fn advance(&mut self, g: &Glyph, ts: &TextState) {
        let spacing = ts.char_spacing + if g.is_space { ts.word_spacing } else { 0.0 };
        self.text.tm = match g.vertical {
            Some((w1y, _, _)) => self.text.tm.pre_translate(0.0, w1y * ts.size + spacing),
            None => self
                .text
                .tm
                .pre_translate((g.width * ts.size + spacing) * ts.h_scale, 0.0),
        };
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_glyph(
        &mut self,
        font: &Arc<LoadedFont>,
        slot: usize,
        g: &Glyph,
        ts: &TextState,
        fill: bool,
        stroke: bool,
        clip: bool,
        frame: Frame<'a>,
    ) {
        // Text space → user space for this glyph.
        let mut text_to_user = self.text.tm;
        if let Some((_, vx, vy)) = g.vertical {
            text_to_user = text_to_user.pre_translate(-vx * ts.size, -vy * ts.size);
            text_to_user = text_to_user.pre_concat(Transform::from_row(
                ts.size, 0.0, 0.0, ts.size, 0.0, ts.rise,
            ));
        } else {
            text_to_user = text_to_user.pre_concat(Transform::from_row(
                ts.size * ts.h_scale,
                0.0,
                0.0,
                ts.size,
                0.0,
                ts.rise,
            ));
        }
        let glyph_to_user = text_to_user.pre_concat(font.font_matrix);

        if font.is_type3() {
            if let Some(name) = &g.proc_name {
                self.draw_type3_glyph(slot, name, glyph_to_user, frame);
            }
            return;
        }
        let Some(gid) = g.gid else {
            return;
        };
        let Some(path) = font.glyph_path(gid) else {
            return;
        };
        let Some(user_path) = (*path).clone().transform(glyph_to_user) else {
            return;
        };
        let ctm = self.gs.ctm;
        if fill {
            if !self.fill_cached_glyph(font, gid, &path, ctm.pre_concat(glyph_to_user)) {
                self.fill_path_with(&user_path, FillRule::Winding, ctm);
            }
            if font.synthetic_bold && !stroke {
                // Embolden a substituted bold font with a thin outline in the
                // fill colour.
                let saved = (
                    self.gs.stroke.clone(),
                    self.gs.stroke_alpha,
                    self.gs.line_width,
                    self.gs.dash.take(),
                );
                self.gs.stroke = self.gs.fill.clone();
                self.gs.stroke_alpha = self.gs.fill_alpha;
                let scale = (self.text.tm.sx * self.text.tm.sy - self.text.tm.kx * self.text.tm.ky)
                    .abs()
                    .sqrt();
                self.gs.line_width = ts.size * scale * 0.04;
                self.stroke_path_with(&user_path, ctm);
                (
                    self.gs.stroke,
                    self.gs.stroke_alpha,
                    self.gs.line_width,
                    self.gs.dash,
                ) = saved;
            }
        }
        if stroke {
            self.stroke_path_with(&user_path, ctm);
        }
        if clip && let Some(device) = user_path.transform(ctm) {
            let pb = self.text.clip.get_or_insert_with(PathBuilder::new);
            pb.push_path(&device);
        }
    }

    fn draw_type3_glyph(
        &mut self,
        slot: usize,
        name: &[u8],
        glyph_to_user: Transform,
        frame: Frame<'a>,
    ) {
        if self.type3_depth >= MAX_TYPE3_DEPTH {
            self.warn(Some("Tj"), "Type3 glyph nesting too deep");
            return;
        }
        let Some(&font_dict) = self.font_dicts.get(slot) else {
            return;
        };
        let res = self.res;
        let Some(proc_obj) = font_dict
            .get(b"CharProcs")
            .ok()
            .and_then(|o| res.dict(o))
            .and_then(|d| d.get(name).ok())
        else {
            return;
        };
        let Some(stream) = res.stream(proc_obj) else {
            return;
        };
        let Some(data) = res.stream_data(stream) else {
            return;
        };
        let resources = match font_dict.get(b"Resources").ok().and_then(|o| res.dict(o)) {
            Some(d) => Resources {
                dict: Some(d),
                parent: frame.resources.dict,
            },
            None => frame.resources,
        };
        self.stack.push(self.gs.clone());
        let depth = self.stack.len();
        self.gs.ctm = self.gs.ctm.pre_concat(glyph_to_user);
        // Glyph procedures start with default text state.
        self.gs.text = TextState::default();
        let saved_text = std::mem::take(&mut self.text);
        self.type3_depth += 1;
        let saved_uncoloured = std::mem::replace(&mut self.uncoloured_glyph, false);
        let base = self.gs.ctm;
        self.run(&data, Frame { resources, base });
        self.uncoloured_glyph = saved_uncoloured;
        self.type3_depth -= 1;
        self.text = saved_text;
        self.stack.truncate(depth);
        if let Some(gs) = self.stack.pop() {
            self.gs = gs;
        }
    }
}

/// Glyph cache key: font, glyph id, the bits of the device matrix's linear
/// part, and the origin's sub-pixel offset.
pub(crate) type GlyphKey = (usize, u32, [u32; 4], u8, u8);

/// A glyph's anti-aliased coverage, placed relative to the pixel that holds
/// its (snapped) origin.
pub(crate) struct GlyphMask {
    left: i32,
    top: i32,
    width: usize,
    coverage: Vec<u8>,
}

/// Glyphs larger than this (in device pixels per side) are filled directly.
const MAX_CACHED_GLYPH: f32 = 160.0;
const MAX_CACHED_GLYPHS: usize = 8192;
/// Sub-pixel steps per pixel for glyph origins. Vertical steps are finer:
/// a line of text shares one baseline, so they cost few extra rasterisations.
const QX: i64 = 8;
const QY: i64 = 16;

impl Renderer<'_> {
    /// Fill a glyph from the coverage cache. Only for plain solid,
    /// source-over, anti-aliased fills; returns `false` when the caller must
    /// fill the outline itself.
    fn fill_cached_glyph(
        &mut self,
        font: &Arc<LoadedFont>,
        gid: u32,
        path: &tiny_skia::Path,
        to_device: Transform,
    ) -> bool {
        if self.is_hidden() {
            return true;
        }
        let super::interp::PaintSrc::Solid(color) = &self.gs.fill else {
            return false;
        };
        let Some([r, g, b]) = *color else {
            return true;
        };
        if !self.anti_alias || self.gs.blend != tiny_skia::BlendMode::SourceOver {
            return false;
        }
        let (ox, oy) = (to_device.tx, to_device.ty);
        if !(ox.is_finite() && oy.is_finite()) || ox.abs() > 1.0e6 || oy.abs() > 1.0e6 {
            return false;
        }
        let (fx, fy) = (
            (ox * QX as f32).round() as i64,
            (oy * QY as f32).round() as i64,
        );
        let (px, py) = (fx.div_euclid(QX), fy.div_euclid(QY));
        let key: GlyphKey = (
            Arc::as_ptr(font) as usize,
            gid,
            [
                to_device.sx.to_bits(),
                to_device.ky.to_bits(),
                to_device.kx.to_bits(),
                to_device.sy.to_bits(),
            ],
            fx.rem_euclid(QX) as u8,
            fy.rem_euclid(QY) as u8,
        );
        let entry = match self.glyph_masks.get(&key) {
            Some(e) => e.clone(),
            None => {
                let e = rasterise_glyph(path, to_device, key.3, key.4).map(Arc::new);
                if self.glyph_masks.len() >= MAX_CACHED_GLYPHS {
                    self.glyph_masks.clear();
                }
                self.glyph_masks.insert(key, e.clone());
                e
            }
        };
        let Some(glyph) = entry else {
            // Too large or degenerate: fall back to a direct fill.
            return false;
        };
        let alpha = self.gs.fill_alpha.clamp(0.0, 1.0);
        let a = (alpha * 255.0 + 0.5) as u32;
        let src = [
            ((r.clamp(0.0, 1.0) * alpha) * 255.0 + 0.5) as u32,
            ((g.clamp(0.0, 1.0) * alpha) * 255.0 + 0.5) as u32,
            ((b.clamp(0.0, 1.0) * alpha) * 255.0 + 0.5) as u32,
            a,
        ];
        let mask = self.mask();
        let (tw, th) = (self.target.width() as i64, self.target.height() as i64);
        let height = glyph.coverage.len() / glyph.width.max(1);
        let x0 = px + glyph.left as i64;
        let y0 = py + glyph.top as i64;
        let data = self.target.data_mut();
        for row in 0..height as i64 {
            let y = y0 + row;
            if y < 0 || y >= th {
                continue;
            }
            let cov_row = &glyph.coverage[row as usize * glyph.width..][..glyph.width];
            for (col, &c) in cov_row.iter().enumerate() {
                if c == 0 {
                    continue;
                }
                let x = x0 + col as i64;
                if x < 0 || x >= tw {
                    continue;
                }
                let i = (y * tw + x) as usize;
                let mut c = c as u32;
                if let Some(m) = &mask {
                    c = div255(c * m.data()[i] as u32);
                    if c == 0 {
                        continue;
                    }
                }
                let px = &mut data[i * 4..i * 4 + 4];
                let inv = 255 - div255(src[3] * c);
                for k in 0..4 {
                    px[k] = (div255(src[k] * c) + div255(px[k] as u32 * inv)).min(255) as u8;
                }
            }
        }
        true
    }
}

fn div255(v: u32) -> u32 {
    (v + 128 + ((v + 128) >> 8)) >> 8
}

/// Rasterise `path` under `to_device` with its origin at the given
/// sub-pixel offset inside pixel (0, 0).
fn rasterise_glyph(
    path: &tiny_skia::Path,
    to_device: Transform,
    qx: u8,
    qy: u8,
) -> Option<GlyphMask> {
    let ts = Transform::from_row(
        to_device.sx,
        to_device.ky,
        to_device.kx,
        to_device.sy,
        qx as f32 / QX as f32,
        qy as f32 / QY as f32,
    );
    let device = path.clone().transform(ts)?;
    let b = device.bounds();
    if b.width() > MAX_CACHED_GLYPH || b.height() > MAX_CACHED_GLYPH {
        return None;
    }
    let left = b.left().floor() as i32 - 1;
    let top = b.top().floor() as i32 - 1;
    let width = (b.right().ceil() as i32 + 1 - left).max(1) as u32;
    let height = (b.bottom().ceil() as i32 + 1 - top).max(1) as u32;
    let coverage = accumulate_coverage(
        &device,
        -left as f32,
        -top as f32,
        width as usize,
        height as usize,
    );
    Some(GlyphMask {
        left,
        top,
        width: width as usize,
        coverage,
    })
}

/// Anti-aliased non-zero coverage of `path` (offset by `dx`, `dy`) in a
/// `w`×`h` grid, by exact signed-area accumulation (the font-rs method):
/// much faster than supersampling for glyph-sized shapes.
fn accumulate_coverage(path: &tiny_skia::Path, dx: f32, dy: f32, w: usize, h: usize) -> Vec<u8> {
    use tiny_skia::PathSegment;
    let stride = w + 2;
    let mut acc = vec![0f32; stride * h + 2];
    let mut line = |a: (f32, f32), b: (f32, f32)| {
        accumulate_line(
            &mut acc,
            stride,
            h,
            (a.0 + dx, a.1 + dy),
            (b.0 + dx, b.1 + dy),
        );
    };
    let (mut start, mut cur) = ((0.0, 0.0), (0.0, 0.0));
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(p) => {
                if cur != start {
                    line(cur, start);
                }
                start = (p.x, p.y);
                cur = start;
            }
            PathSegment::LineTo(p) => {
                line(cur, (p.x, p.y));
                cur = (p.x, p.y);
            }
            PathSegment::QuadTo(c, p) => {
                let (p0, p1, p2) = (cur, (c.x, c.y), (p.x, p.y));
                let n = flatten_steps(p0, p2, &[p1]);
                let mut prev = p0;
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    let q = (
                        u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0,
                        u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1,
                    );
                    line(prev, q);
                    prev = q;
                }
                cur = p2;
            }
            PathSegment::CubicTo(c1, c2, p) => {
                let (p0, p1, p2, p3) = (cur, (c1.x, c1.y), (c2.x, c2.y), (p.x, p.y));
                let n = flatten_steps(p0, p3, &[p1, p2]);
                let mut prev = p0;
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    let q = (
                        a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0,
                        a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1,
                    );
                    line(prev, q);
                    prev = q;
                }
                cur = p3;
            }
            PathSegment::Close => {
                if cur != start {
                    line(cur, start);
                }
                cur = start;
            }
        }
    }
    if cur != start {
        line(cur, start);
    }
    let mut out = Vec::with_capacity(w * h);
    for row in acc.chunks_exact(stride).take(h) {
        let mut sum = 0f32;
        for &v in &row[..w] {
            sum += v;
            out.push((sum.abs().min(1.0) * 255.0 + 0.5) as u8);
        }
    }
    out
}

/// Line segments for a curve from `a` to `b` with control points `ctrl`,
/// keeping the flattening error well under a tenth of a pixel.
fn flatten_steps(a: (f32, f32), b: (f32, f32), ctrl: &[(f32, f32)]) -> usize {
    // Distance of the control points from the chord bounds the deviation.
    let dev = ctrl
        .iter()
        .map(|c| {
            let m = ((a.0 + b.0) / 2.0 - c.0, (a.1 + b.1) / 2.0 - c.1);
            (m.0 * m.0 + m.1 * m.1).sqrt()
        })
        .fold(0.0f32, f32::max);
    ((dev * 10.0).sqrt().ceil() as usize).clamp(1, 64)
}

/// Add the signed area one line contributes to each cell of `acc`
/// (`stride` cells per row; each row's cells sum to zero across it).
fn accumulate_line(acc: &mut [f32], stride: usize, h: usize, p0: (f32, f32), p1: (f32, f32)) {
    if p0.1 == p1.1
        || !(p0.0.is_finite() && p0.1.is_finite() && p1.0.is_finite() && p1.1.is_finite())
    {
        return;
    }
    let (dir, p0, p1) = if p0.1 < p1.1 {
        (1.0, p0, p1)
    } else {
        (-1.0, p1, p0)
    };
    let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
    let y0 = p0.1.max(0.0);
    let y1 = p1.1.min(h as f32);
    if y0 >= y1 {
        return;
    }
    let max_x = (stride - 2) as f32;
    let mut x = p0.0 + (y0 - p0.1) * dxdy;
    for y in (y0 as usize)..(y1.ceil() as usize).min(h) {
        let ls = y * stride;
        let dy = ((y + 1) as f32).min(y1) - (y as f32).max(y0);
        let xnext = x + dxdy * dy;
        let d = dy * dir;
        let (xa, xb) = if x < xnext { (x, xnext) } else { (xnext, x) };
        let (xa, xb) = (xa.clamp(0.0, max_x), xb.clamp(0.0, max_x));
        let xa_floor = xa.floor();
        let xa_i = xa_floor as usize;
        let xb_ceil = xb.ceil();
        let xb_i = xb_ceil as usize;
        if xb_i <= xa_i + 1 {
            let xmf = 0.5 * (xa + xb) - xa_floor;
            acc[ls + xa_i] += d - d * xmf;
            acc[ls + xa_i + 1] += d * xmf;
        } else {
            let s = 1.0 / (xb - xa);
            let xa_f = xa - xa_floor;
            let a0 = 0.5 * s * (1.0 - xa_f) * (1.0 - xa_f);
            let xb_f = xb - xb_ceil + 1.0;
            let am = 0.5 * s * xb_f * xb_f;
            acc[ls + xa_i] += d * a0;
            if xb_i == xa_i + 2 {
                acc[ls + xa_i + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - xa_f);
                acc[ls + xa_i + 1] += d * (a1 - a0);
                for xi in xa_i + 2..xb_i - 1 {
                    acc[ls + xi] += d * s;
                }
                let a2 = a1 + (xb_i - xa_i - 3) as f32 * s;
                acc[ls + xb_i - 1] += d * (1.0 - a2 - am);
            }
            acc[ls + xb_i] += d * am;
        }
        x = xnext;
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::accumulate_coverage;

    #[test]
    fn square_with_half_pixel_edges() {
        // Square from (1.5, 1.5) to (4.5, 4.5) in a 6×6 grid, both windings.
        for flip in [false, true] {
            let mut pb = tiny_skia::PathBuilder::new();
            let pts = [(1.5, 1.5), (4.5, 1.5), (4.5, 4.5), (1.5, 4.5)];
            let order: Vec<_> = if flip {
                pts.iter().rev().collect()
            } else {
                pts.iter().collect()
            };
            pb.move_to(order[0].0, order[0].1);
            for p in &order[1..] {
                pb.line_to(p.0, p.1);
            }
            pb.close();
            let c = accumulate_coverage(&pb.finish().unwrap(), 0.0, 0.0, 6, 6);
            let at = |x: usize, y: usize| c[y * 6 + x];
            assert_eq!(at(2, 2), 255);
            assert_eq!(at(3, 3), 255);
            assert_eq!(at(1, 2), 128);
            assert_eq!(at(2, 4), 128);
            assert_eq!(at(1, 1), 64);
            assert_eq!(at(0, 0), 0);
            assert_eq!(at(5, 3), 0);
        }
    }
}
