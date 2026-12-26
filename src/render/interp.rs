//! Content stream interpreter: graphics state, paths, clipping, colour,
//! patterns, shadings, Form XObjects and transparency groups.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lopdf::{Dictionary, Object, ObjectId, Stream};
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, LineCap, LineJoin, Mask, MaskType, Paint, Path,
    PathBuilder, PathSegment, Pattern, Pixmap, PixmapPaint, Rect, Shader, SpreadMode, Stroke,
    StrokeDash, Transform,
};

use super::color::ColorSpace;
use super::content::{Operation, Operations};
use super::font::LoadedFont;
use super::obj::{Res, Resources, num, num_array, op_num};
use super::shading;
use super::{FontFallbacks, ImageDecoder, RenderCache, RenderWarning};

/// Maximum nesting of Form XObjects, patterns and soft masks.
const MAX_DEPTH: u32 = 24;
/// Cap on the side of an offscreen tiling-pattern cell, in pixels.
const MAX_TILE_SIDE: f32 = 2048.0;
/// Cap on operations executed for one page, to bound hostile input.
const MAX_OPS: usize = 20_000_000;

/// Where fill or stroke paint comes from.
#[derive(Clone)]
pub(crate) enum PaintSrc {
    /// sRGB colour, or `None` for "paint nothing" (`/None` separation).
    Solid(Option<[f32; 3]>),
    /// A shader in device space (shading or tiling pattern).
    Shader(Arc<DeviceShader>),
}

pub(crate) struct DeviceShader {
    pub(crate) kind: ShaderKind,
    /// Pattern space → device space.
    pub(crate) transform: Transform,
}

pub(crate) enum ShaderKind {
    Gradient(Shader<'static>),
    /// A rasterised shading; its pixel space maps to pattern space through
    /// `DeviceShader::transform`, and it is transparent outside.
    Image(Pixmap),
    /// One tiling-pattern cell, repeated; its pixel space maps to pattern
    /// space through `DeviceShader::transform`.
    Tile(Pixmap),
}

#[derive(Clone)]
pub(crate) struct GState {
    pub(crate) ctm: Transform,
    pub(crate) clip: Option<Arc<Mask>>,
    /// Device-space bounds of `clip` (`[x0, y0, x1, y1]`), when clipped.
    pub(crate) clip_bounds: Option<[f32; 4]>,
    pub(crate) soft_mask: Option<Arc<Mask>>,
    pub(crate) fill: PaintSrc,
    pub(crate) stroke: PaintSrc,
    pub(crate) fill_cs: Arc<ColorSpace>,
    pub(crate) stroke_cs: Arc<ColorSpace>,
    pub(crate) line_width: f32,
    pub(crate) line_cap: LineCap,
    pub(crate) line_join: LineJoin,
    pub(crate) miter_limit: f32,
    pub(crate) dash: Option<(Vec<f32>, f32)>,
    pub(crate) fill_alpha: f32,
    pub(crate) stroke_alpha: f32,
    pub(crate) blend: BlendMode,
    pub(crate) text: super::text::TextState,
}

impl GState {
    pub(crate) fn new(ctm: Transform) -> Self {
        Self {
            ctm,
            clip: None,
            clip_bounds: None,
            soft_mask: None,
            fill: PaintSrc::Solid(Some([0.0, 0.0, 0.0])),
            stroke: PaintSrc::Solid(Some([0.0, 0.0, 0.0])),
            fill_cs: Arc::new(ColorSpace::Gray),
            stroke_cs: Arc::new(ColorSpace::Gray),
            line_width: 1.0,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            miter_limit: 10.0,
            dash: None,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            blend: BlendMode::SourceOver,
            text: super::text::TextState::default(),
        }
    }
}

/// Collected, de-duplicated warnings.
#[derive(Default)]
pub(crate) struct Warnings {
    seen: HashSet<(Option<String>, String)>,
    pub(crate) list: Vec<RenderWarning>,
}

impl Warnings {
    pub(crate) fn push(&mut self, operator: Option<&str>, message: impl Into<String>) {
        let message = message.into();
        let key = (operator.map(str::to_owned), message.clone());
        if self.list.len() < 256 && self.seen.insert(key) {
            self.list.push(RenderWarning {
                operator: operator.map(str::to_owned),
                message,
            });
        }
    }
}

/// State of one content stream being executed (page, form, pattern, glyph).
#[derive(Clone, Copy)]
pub(crate) struct Frame<'a> {
    pub(crate) resources: Resources<'a>,
    /// The CTM at the start of this content stream (pattern space parent).
    pub(crate) base: Transform,
}

pub(crate) struct Renderer<'a> {
    pub(crate) res: Res<'a>,
    pub(crate) target: Pixmap,
    pub(crate) anti_alias: bool,
    pub(crate) warnings: Warnings,
    pub(crate) gs: GState,
    pub(crate) stack: Vec<GState>,
    /// `Q` never pops below this depth: the states saved by enclosing
    /// streams (a form's stray `Q` must not undo its caller's `q`).
    stack_floor: usize,
    pub(crate) depth: u32,
    pub(crate) active_forms: Vec<ObjectId>,
    pub(crate) ops: usize,
    path: PathBuilder,
    pending_clip: Option<FillRule>,
    spare_masks: SpareMasks,
    /// Marked-content stack: `true` for sections hidden by optional content.
    marked: Vec<bool>,
    hidden: usize,
    ocg_off: HashSet<ObjectId>,
    pub(crate) text: super::text::TextObject,
    pub(crate) font_cache: HashMap<ObjectId, (Arc<LoadedFont>, usize)>,
    pub(crate) font_dicts: Vec<&'a Dictionary>,
    pub(crate) fonts: &'a FontFallbacks,
    pub(crate) type3_depth: u32,
    /// Inside a Type3 glyph procedure that began with `d1`.
    pub(crate) uncoloured_glyph: bool,
    pub(crate) image_decoder: Option<&'a dyn ImageDecoder>,
    pub(crate) cache: &'a RenderCache,
    /// Reduction a built-in JPEG decode may apply to the current image.
    pub(crate) jpeg_shrink: u32,
    /// Set by image decoding when a grey placeholder should be drawn.
    pub(crate) placeholder: bool,
    /// Rasterised glyph coverage, keyed by font, glyph, device matrix and
    /// quarter-pixel offset (see `text.rs`).
    /// Parsed gradient shadings: pages may paint one thousands of times.
    shadings: HashMap<ShadingKey, shading::ParsedShading>,
    /// Soft masks already rendered, keyed by mask dictionary, CTM and
    /// target size: documents often set the same `/SMask` many times.
    soft_masks: HashMap<(usize, [u32; 6], u32, u32), Arc<Mask>>,
    /// The last clip × soft mask product, with the masks it came from.
    combined_mask: std::cell::RefCell<Option<CombinedMask>>,
    pub(crate) glyph_masks: HashMap<super::text::GlyphKey, Option<Arc<super::text::GlyphMask>>>,
}

/// A shading's object, the bits of its device scale and the resource
/// dictionaries its colour space names are looked up in.
type ShadingKey = (ObjectId, u32, usize, usize);

/// Gradient shadings kept per render.
const MAX_CACHED_SHADINGS: usize = 4096;

fn to_ts(m: &[f32]) -> Transform {
    Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5])
}

/// A clip mask, a soft mask and their product.
type CombinedMask = (Arc<Mask>, Arc<Mask>, Arc<Mask>);

/// Rendered soft masks kept per page (each is one byte per page pixel).
const MAX_CACHED_SOFT_MASKS: usize = 8;

pub(crate) const SYNTAX_ERROR: &str = "content stream syntax error; rest of stream skipped";

/// Parse a content stream; the flag is set when parsing stopped at an error.
pub(crate) fn parse_content(data: &[u8]) -> (Operations, bool) {
    super::content::parse(data)
}

pub(crate) fn matrix_of(res: &Res, dict: &Dictionary) -> Transform {
    dict.get(b"Matrix")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| v.len() == 6)
        .map(|v| to_ts(&v))
        .unwrap_or_default()
}

/// How many device pixels one unit of `t`'s source space spans.
fn transform_scale(t: Transform) -> f32 {
    let det = (t.sx * t.sy - t.kx * t.ky).abs().sqrt();
    if det.is_finite() && det > 0.0 {
        det
    } else {
        1.0
    }
}

