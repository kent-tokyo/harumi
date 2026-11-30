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
            self.fill_path_with(&user_path, FillRule::Winding, ctm);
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
            Some(d) => Resources { dict: Some(d) },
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