/// A parsed shading as a device shader mapped by `transform` (shading
/// space → device space).
fn shader_of(parsed: shading::ParsedShading, transform: Transform) -> DeviceShader {
    match parsed.raster {
        Some(r) => DeviceShader {
            kind: ShaderKind::Image(r.pixmap),
            transform: transform.pre_concat(r.transform),
        },
        None => DeviceShader {
            kind: ShaderKind::Gradient(parsed.shader),
            transform,
        },
    }
}

/// Source-over `src` (premultiplied) onto `dst` at (`x`, `y`), scaled by
/// `alpha` and the device-space `mask`. Transparent source pixels are
/// skipped, which makes compositing a sparse group layer cheap.
fn composite_over(
    dst: &mut Pixmap,
    x: i32,
    y: i32,
    src: tiny_skia::PixmapRef,
    alpha: f32,
    mask: Option<&Mask>,
) {
    let a = (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    if a == 0 {
        return;
    }
    let dw = dst.width() as usize;
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let (x, y) = (x.max(0) as usize, y.max(0) as usize);
    let w = sw.min(dw.saturating_sub(x));
    let h = sh.min((dst.height() as usize).saturating_sub(y));
    let m = mask.map(|m| m.data());
    let sd = src.data();
    let dd = dst.data_mut();
    for row in 0..h {
        let s_row = sd[row * sw * 4..][..w * 4].as_chunks::<4>().0;
        let base = (y + row) * dw + x;
        let d_row = dd[base * 4..(base + w) * 4].as_chunks_mut::<4>().0;
        for (i, (sp, dp)) in s_row.iter().zip(d_row.iter_mut()).enumerate() {
            if sp[3] == 0 {
                continue;
            }
            let mut c = a;
            if let Some(m) = m {
                c = (c * m[base + i] as u32 + 127) / 255;
                if c == 0 {
                    continue;
                }
            }
            if c == 255 && sp[3] == 255 {
                *dp = *sp;
                continue;
            }
            let s = sp.map(|v| (v as u32 * c + 127) / 255);
            let inv = 255 - s[3];
            for k in 0..4 {
                dp[k] = (s[k] + (dp[k] as u32 * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// The device-space rectangle `path` covers under `ctm`, when it is an
/// axis-aligned rectangle there.
fn device_rect(path: &Path, ctm: Transform) -> Option<[f32; 4]> {
    let pts = path.points();
    let mut moves = 0;
    let mut curved = false;
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(_) => moves += 1,
            PathSegment::LineTo(_) | PathSegment::Close => {}
            _ => curved = true,
        }
    }
    if !(4..=5).contains(&pts.len()) || curved || moves != 1 {
        return None;
    }
    let dev: Vec<(f32, f32)> = pts
        .iter()
        .map(|p| {
            let mut q = *p;
            ctm.map_point(&mut q);
            (q.x, q.y)
        })
        .collect();
    let (l, r) = dev
        .iter()
        .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.0), a.1.max(p.0)));
    let (t, b) = dev
        .iter()
        .fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.1), a.1.max(p.1)));
    let on = |v: f32, a: f32, b: f32| (v - a).abs() < 1e-3 || (v - b).abs() < 1e-3;
    let corners = dev.iter().all(|p| on(p.0, l, r) && on(p.1, t, b));
    // All four corners present.
    let distinct = [(l, t), (r, t), (l, b), (r, b)].iter().all(|c| {
        dev.iter()
            .any(|p| (p.0 - c.0).abs() < 1e-3 && (p.1 - c.1).abs() < 1e-3)
    });
    // Four distinct corners, consecutive points sharing an edge.
    let edges = dev
        .windows(2)
        .all(|w| (w[0].0 - w[1].0).abs() < 1e-3 || (w[0].1 - w[1].1).abs() < 1e-3);
    (corners && distinct && edges && r > l && b > t && [l, t, r, b].iter().all(|v| v.is_finite()))
        .then_some([l, t, r, b])
}

/// Page-sized clip masks kept for reuse. A page may set thousands of clips,
/// and zeroing a whole new mask for each costs more than the clip itself.
#[derive(Default)]
struct SpareMasks(Vec<(Arc<Mask>, [usize; 4])>);

/// How many masks to keep.
const MAX_SPARE_MASKS: usize = 4;

impl SpareMasks {
    /// An all-zero `w` × `h` mask that nothing else holds.
    fn take(&mut self, w: u32, h: u32) -> Option<Arc<Mask>> {
        let free = self
            .0
            .iter()
            .position(|(m, _)| Arc::strong_count(m) == 1 && m.width() == w && m.height() == h);
        if let Some(i) = free {
            let (mut mask, [x0, y0, x1, y1]) = self.0.swap_remove(i);
            let data = Arc::get_mut(&mut mask)?.data_mut();
            for y in y0..y1 {
                data[y * w as usize + x0..y * w as usize + x1].fill(0);
            }
            return Some(mask);
        }
        Mask::new(w, h).map(Arc::new)
    }

    /// Remember `mask`, whose non-zero pixels lie within `touched`.
    fn keep(&mut self, mask: &Arc<Mask>, touched: [usize; 4]) {
        if self.0.len() >= MAX_SPARE_MASKS {
            // Make room by dropping one that is free; else keep what there is.
            let Some(i) = self.0.iter().position(|(m, _)| Arc::strong_count(m) == 1) else {
                return;
            };
            self.0.swap_remove(i);
        }
        self.0.push((mask.clone(), touched));
    }
}

/// The pixels (`x0`, `y0`, `x1`, `y1`) of a `w` × `h` mask that filling `path`
/// may touch.
fn touched_rect(path: &Path, ctm: Transform, w: usize, h: usize) -> Option<[usize; 4]> {
    let b = path.clone().transform(ctm).map(|p| p.bounds())?;
    let clamp = |v: f32, hi: usize| (v.max(0.0) as usize).min(hi);
    let (x0, x1) = (
        clamp(b.left().floor() - 1.0, w),
        clamp(b.right().ceil() + 1.0, w),
    );
    let (y0, y1) = (
        clamp(b.top().floor() - 1.0, h),
        clamp(b.bottom().ceil() + 1.0, h),
    );
    Some([x0, y0, x1.max(x0), y1.max(y0)])
}

/// `Mask::intersect_path`, but only blending inside the path's device
/// bounds (everything outside them is cleared): clipping to a small path
/// on a large page then costs little more than the path itself.
fn intersect_mask(
    out: &mut Mask,
    mask: &Mask,
    [x0, y0, x1, y1]: [usize; 4],
    path: &Path,
    rule: FillRule,
    aa: bool,
    ctm: Transform,
) {
    let w = mask.width() as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    // Rasterise the path into a mask of just its bounds.
    let sw = x1 - x0;
    let Some(mut sub) = Mask::new(sw as u32, (y1 - y0) as u32) else {
        return;
    };
    sub.fill_path(
        path,
        rule,
        aa,
        ctm.post_translate(-(x0 as f32), -(y0 as f32)),
    );
    let old = mask.data();
    let data = out.data_mut();
    let sub = sub.data();
    for y in y0..y1 {
        let row = &mut data[y * w + x0..y * w + x1];
        let old_row = &old[y * w + x0..y * w + x1];
        let sub_row = &sub[(y - y0) * sw..(y - y0 + 1) * sw];
        for ((a, &o), &m) in row.iter_mut().zip(old_row).zip(sub_row) {
            let p = u16::from(o) * u16::from(m) + 128;
            *a = ((p + (p >> 8)) >> 8) as u8;
        }
    }
}

fn rect_path(x0: f32, y0: f32, x1: f32, y1: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y0);
    pb.line_to(x1, y1);
    pb.line_to(x0, y1);
    pb.close();
    pb.finish()
}

fn blend_mode(name: &[u8]) -> BlendMode {
    match name {
        b"Multiply" => BlendMode::Multiply,
        b"Screen" => BlendMode::Screen,
        b"Overlay" => BlendMode::Overlay,
        b"Darken" => BlendMode::Darken,
        b"Lighten" => BlendMode::Lighten,
        b"ColorDodge" => BlendMode::ColorDodge,
        b"ColorBurn" => BlendMode::ColorBurn,
        b"HardLight" => BlendMode::HardLight,
        b"SoftLight" => BlendMode::SoftLight,
        b"Difference" => BlendMode::Difference,
        b"Exclusion" => BlendMode::Exclusion,
        b"Hue" => BlendMode::Hue,
        b"Saturation" => BlendMode::Saturation,
        b"Color" => BlendMode::Color,
        b"Luminosity" => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}

/// Multiply two masks (both the size of the target).
fn combine_masks(a: &Mask, b: &Mask) -> Mask {
    let mut out = a.clone();
    for (x, y) in out.data_mut().iter_mut().zip(b.data()) {
        *x = ((*x as u16 * *y as u16 + 127) / 255) as u8;
    }
    out
}

impl<'a> Renderer<'a> {
    pub(crate) fn new(
        res: Res<'a>,
        target: Pixmap,
        ctm: Transform,
        anti_alias: bool,
        fonts: &'a FontFallbacks,
        cache: &'a RenderCache,
    ) -> Self {
        let ocg_off = optional_content_off(&res);
        Self {
            res,
            target,
            anti_alias,
            warnings: Warnings::default(),
            gs: GState::new(ctm),
            stack: Vec::new(),
            stack_floor: 0,
            depth: 0,
            active_forms: Vec::new(),
            ops: 0,
            path: PathBuilder::new(),
            pending_clip: None,
            spare_masks: SpareMasks::default(),
            marked: Vec::new(),
            hidden: 0,
            ocg_off,
            text: Default::default(),
            font_cache: HashMap::new(),
            font_dicts: Vec::new(),
            fonts,
            type3_depth: 0,
            uncoloured_glyph: false,
            image_decoder: None,
            cache,
            jpeg_shrink: 1,
            placeholder: false,
            shadings: HashMap::new(),
            soft_masks: HashMap::new(),
            combined_mask: Default::default(),
            glyph_masks: HashMap::new(),
        }
    }

    pub(crate) fn warn(&mut self, op: Option<&str>, msg: impl Into<String>) {
        self.warnings.push(op, msg);
    }

    /// The mask painting operations must honour (clip × soft mask).
    pub(crate) fn mask(&self) -> Option<Arc<Mask>> {
        match (&self.gs.clip, &self.gs.soft_mask) {
            (None, None) => None,
            (Some(c), None) => Some(c.clone()),
            (None, Some(s)) => Some(s.clone()),
            (Some(c), Some(s)) => {
                let mut cached = self.combined_mask.borrow_mut();
                if let Some((cc, cs, m)) = cached.as_ref()
                    && Arc::ptr_eq(cc, c)
                    && Arc::ptr_eq(cs, s)
                {
                    return Some(m.clone());
                }
                let m = Arc::new(combine_masks(c, s));
                *cached = Some((c.clone(), s.clone(), m.clone()));
                Some(m)
            }
        }
    }

    pub(crate) fn is_hidden(&self) -> bool {
        self.hidden > 0
    }

    /// Drop any graphics state, path and marked content left over from the
    /// previous content stream, and start again at `ctm` (used between the
    /// page content and each annotation appearance).
    pub(crate) fn reset_state(&mut self, ctm: Transform) {
        self.gs = GState::new(ctm);
        self.stack.clear();
        self.path = PathBuilder::new();
        self.pending_clip = None;
        self.marked.clear();
        self.hidden = 0;
        self.text = Default::default();
    }

    /// Build a tiny-skia paint for `src`, expressed relative to `ctm`
    /// (the transform the geometry will be drawn with).
    pub(crate) fn paint_for<'s>(
        &self,
        src: &'s PaintSrc,
        alpha: f32,
        ctm: Transform,
    ) -> Option<Paint<'s>> {
        let shader = match src {
            PaintSrc::Solid(None) => return None,
            PaintSrc::Solid(Some([r, g, b])) => {
                Shader::SolidColor(Color::from_rgba(*r, *g, *b, alpha.clamp(0.0, 1.0))?)
            }
            PaintSrc::Shader(ds) => {
                let mut shader = match &ds.kind {
                    ShaderKind::Gradient(s) => s.clone(),
                    ShaderKind::Tile(p) => Pattern::new(
                        p.as_ref(),
                        SpreadMode::Repeat,
                        FilterQuality::Bilinear,
                        1.0,
                        Transform::identity(),
                    ),
                    ShaderKind::Image(p) => Pattern::new(
                        p.as_ref(),
                        SpreadMode::Pad,
                        FilterQuality::Bilinear,
                        1.0,
                        Transform::identity(),
                    ),
                };
                let rel = ctm.invert()?.pre_concat(ds.transform);
                shader.transform(rel);
                if alpha < 1.0 {
                    shader.apply_opacity(alpha.clamp(0.0, 1.0));
                }
                shader
            }
        };
        Some(Paint {
            shader,
            blend_mode: self.gs.blend,
            anti_alias: self.anti_alias,
            ..Paint::default()
        })
    }

    pub(crate) fn fill_path_with(&mut self, path: &Path, rule: FillRule, ctm: Transform) {
        if self.is_hidden() {
            return;
        }
        let src = self.gs.fill.clone();
        let Some(paint) = self.paint_for(&src, self.gs.fill_alpha, ctm) else {
            return;
        };
        let mask = self.mask();
        // A rectangle reaching past the clip (a page-sized pattern fill
        // under a small clip) is cut to the clip's bounds first, so only
        // pixels that can show are shaded.
        if let Some(cb) = self.gs.clip_bounds
            && let Some(r) = device_rect(path, ctm)
            && (r[0] < cb[0] - 1.0
                || r[1] < cb[1] - 1.0
                || r[2] > cb[2] + 1.0
                || r[3] > cb[3] + 1.0)
        {
            let cut = [
                r[0].max(cb[0].floor() - 1.0),
                r[1].max(cb[1].floor() - 1.0),
                r[2].min(cb[2].ceil() + 1.0),
                r[3].min(cb[3].ceil() + 1.0),
            ];
            if cut[0] < cut[2]
                && cut[1] < cut[3]
                && let Some(rect) = Rect::from_ltrb(cut[0], cut[1], cut[2], cut[3])
            {
                let paint = match self.paint_for(&src, self.gs.fill_alpha, Transform::identity()) {
                    Some(p) => p,
                    None => return,
                };
                self.target
                    .fill_rect(rect, &paint, Transform::identity(), mask.as_deref());
            }
            return;
        }
        self.target
            .fill_path(path, &paint, rule, ctm, mask.as_deref());
    }

    pub(crate) fn stroke_path_with(&mut self, path: &Path, ctm: Transform) {
        if self.is_hidden() {
            return;
        }
        let src = self.gs.stroke.clone();
        let Some(paint) = self.paint_for(&src, self.gs.stroke_alpha, ctm) else {
            return;
        };
        // Like Pdfium and Poppler, never stroke thinner than one device
        // pixel: thin rules stay solid instead of fading to grey.
        let scale = transform_scale(ctm);
        let min_width = if scale > 0.0 { 1.0 / scale } else { 0.0 };
        let mut stroke = Stroke {
            width: self.gs.line_width.max(min_width),
            miter_limit: self.gs.miter_limit.max(1.0),
            line_cap: self.gs.line_cap,
            line_join: self.gs.line_join,
            dash: None,
        };
        if let Some((arr, phase)) = &self.gs.dash {
            let mut arr = arr.clone();
            if arr.len() % 2 == 1 {
                arr.extend_from_within(..);
            }
            stroke.dash = StrokeDash::new(arr, *phase);
        }
        // PDF requires the thinnest visible line for width 0; tiny-skia's
        // hairline mode does exactly that.
        let mask = self.mask();
        self.target
            .stroke_path(path, &paint, &stroke, ctm, mask.as_deref());
    }

    /// Intersect the clip with `path` drawn under `ctm`.
    pub(crate) fn clip_path(&mut self, path: &Path, rule: FillRule, ctm: Transform) {
        // A rectangle around everything the clip lets through (the whole
        // target when there is no clip yet) changes nothing.
        if let Some(r) = device_rect(path, ctm) {
            let cb = match (&self.gs.clip, self.gs.clip_bounds) {
                // Geometrically the clip lies within its bounds, so a
                // rectangle containing them leaves it as it is.
                (Some(_), Some(cb)) => {
                    Some([cb[0] + 0.01, cb[1] + 0.01, cb[2] - 0.01, cb[3] - 0.01])
                }
                (None, _) => Some([
                    0.0,
                    0.0,
                    self.target.width() as f32,
                    self.target.height() as f32,
                ]),
                (Some(_), None) => None,
            };
            if cb.is_some_and(|cb| r[0] <= cb[0] && r[1] <= cb[1] && r[2] >= cb[2] && r[3] >= cb[3])
            {
                return;
            }
        }
        let existing = self.gs.clip.clone();
        let (w, h) = match &existing {
            Some(m) => (m.width(), m.height()),
            None => (self.target.width(), self.target.height()),
        };
        let Some(mut mask) = self.spare_masks.take(w, h) else {
            return;
        };
        let touched = touched_rect(path, ctm, w as usize, h as usize);
        // A spare mask nobody else holds, so this cannot fail.
        let Some(out) = Arc::get_mut(&mut mask) else {
            return;
        };
        match &existing {
            Some(existing) => {
                if let Some(r) = touched {
                    intersect_mask(out, existing, r, path, rule, self.anti_alias, ctm);
                }
            }
            None => out.fill_path(path, rule, self.anti_alias, ctm),
        }
        // A path without bounds may have drawn anywhere.
        let whole = [0, 0, w as usize, h as usize];
        self.spare_masks.keep(&mask, touched.unwrap_or(whole));
        self.gs.clip = Some(mask);
        if let Some(b) = path.clone().transform(ctm).map(|p| p.bounds()) {
            let new = [b.left(), b.top(), b.right(), b.bottom()];
            self.gs.clip_bounds = Some(match self.gs.clip_bounds {
                Some(o) => [
                    o[0].max(new[0]),
                    o[1].max(new[1]),
                    o[2].min(new[2]),
                    o[3].min(new[3]),
                ],
                None => new,
            });
        }
    }

    /// Clip to an empty region (nothing will paint).
    pub(crate) fn clip_empty(&mut self) {
        if let Some(m) = Mask::new(self.target.width(), self.target.height()) {
            self.gs.clip = Some(Arc::new(m));
            self.gs.clip_bounds = Some([0.0; 4]);
        }
    }

    /// Execute `data` as a content stream.
    pub(crate) fn run(&mut self, data: &[u8], frame: Frame<'a>) {
        let (ops, error) = parse_content(data);
        if error {
            self.warn(None, SYNTAX_ERROR);
        }
        self.run_ops(&ops, frame);
    }

    /// Execute a content stream object, reusing its parsed operations from
    /// the cache when it is an indirect object.
    pub(crate) fn run_stream(&mut self, id: Option<ObjectId>, stream: &Stream, frame: Frame<'a>) {
        let hit = id.and_then(|i| self.cache.ops(i));
        let (ops, error) = match hit {
            Some(hit) => hit,
            None => {
                let Some(data) = self.res.stream_data(stream) else {
                    return;
                };
                let (ops, error) = parse_content(&data);
                let ops = Arc::new(ops);
                if let Some(i) = id {
                    self.cache.insert_ops(i, ops.clone(), error, data.len());
                }
                (ops, error)
            }
        };
        if error {
            self.warn(None, SYNTAX_ERROR);
        }
        self.run_ops(&ops, frame);
    }

    pub(crate) fn run_ops(&mut self, ops: &Operations, frame: Frame<'a>) {
        let stack_base = self.stack.len();
        let saved_floor = std::mem::replace(&mut self.stack_floor, stack_base);
        let marked_base = self.marked.len();
        for op in ops.iter() {
            self.ops += 1;
            if self.ops > MAX_OPS {
                self.warn(None, "operation limit reached; page truncated");
                break;
            }
            self.exec(&op, frame);
        }
        // Unbalanced q inside a stream must not leak into the caller.
        while self.stack.len() > stack_base {
            if let Some(gs) = self.stack.pop() {
                self.gs = gs;
            }
        }
        self.stack_floor = saved_floor;
        while self.marked.len() > marked_base {
            if self.marked.pop() == Some(true) {
                self.hidden -= 1;
            }
        }
        self.path = PathBuilder::new();
        self.pending_clip = None;
    }

    fn nums<const N: usize>(&mut self, op: &Operation) -> Option<[f32; N]> {
        let operands = &op.operands;
        if operands.len() < N {
            self.warn(Some(op.operator), "missing operands");
            return None;
        }
        let start = operands.len() - N;
        let mut out = [0.0f32; N];
        for (i, o) in operands[start..].iter().enumerate() {
            match op_num(o) {
                Some(v) if v.is_finite() => out[i] = v,
                _ => {
                    self.warn(Some(op.operator), "non-numeric operand");
                    return None;
                }
            }
        }
        Some(out)
    }

    fn all_nums(op: &Operation) -> Vec<f32> {
        op.operands.iter().filter_map(op_num).collect()
    }

    fn finish_path(&mut self, fill: Option<FillRule>, stroke: bool, close: bool) {
        if close {
            self.path.close();
        }
        let pb = std::mem::take(&mut self.path);
        let clip = self.pending_clip.take();
        let Some(path) = pb.finish() else {
            if clip.is_some() {
                // Clipping to an empty path leaves nothing visible.
                self.clip_empty();
            }
            return;
        };
        let ctm = self.gs.ctm;
        if let Some(rule) = fill {
            self.fill_path_with(&path, rule, ctm);
        }
        if stroke {
            self.stroke_path_with(&path, ctm);
        }
        if let Some(rule) = clip {
            self.clip_path(&path, rule, ctm);
        }
    }

    fn set_color(&mut self, op: &Operation, stroke: bool, frame: Frame<'a>) {
        let cs = if stroke {
            self.gs.stroke_cs.clone()
        } else {
            self.gs.fill_cs.clone()
        };
        let src = if let ColorSpace::Pattern { base } = cs.as_ref() {
            let Some(name) = op.operands.last().and_then(|o| o.as_name().ok()) else {
                self.warn(Some(op.operator), "pattern colour without a pattern name");
                return;
            };
            let comps = Self::all_nums(op);
            let tint = base
                .as_ref()
                .and_then(|b| b.to_rgb(&comps))
                .unwrap_or([0.0, 0.0, 0.0]);
            match frame.resources.lookup(&self.res, b"Pattern", name) {
                Some(obj) => self.pattern_paint(obj, frame, tint),
                None => {
                    self.warn(Some(op.operator), "unknown pattern resource");
                    PaintSrc::Solid(Some([0.5, 0.5, 0.5]))
                }
            }
        } else {
            let comps = Self::all_nums(op);
            PaintSrc::Solid(cs.to_rgb(&comps))
        };
        if stroke {
            self.gs.stroke = src;
        } else {
            self.gs.fill = src;
        }
    }

    fn set_colorspace(&mut self, op: &Operation, stroke: bool, frame: Frame<'a>) {
        let Some(obj) = op.operands.first() else {
            return;
        };
        let cs = match ColorSpace::parse(&self.res, &frame.resources, obj) {
            Some(cs) => cs,
            None => {
                self.warn(
                    Some(op.operator),
                    "unsupported colour space; using DeviceGray",
                );
                ColorSpace::Gray
            }
        };
        let initial = cs.initial();
        let paint = if matches!(cs, ColorSpace::Pattern { .. }) {
            PaintSrc::Solid(Some([0.0, 0.0, 0.0]))
        } else {
            PaintSrc::Solid(cs.to_rgb(&initial))
        };
        if stroke {
            self.gs.stroke_cs = Arc::new(cs);
            self.gs.stroke = paint;
        } else {
            self.gs.fill_cs = Arc::new(cs);
            self.gs.fill = paint;
        }
    }

    fn set_device(&mut self, op: &Operation, stroke: bool, cs: ColorSpace) {
        let comps = Self::all_nums(op);
        let rgb = cs.to_rgb(&comps);
        if stroke {
            self.gs.stroke_cs = Arc::new(cs);
            self.gs.stroke = PaintSrc::Solid(rgb);
        } else {
            self.gs.fill_cs = Arc::new(cs);
            self.gs.fill = PaintSrc::Solid(rgb);
        }
    }

    fn exec(&mut self, op: &Operation, frame: Frame<'a>) {
        let o = op.operator;
        match o {
            // --- graphics state ---
            "q" => {
                if self.stack.len() < 256 {
                    self.stack.push(self.gs.clone());
                } else {
                    self.warn(Some(o), "graphics state stack too deep");
                }
            }
            "Q" => {
                if self.stack.len() > self.stack_floor
                    && let Some(gs) = self.stack.pop()
                {
                    self.gs = gs;
                }
            }
            "cm" => {
                if let Some(m) = self.nums::<6>(op) {
                    self.gs.ctm = self.gs.ctm.pre_concat(to_ts(&m));
                }
            }
            "w" => {
                if let Some([w]) = self.nums::<1>(op) {
                    self.gs.line_width = w;
                }
            }
            "J" => {
                if let Some([c]) = self.nums::<1>(op) {
                    self.gs.line_cap = match c as i32 {
                        1 => LineCap::Round,
                        2 => LineCap::Square,
                        _ => LineCap::Butt,
                    };
                }
            }
            "j" => {
                if let Some([j]) = self.nums::<1>(op) {
                    self.gs.line_join = match j as i32 {
                        1 => LineJoin::Round,
                        2 => LineJoin::Bevel,
                        _ => LineJoin::Miter,
                    };
                }
            }
            "M" => {
                if let Some([m]) = self.nums::<1>(op) {
                    self.gs.miter_limit = m;
                }
            }
            "d" => {
                let arr = op
                    .operands
                    .first()
                    .and_then(|o| o.as_array().ok())
                    .map(|a| a.iter().filter_map(op_num).collect::<Vec<_>>())
                    .unwrap_or_default();
                let phase = op.operands.get(1).and_then(op_num).unwrap_or(0.0);
                self.gs.dash = if arr.is_empty() || arr.iter().all(|v| *v <= 0.0) {
                    None
                } else {
                    Some((arr.iter().map(|v| v.max(0.0)).collect(), phase))
                };
            }
            "ri" | "i" => {}
            "gs" => {
                if let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) {
                    match frame.resources.lookup(&self.res, b"ExtGState", name) {
                        Some(obj) => self.ext_gstate(obj, frame),
                        None => self.warn(Some(o), "unknown ExtGState resource"),
                    }
                }
            }
            // --- path construction ---
            "m" => {
                if let Some([x, y]) = self.nums::<2>(op) {
                    self.path.move_to(x, y);
                }
            }
            "l" => {
                if let Some([x, y]) = self.nums::<2>(op) {
                    self.path.line_to(x, y);
                }
            }
            "c" => {
                if let Some([x1, y1, x2, y2, x3, y3]) = self.nums::<6>(op) {
                    self.path.cubic_to(x1, y1, x2, y2, x3, y3);
                }
            }
            "v" => {
                if let Some([x2, y2, x3, y3]) = self.nums::<4>(op) {
                    let p = self.path.last_point().unwrap_or_default();
                    self.path.cubic_to(p.x, p.y, x2, y2, x3, y3);
                }
            }
            "y" => {
                if let Some([x1, y1, x3, y3]) = self.nums::<4>(op) {
                    self.path.cubic_to(x1, y1, x3, y3, x3, y3);
                }
            }
            "h" => self.path.close(),
            "re" => {
                if let Some([x, y, w, h]) = self.nums::<4>(op) {
                    self.path.move_to(x, y);
                    self.path.line_to(x + w, y);
                    self.path.line_to(x + w, y + h);
                    self.path.line_to(x, y + h);
                    self.path.close();
                }
            }
            // --- path painting ---
            "S" => self.finish_path(None, true, false),
            "s" => self.finish_path(None, true, true),
            "f" | "F" => self.finish_path(Some(FillRule::Winding), false, false),
            "f*" => self.finish_path(Some(FillRule::EvenOdd), false, false),
            "B" => self.finish_path(Some(FillRule::Winding), true, false),
            "B*" => self.finish_path(Some(FillRule::EvenOdd), true, false),
            "b" => self.finish_path(Some(FillRule::Winding), true, true),
            "b*" => self.finish_path(Some(FillRule::EvenOdd), true, true),
            "n" => self.finish_path(None, false, false),
            "W" => self.pending_clip = Some(FillRule::Winding),
            "W*" => self.pending_clip = Some(FillRule::EvenOdd),
            // --- colour ---
            // A `d1` glyph is a shape painted in the text's colour: its own
            // colour operators are ignored.
            "g" | "G" | "rg" | "RG" | "k" | "K" | "cs" | "CS" | "sc" | "scn" | "SC" | "SCN"
                if self.uncoloured_glyph => {}
            "g" => self.set_device(op, false, ColorSpace::Gray),
            "G" => self.set_device(op, true, ColorSpace::Gray),
            "rg" => self.set_device(op, false, ColorSpace::Rgb),
            "RG" => self.set_device(op, true, ColorSpace::Rgb),
            "k" => self.set_device(op, false, ColorSpace::Cmyk),
            "K" => self.set_device(op, true, ColorSpace::Cmyk),
            "cs" => self.set_colorspace(op, false, frame),
            "CS" => self.set_colorspace(op, true, frame),
            "sc" | "scn" => self.set_color(op, false, frame),
            "SC" | "SCN" => self.set_color(op, true, frame),
            // --- shading, XObjects, inline images ---
            "sh" => {
                if let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) {
                    match frame.resources.lookup(&self.res, b"Shading", name) {
                        Some(obj) => self.paint_shading(obj, frame),
                        None => self.warn(Some(o), "unknown shading resource"),
                    }
                }
            }
            "Do" => {
                if let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) {
                    match frame.resources.lookup(&self.res, b"XObject", name) {
                        Some(obj) => self.do_xobject(obj, frame),
                        None => self.warn(Some(o), "unknown XObject resource"),
                    }
                }
            }
            "BI" => {
                if let Some(Object::Stream(s)) = op.operands.first() {
                    self.draw_inline_image(s, frame);
                }
            }
            // --- text ---
            "BT" | "ET" | "Tc" | "Tw" | "Tz" | "TL" | "Tf" | "Tr" | "Ts" | "Td" | "TD" | "Tm"
            | "T*" | "Tj" | "TJ" | "'" | "\"" => self.text_op(op, frame),
            "d0" | "d1" => self.glyph_metrics_op(op),
            // --- marked content and compatibility ---
            "BMC" => self.marked.push(false),
            "BDC" => {
                let hidden = self.marked_content_hidden(op, frame);
                if hidden {
                    self.hidden += 1;
                }
                self.marked.push(hidden);
            }
            "EMC" => {
                if self.marked.pop() == Some(true) {
                    self.hidden -= 1;
                }
            }
            "MP" | "DP" | "BX" | "EX" => {}
            other => self.warn(Some(other), "unsupported operator ignored"),
        }
    }

    fn marked_content_hidden(&self, op: &Operation, frame: Frame<'a>) -> bool {
        if self.ocg_off.is_empty() {
            return false;
        }
        let is_oc = op.operands.first().and_then(|o| o.as_name().ok()) == Some(b"OC");
        if !is_oc {
            return false;
        }
        let Some(props) = op.operands.get(1) else {
            return false;
        };
        let target = match props {
            Object::Name(n) => frame.resources.lookup(&self.res, b"Properties", n),
            other => Some(other),
        };
        target.is_some_and(|t| self.oc_hidden(t))
    }

    /// Whether an optional-content group or membership dictionary is off.
    pub(crate) fn oc_hidden(&self, obj: &Object) -> bool {
        if self.ocg_off.is_empty() {
            return false;
        }
        if let Object::Reference(id) = obj
            && self.ocg_off.contains(id)
        {
            return true;
        }
        let Some(dict) = self.res.dict(obj) else {
            return false;
        };
        if self.res.name(dict.get(b"Type").unwrap_or(&Object::Null)) != Some(b"OCMD") {
            return false;
        }
        // A visibility expression takes precedence over /OCGs and /P.
        if let Some(visible) = dict.get(b"VE").ok().and_then(|ve| self.ve_visible(ve, 0)) {
            return !visible;
        }
        let ids: Vec<ObjectId> = match dict.get(b"OCGs").ok() {
            Some(Object::Reference(id)) => vec![*id],
            Some(Object::Array(a)) => a.iter().filter_map(|o| o.as_reference().ok()).collect(),
            _ => return false,
        };
        if ids.is_empty() {
            return false;
        }
        let policy = dict
            .get(b"P")
            .ok()
            .and_then(|o| self.res.name(o))
            .unwrap_or(b"AnyOn");
        let on = |id: &ObjectId| !self.ocg_off.contains(id);
        let visible = match policy {
            b"AllOn" => ids.iter().all(on),
            b"AnyOff" => ids.iter().any(|i| !on(i)),
            b"AllOff" => ids.iter().all(|i| !on(i)),
            _ => ids.iter().any(on),
        };
        !visible
    }

    /// Evaluate an optional-content visibility expression
    /// (`[/And|/Or|/Not operand ...]`, operands being OCGs or expressions).
    fn ve_visible(&self, obj: &Object, depth: usize) -> Option<bool> {
        if depth > 32 {
            return None;
        }
        if let Object::Reference(id) = obj
            && !matches!(self.res.resolve(obj), Some(Object::Array(_)))
        {
            return Some(!self.ocg_off.contains(id));
        }
        let items = self.res.resolve(obj)?.as_array().ok()?;
        let op = self.res.name(items.first()?)?;
        let mut vals = items[1..]
            .iter()
            .filter_map(|o| self.ve_visible(o, depth + 1));
        match op {
            b"And" => Some(vals.all(|v| v)),
            b"Or" => Some(vals.any(|v| v)),
            b"Not" => vals.next().map(|v| !v),
            _ => None,
        }
    }

    fn ext_gstate(&mut self, obj: &'a Object, frame: Frame<'a>) {
        let Some(dict) = self.res.dict(obj) else {
            return;
        };
        let res = self.res;
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"LW" => {
                    if let Some(v) = num(&res, value) {
                        self.gs.line_width = v;
                    }
                }
                b"LC" => {
                    if let Some(v) = res.int(value) {
                        self.gs.line_cap = match v {
                            1 => LineCap::Round,
                            2 => LineCap::Square,
                            _ => LineCap::Butt,
                        };
                    }
                }
                b"LJ" => {
                    if let Some(v) = res.int(value) {
                        self.gs.line_join = match v {
                            1 => LineJoin::Round,
                            2 => LineJoin::Bevel,
                            _ => LineJoin::Miter,
                        };
                    }
                }
                b"ML" => {
                    if let Some(v) = num(&res, value) {
                        self.gs.miter_limit = v;
                    }
                }
                b"D" => {
                    if let Some(arr) = res.resolve(value).and_then(|o| o.as_array().ok())
                        && let Some(d) = arr.first().and_then(|o| num_array(&res, o))
                    {
                        let phase = arr.get(1).and_then(|o| num(&res, o)).unwrap_or(0.0);
                        self.gs.dash = if d.is_empty() || d.iter().all(|v| *v <= 0.0) {
                            None
                        } else {
                            Some((d, phase))
                        };
                    }
                }
                b"CA" => {
                    if let Some(v) = num(&res, value) {
                        self.gs.stroke_alpha = v.clamp(0.0, 1.0);
                    }
                }
                b"ca" => {
                    if let Some(v) = num(&res, value) {
                        self.gs.fill_alpha = v.clamp(0.0, 1.0);
                    }
                }
                b"BM" => {
                    let name = match res.resolve(value) {
                        Some(Object::Name(n)) => Some(n.as_slice()),
                        Some(Object::Array(a)) => a.first().and_then(|o| res.name(o)),
                        _ => None,
                    };
                    if let Some(n) = name {
                        self.gs.blend = blend_mode(n);
                    }
                }
                b"SMask" => self.set_soft_mask(value, frame),
                b"Font" => self.ext_gstate_font(value),
                _ => {}
            }
        }
    }

    fn set_soft_mask(&mut self, value: &'a Object, frame: Frame<'a>) {
        let res = self.res;
        let Some(resolved) = res.resolve(value) else {
            return;
        };
        if let Object::Name(n) = resolved {
            if n.as_slice() == b"None" {
                self.gs.soft_mask = None;
            }
            return;
        }
        let Some(dict) = res.dict(resolved) else {
            return;
        };
        let luminosity = dict.get(b"S").ok().and_then(|o| res.name(o)) != Some(b"Alpha");
        let Some(group_obj) = dict.get(b"G").ok() else {
            return;
        };
        let backdrop = dict
            .get(b"BC")
            .ok()
            .and_then(|o| num_array(&res, o))
            .unwrap_or_default();
        if self.depth >= MAX_DEPTH {
            self.warn(Some("gs"), "soft mask nesting too deep");
            return;
        }
        let ctm = self.gs.ctm;
        let key = (
            dict as *const Dictionary as usize,
            [ctm.sx, ctm.ky, ctm.kx, ctm.sy, ctm.tx, ctm.ty].map(f32::to_bits),
            self.target.width(),
            self.target.height(),
        );
        if let Some(mask) = self.soft_masks.get(&key) {
            self.gs.soft_mask = Some(mask.clone());
            return;
        }
        // Only the group's /BBox can differ from the backdrop: draw it into
        // a layer of just that area.
        let (tw, th) = (self.target.width(), self.target.height());
        let region = res
            .stream(group_obj)
            .and_then(|st| {
                let b = st
                    .dict
                    .get(b"BBox")
                    .ok()
                    .and_then(|o| num_array(&res, o))
                    .filter(|v| v.len() == 4)?;
                let m = ctm.pre_concat(matrix_of(&res, &st.dict));
                let r = rect_path(b[0], b[1], b[2], b[3])?.transform(m)?.bounds();
                let x0 = (r.left().floor() - 1.0).max(0.0);
                let y0 = (r.top().floor() - 1.0).max(0.0);
                let x1 = (r.right().ceil() + 1.0).min(tw as f32);
                let y1 = (r.bottom().ceil() + 1.0).min(th as f32);
                Some(if x1 > x0 && y1 > y0 {
                    [x0 as u32, y0 as u32, x1 as u32, y1 as u32]
                } else {
                    [0, 0, 1, 1]
                })
            })
            .unwrap_or([0, 0, tw, th]);
        let Some(mut layer) = Pixmap::new(region[2] - region[0], region[3] - region[1]) else {
            return;
        };
        let mut backdrop_color = None;
        if luminosity {
            // The backdrop colour (default black) fills the area outside the
            // group; it is given in the group's colour space.
            let group_cs = res
                .stream(group_obj)
                .and_then(|s| s.dict.get(b"Group").ok())
                .and_then(|g| res.dict(g))
                .and_then(|g| g.get(b"CS").ok())
                .and_then(|cs| ColorSpace::parse(&res, &frame.resources, cs))
                .unwrap_or_else(|| ColorSpace::device_for(backdrop.len()));
            // Without /BC every component is 0, as Pdfium and Poppler read
            // it: black for grey and RGB groups, white for CMYK ones.
            let backdrop = if backdrop.is_empty() {
                vec![0.0; group_cs.n_comps().max(1)]
            } else {
                backdrop
            };
            let [r, g, b] = group_cs.to_rgb(&backdrop).unwrap_or([0.0, 0.0, 0.0]);
            backdrop_color = Color::from_rgba(r, g, b, 1.0);
            if let Some(c) = backdrop_color {
                layer.fill(c);
            }
        }
        let saved_target = std::mem::replace(&mut self.target, layer);
        let saved_gs = self.gs.clone();
        let saved_stack = std::mem::take(&mut self.stack);
        // The mask group is drawn with a fresh graphics state, except the CTM.
        let mut fresh = GState::new(
            self.gs
                .ctm
                .post_translate(-(region[0] as f32), -(region[1] as f32)),
        );
        fresh.text = self.gs.text.clone();
        self.gs = fresh;
        let saved_text = std::mem::take(&mut self.text);
        self.depth += 1;
        self.draw_form(group_obj, frame, true);
        self.depth -= 1;
        self.text = saved_text;
        self.gs = saved_gs;
        self.stack = saved_stack;
        let layer = std::mem::replace(&mut self.target, saved_target);
        let kind = if luminosity {
            MaskType::Luminance
        } else {
            MaskType::Alpha
        };
        let mut mask = if [layer.width(), layer.height()] == [tw, th] {
            Mask::from_pixmap(layer.as_ref(), kind)
        } else {
            // Outside the layer the mask takes the backdrop's value.
            let sub = Mask::from_pixmap(layer.as_ref(), kind);
            let outside = match (luminosity, layer.pixel(0, 0)) {
                (true, Some(_)) => {
                    let mut probe = Pixmap::new(1, 1).expect("1x1 pixmap");
                    if let Some(c) = backdrop_color {
                        probe.fill(c);
                    }
                    Mask::from_pixmap(probe.as_ref(), kind).data()[0]
                }
                _ => 0,
            };
            let Some(mut full) = Mask::new(tw, th) else {
                return;
            };
            let data = full.data_mut();
            if outside != 0 {
                data.fill(outside);
            }
            let w = layer.width() as usize;
            for (y, row) in sub.data().chunks_exact(w).enumerate() {
                let start = (region[1] as usize + y) * tw as usize + region[0] as usize;
                data[start..start + w].copy_from_slice(row);
            }
            full
        };
        // Transfer function (/TR) applied to the mask values.
        if let Some(tr) = dict
            .get(b"TR")
            .ok()
            .filter(|o| res.name(o) != Some(b"Identity"))
            .and_then(|o| super::function::Function::parse(&res, o))
        {
            let lut: Vec<u8> = (0..=255u8)
                .map(|v| {
                    let out = tr.eval(&[f32::from(v) / 255.0]);
                    let y = out.first().copied().unwrap_or(f32::from(v) / 255.0);
                    (y.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
                })
                .collect();
            for v in mask.data_mut() {
                *v = lut[usize::from(*v)];
            }
        }
        let mask = Arc::new(mask);
        if self.soft_masks.len() >= MAX_CACHED_SOFT_MASKS {
            self.soft_masks.clear();
        }
        self.soft_masks.insert(key, mask.clone());
        self.gs.soft_mask = Some(mask);
    }

    /// [`shading::parse`] with the gradients of indirect objects kept.
    fn shading(
        &mut self,
        obj: &Object,
        resources: &Resources<'a>,
        scale: f32,
    ) -> Option<shading::ParsedShading> {
        let address = |d: Option<&Dictionary>| d.map_or(0, |d| std::ptr::from_ref(d) as usize);
        let key = obj.as_reference().ok().map(|id| {
            let (dict, parent) = (address(resources.dict), address(resources.parent));
            (id, scale.to_bits(), dict, parent)
        });
        if let Some(cached) = key.and_then(|k| self.shadings.get(&k)) {
            return Some(cached.gradient_copy());
        }
        let parsed = shading::parse(&self.res, resources, obj, 1.0, scale)?;
        if let Some(key) = key
            && parsed.raster.is_none()
            && self.shadings.len() < MAX_CACHED_SHADINGS
        {
            self.shadings.insert(key, parsed.gradient_copy());
        }
        Some(parsed)
    }

    fn pattern_paint(&mut self, obj: &'a Object, frame: Frame<'a>, tint: [f32; 3]) -> PaintSrc {
        let res = self.res;
        let Some(dict) = res.dict(obj) else {
            return PaintSrc::Solid(Some([0.5, 0.5, 0.5]));
        };
        let kind = dict.get(b"PatternType").ok().and_then(|o| res.int(o));
        let transform = frame.base.pre_concat(matrix_of(&res, dict));
        match kind {
            Some(2) => {
                let Some(sh_obj) = dict.get(b"Shading").ok() else {
                    return PaintSrc::Solid(Some([0.5, 0.5, 0.5]));
                };
                match self.shading(sh_obj, &frame.resources, transform_scale(transform)) {
                    Some(parsed) => {
                        if parsed.approximate {
                            self.warn(
                                Some("scn"),
                                "mesh/function shading approximated by a solid colour",
                            );
                        }
                        PaintSrc::Shader(Arc::new(shader_of(parsed, transform)))
                    }
                    None => {
                        self.warn(Some("scn"), "unsupported shading pattern");
                        PaintSrc::Solid(Some([0.5, 0.5, 0.5]))
                    }
                }
            }
            Some(1) => self.tiling_pattern(obj, transform, frame, tint),
            _ => {
                self.warn(Some("scn"), "unknown pattern type");
                PaintSrc::Solid(Some([0.5, 0.5, 0.5]))
            }
        }
    }

    fn tiling_pattern(
        &mut self,
        obj: &'a Object,
        transform: Transform,
        frame: Frame<'a>,
        tint: [f32; 3],
    ) -> PaintSrc {
        let res = self.res;
        let fallback = PaintSrc::Solid(Some([0.5, 0.5, 0.5]));
        let Some(stream) = res.stream(obj) else {
            return fallback;
        };
        let dict = &stream.dict;
        let bbox = dict
            .get(b"BBox")
            .ok()
            .and_then(|o| num_array(&res, o))
            .filter(|v| v.len() == 4);
        let xstep = dict.get(b"XStep").ok().and_then(|o| num(&res, o));
        let ystep = dict.get(b"YStep").ok().and_then(|o| num(&res, o));
        let (Some(bbox), Some(xstep), Some(ystep)) = (bbox, xstep, ystep) else {
            self.warn(Some("scn"), "malformed tiling pattern");
            return fallback;
        };
        if xstep == 0.0 || ystep == 0.0 || self.depth >= MAX_DEPTH {
            return fallback;
        }
        let uncolored = dict.get(b"PaintType").ok().and_then(|o| res.int(o)) == Some(2);
        // Pixels per pattern unit, from the device transform.
        let det = (transform.sx * transform.sy - transform.kx * transform.ky).abs();
        let mut scale = det.sqrt().max(1e-3);
        let (xs, ys) = (xstep.abs(), ystep.abs());
        let longest = xs.max(ys) * scale;
        if longest > MAX_TILE_SIDE {
            scale *= MAX_TILE_SIDE / longest;
        }
        let w = (xs * scale).ceil().max(1.0) as u32;
        let h = (ys * scale).ceil().max(1.0) as u32;
        let Some(tile) = Pixmap::new(w, h) else {
            return fallback;
        };
        let x0 = bbox[0].min(bbox[2]);
        let y0 = bbox[1].min(bbox[3]);
        // Cell content is drawn with pattern space scaled into tile pixels.
        let sx = w as f32 / xs;
        let sy = h as f32 / ys;
        let cell_ctm = Transform::from_row(sx, 0.0, 0.0, sy, -x0 * sx, -y0 * sy);
        let data = res.stream_data(stream).unwrap_or_default();
        let resources = Resources {
            dict: dict.get(b"Resources").ok().and_then(|o| res.dict(o)),
            parent: frame.resources.dict,
        };
        let resources = if resources.dict.is_some() {
            resources
        } else {
            frame.resources
        };

        let saved_target = std::mem::replace(&mut self.target, tile);
        let saved_gs = std::mem::replace(&mut self.gs, GState::new(cell_ctm));
        let saved_stack = std::mem::take(&mut self.stack);
        let saved_hidden = std::mem::replace(&mut self.hidden, 0);
        // `scn` may come between building a path and painting it: keep the
        // caller's pending path out of the cell.
        let saved_path = std::mem::replace(&mut self.path, PathBuilder::new());
        let saved_clip = self.pending_clip.take();
        if uncolored {
            self.gs.fill = PaintSrc::Solid(Some(tint));
            self.gs.stroke = PaintSrc::Solid(Some(tint));
        }
        if let Some(p) = rect_path(bbox[0], bbox[1], bbox[2], bbox[3]) {
            self.clip_path(&p, FillRule::Winding, cell_ctm);
        }
        let saved_text = std::mem::take(&mut self.text);
        self.depth += 1;
        self.run(
            &data,
            Frame {
                resources,
                base: cell_ctm,
            },
        );
        self.depth -= 1;
        self.text = saved_text;
        self.path = saved_path;
        self.pending_clip = saved_clip;
        self.hidden = saved_hidden;
        self.stack = saved_stack;
        self.gs = saved_gs;
        let tile = std::mem::replace(&mut self.target, saved_target);
        // Tile pixels → pattern space → device.
        let tile_to_pattern = Transform::from_row(1.0 / sx, 0.0, 0.0, 1.0 / sy, x0, y0);
        PaintSrc::Shader(Arc::new(DeviceShader {
            kind: ShaderKind::Tile(tile),
            transform: transform.pre_concat(tile_to_pattern),
        }))
    }

    fn paint_shading(&mut self, obj: &Object, frame: Frame<'a>) {
        if self.is_hidden() {
            return;
        }
        let ctm = self.gs.ctm;
        let Some(parsed) = self.shading(obj, &frame.resources, transform_scale(ctm)) else {
            self.warn(Some("sh"), "unsupported shading");
            return;
        };
        if parsed.approximate {
            self.warn(
                Some("sh"),
                "mesh/function shading approximated by a solid colour",
            );
        }
        let bbox = parsed.bbox;
        let src = PaintSrc::Shader(Arc::new(shader_of(parsed, ctm)));
        let Some(paint) = self.paint_for(&src, self.gs.fill_alpha, ctm) else {
            return;
        };
        let mask = self.mask();
        let path = match bbox {
            Some(b) => rect_path(b[0], b[1], b[2], b[3]).map(|p| (p, ctm)),
            None => {
                // Cover the whole target (or just the clip's bounds): map the
                // device rectangle back into user space so the path is drawn
                // with the CTM.
                let inv = ctm.invert();
                let (w, h) = (self.target.width() as f32, self.target.height() as f32);
                let [x0, y0, x1, y1] = match self.gs.clip_bounds {
                    Some([x0, y0, x1, y1]) => [
                        (x0.floor() - 1.0).max(0.0),
                        (y0.floor() - 1.0).max(0.0),
                        (x1.ceil() + 1.0).min(w),
                        (y1.ceil() + 1.0).min(h),
                    ],
                    None => [0.0, 0.0, w, h],
                };
                if x1 <= x0 || y1 <= y0 {
                    return;
                }
                inv.and_then(|_| rect_path(x0, y0, x1, y1))
                    .and_then(|p| p.transform(inv?))
                    .map(|p| (p, ctm))
            }
        };
        if let Some((p, ts)) = path {
            self.target
                .fill_path(&p, &paint, FillRule::Winding, ts, mask.as_deref());
        }
    }

    fn do_xobject(&mut self, obj: &'a Object, frame: Frame<'a>) {
        let res = self.res;
        let Some(stream) = res.stream(obj) else {
            self.warn(Some("Do"), "XObject is not a stream");
            return;
        };
        match stream.dict.get(b"Subtype").ok().and_then(|o| res.name(o)) {
            Some(b"Form") => {
                if let Some(oc) = stream.dict.get(b"OC").ok()
                    && self.oc_hidden(oc)
                {
                    return;
                }
                self.draw_form(obj, frame, false);
            }
            Some(b"Image") => {
                if self.is_hidden() {
                    return;
                }
                if let Some(oc) = stream.dict.get(b"OC").ok()
                    && self.oc_hidden(oc)
                {
                    return;
                }
                let id = match obj {
                    Object::Reference(id) => Some(*id),
                    _ => None,
                };
                self.draw_image_xobject(stream, id, frame);
            }
            Some(b"PS") => {}
            _ => self.warn(Some("Do"), "unknown XObject subtype"),
        }
    }

    /// Draw a Form XObject (also used for soft-mask groups).
    pub(crate) fn draw_form(&mut self, obj: &'a Object, frame: Frame<'a>, is_mask: bool) {
        let res = self.res;
        let Some(stream) = res.stream(obj) else {
            return;
        };
        let id = match obj {
            Object::Reference(id) => Some(*id),
            _ => None,
        };
        if self.depth >= MAX_DEPTH || id.is_some_and(|i| self.active_forms.contains(&i)) {
            self.warn(Some("Do"), "Form XObject recursion stopped");
            return;
        }
        let dict = &stream.dict;
        let resources = match dict.get(b"Resources").ok().and_then(|o| res.dict(o)) {
            // Names a form leaves out are looked up in its caller's
            // resources, as Pdfium does.
            Some(d) => Resources {
                dict: Some(d),
                parent: frame.resources.dict,
            },
            None => frame.resources,
        };
        let group = dict.get(b"Group").ok().and_then(|o| res.dict(o));
        // A transparency group with group-level alpha, blending or a soft
        // mask is composited as one layer.
        let needs_layer = !is_mask
            && group.is_some()
            && (self.gs.fill_alpha < 1.0
                || self.gs.blend != BlendMode::SourceOver
                || self.gs.soft_mask.is_some());

        self.stack.push(self.gs.clone());
        let stack_len = self.stack.len();
        self.gs.ctm = self.gs.ctm.pre_concat(matrix_of(&res, dict));
        // Device pixels the form can touch (its BBox), for compositing.
        let mut region: Option<tiny_skia::IntRect> = None;
        if let Some(b) = dict
            .get(b"BBox")
            .ok()
            .and_then(|o| num_array(&res, o))
            .filter(|v| v.len() == 4)
            && let Some(p) = rect_path(b[0], b[1], b[2], b[3])
        {
            let ctm = self.gs.ctm;
            let covers_target = ctm.kx == 0.0 && ctm.ky == 0.0 && {
                let r = p.clone().transform(ctm).map(|d| d.bounds());
                r.is_some_and(|r| {
                    r.left() <= 0.0
                        && r.top() <= 0.0
                        && r.right() >= self.target.width() as f32
                        && r.bottom() >= self.target.height() as f32
                })
            };
            region = p.clone().transform(ctm).and_then(|d| {
                let r = d.bounds();
                let x0 = (r.left().floor() - 1.0).max(0.0) as i32;
                let y0 = (r.top().floor() - 1.0).max(0.0) as i32;
                let x1 = (r.right().ceil() + 1.0).min(self.target.width() as f32) as i32;
                let y1 = (r.bottom().ceil() + 1.0).min(self.target.height() as f32) as i32;
                tiny_skia::IntRect::from_ltrb(x0, y0, x1, y1)
            });
            // Clipping to a box around the whole target changes nothing.
            if !covers_target {
                self.clip_path(&p, FillRule::Winding, ctm);
            }
        }
        let inner = Frame {
            resources,
            base: self.gs.ctm,
        };
        if let Some(i) = id {
            self.active_forms.push(i);
        }
        self.depth += 1;
        if needs_layer {
            let (alpha, blend, smask) =
                (self.gs.fill_alpha, self.gs.blend, self.gs.soft_mask.take());
            self.gs.fill_alpha = 1.0;
            self.gs.stroke_alpha = 1.0;
            self.gs.blend = BlendMode::SourceOver;
            if let Some(layer) = Pixmap::new(self.target.width(), self.target.height()) {
                let saved = std::mem::replace(&mut self.target, layer);
                self.run_stream(id, stream, inner);
                let layer = std::mem::replace(&mut self.target, saved);
                let paint = PixmapPaint {
                    opacity: alpha,
                    blend_mode: blend,
                    quality: FilterQuality::Nearest,
                };
                // Composite only the BBox area within the clip: nothing is
                // drawn outside it.
                let clip = self.gs.clip_bounds.map(|c| {
                    tiny_skia::IntRect::from_ltrb(
                        (c[0].floor() - 1.0).max(0.0) as i32,
                        (c[1].floor() - 1.0).max(0.0) as i32,
                        (c[2].ceil() + 1.0).min(layer.width() as f32) as i32,
                        (c[3].ceil() + 1.0).min(layer.height() as f32) as i32,
                    )
                });
                let full = tiny_skia::IntRect::from_xywh(0, 0, layer.width(), layer.height());
                let visible = match clip {
                    Some(c) => c,
                    None => full,
                };
                let region = region
                    .or(full)
                    .zip(visible)
                    .and_then(|(r, v)| r.intersect(&v));
                if let Some(r) = region {
                    let part = (r.width() < layer.width() || r.height() < layer.height())
                        .then(|| layer.clone_rect(r))
                        .flatten();
                    let (x, y, src) = match &part {
                        Some(p) => (r.x(), r.y(), p.as_ref()),
                        None => (0, 0, layer.as_ref()),
                    };
                    if blend == BlendMode::SourceOver {
                        composite_over(&mut self.target, x, y, src, alpha, smask.as_deref());
                    } else {
                        self.target.draw_pixmap(
                            x,
                            y,
                            src,
                            &paint,
                            Transform::identity(),
                            smask.as_deref(),
                        );
                    }
                }
            }
        } else {
            self.run_stream(id, stream, inner);
        }
        self.depth -= 1;
        if id.is_some() {
            self.active_forms.pop();
        }
        self.stack.truncate(stack_len);
        if let Some(gs) = self.stack.pop() {
            self.gs = gs;
        }
    }
}

/// Object ids of optional-content groups that are off in the default
/// configuration.
fn optional_content_off(res: &Res) -> HashSet<ObjectId> {
    let mut off = HashSet::new();
    let Some(root) = res.doc.trailer.get(b"Root").ok().and_then(|o| res.dict(o)) else {
        return off;
    };
    let Some(d) = root
        .get(b"OCProperties")
        .ok()
        .and_then(|o| res.dict(o))
        .and_then(|p| p.get(b"D").ok())
        .and_then(|o| res.dict(o))
    else {
        return off;
    };
    let base_off = d.get(b"BaseState").ok().and_then(|o| res.name(o)) == Some(b"OFF");
    let list = |key: &[u8]| -> Vec<ObjectId> {
        d.get(key)
            .ok()
            .and_then(|o| res.resolve(o))
            .and_then(|o| o.as_array().ok())
            .map(|a| a.iter().filter_map(|o| o.as_reference().ok()).collect())
            .unwrap_or_default()
    };
    if base_off {
        let all: Vec<ObjectId> = root
            .get(b"OCProperties")
            .ok()
            .and_then(|o| res.dict(o))
            .and_then(|p| p.get(b"OCGs").ok())
            .and_then(|o| res.resolve(o))
            .and_then(|o| o.as_array().ok())
            .map(|a| a.iter().filter_map(|o| o.as_reference().ok()).collect())
            .unwrap_or_default();
        let on: HashSet<ObjectId> = list(b"ON").into_iter().collect();
        off.extend(all.into_iter().filter(|id| !on.contains(id)));
    } else {
        off.extend(list(b"OFF"));
    }
    off
}
