//! Function-based (Type 1) and mesh (Types 4–7) shadings, rasterised in
//! shading space into a pixmap that is then painted like an image.
//!
//! Meshes are reduced to Gouraud-shaded triangles: Coons (Type 6) and
//! tensor-product (Type 7) patches are evaluated on a grid first. Colours
//! are interpolated as shading inputs (the parametric `t` when the
//! shading has a function, colour components otherwise) and converted per
//! pixel, as the specification asks.

use lopdf::{Dictionary, Object};
use tiny_skia::{IntSize, Pixmap, Transform};

use super::color::ColorSpace;
use super::function::Function;
use super::obj::{Res, num_array};

/// Largest raster, in pixels, for one shading.
const MAX_PIXELS: f32 = 2_000_000.0;
/// Largest raster side.
const MAX_SIDE: f32 = 4096.0;
/// Function-based shadings from this many pixels on are drawn on several threads.
const PARALLEL_PIXELS: usize = 1 << 14;
/// Most triangles drawn for one shading.
const MAX_TRIANGLES: usize = 400_000;

/// A rasterised shading: `pixmap` pixels map to shading space through
/// `transform`.
pub(crate) struct Raster {
    pub(crate) pixmap: Pixmap,
    pub(crate) transform: Transform,
}

#[derive(Clone, Copy)]
struct Vertex {
    x: f32,
    y: f32,
    /// Up to 8 interpolated values (t, or colour components).
    c: [f32; 8],
}

struct Ctx<'f> {
    cs: &'f ColorSpace,
    function: Option<&'f Function>,
    ncomp: usize,
    alpha: f32,
}

impl Ctx<'_> {
    fn rgba(&self, c: &[f32]) -> [u8; 4] {
        let evaluated;
        let comps = match self.function {
            Some(f) => {
                evaluated = f.eval(&c[..1]);
                &evaluated[..]
            }
            None => &c[..self.ncomp],
        };
        let [r, g, b] = self.cs.to_rgb(comps).unwrap_or([0.0, 0.0, 0.0]);
        let a = self.alpha.clamp(0.0, 1.0);
        let q = |v: f32| ((v.clamp(0.0, 1.0) * a) * 255.0 + 0.5) as u8;
        [q(r), q(g), q(b), (a * 255.0 + 0.5) as u8]
    }
}

#[allow(clippy::too_many_arguments)]
/// Rasterise shading `dict` of `kind` (1, 4, 5, 6 or 7) at `scale` pixels
/// per shading-space unit.
pub(crate) fn rasterize(
    res: &Res,
    obj: &Object,
    dict: &Dictionary,
    kind: i64,
    cs: &ColorSpace,
    function: Option<&Function>,
    alpha: f32,
    scale: f32,
) -> Option<Raster> {
    if kind == 1 {
        return function_based(res, dict, cs, function?, alpha, scale);
    }
    let stream = res.stream(obj)?;
    let data = res.stream_data(stream)?;
    let d = &stream.dict;
    let int = |k: &[u8]| d.get(k).ok().and_then(|o| res.int(o));
    let bpc = int(b"BitsPerCoordinate")? as u32;
    let bpcomp = int(b"BitsPerComponent")? as u32;
    let bpf = int(b"BitsPerFlag").unwrap_or(8) as u32;
    let ncomp = if function.is_some() { 1 } else { cs.n_comps() };
    if !(1..=32).contains(&bpc) || !(1..=16).contains(&bpcomp) || ncomp > 8 || ncomp == 0 {
        return None;
    }
    let decode = d.get(b"Decode").ok().and_then(|o| num_array(res, o))?;
    if decode.len() < 4 + 2 * ncomp {
        return None;
    }
    let ctx = Ctx {
        cs,
        function,
        ncomp,
        alpha,
    };
    let mut reader = Bits::new(&data);
    let read_vertex = |r: &mut Bits| -> Option<Vertex> {
        let x = r.read_scaled(bpc, decode[0], decode[1])?;
        let y = r.read_scaled(bpc, decode[2], decode[3])?;
        let mut c = [0f32; 8];
        for (i, slot) in c.iter_mut().take(ncomp).enumerate() {
            *slot = r.read_scaled(bpcomp, decode[4 + 2 * i], decode[5 + 2 * i])?;
        }
        Some(Vertex { x, y, c })
    };
    let mut tris: Vec<[Vertex; 3]> = Vec::new();
    match kind {
        4 => {
            let mut prev: Option<(Vertex, Vertex, Vertex)> = None;
            while tris.len() < MAX_TRIANGLES {
                let Some(flag) = reader.read(bpf) else { break };
                let Some(v) = read_vertex(&mut reader) else {
                    break;
                };
                reader.align();
                match (flag, prev) {
                    (1, Some((_, b, c))) => {
                        tris.push([b, c, v]);
                        prev = Some((b, c, v));
                    }
                    (2, Some((a, _, c))) => {
                        tris.push([a, c, v]);
                        prev = Some((a, c, v));
                    }
                    _ => {
                        // Flag 0 (or a bad flag): two more vertices follow.
                        let mut more = [v; 2];
                        let mut ok = true;
                        for slot in &mut more {
                            if reader.read(bpf).is_none() {
                                ok = false;
                                break;
                            }
                            match read_vertex(&mut reader) {
                                Some(w) => *slot = w,
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                            reader.align();
                        }
                        if !ok {
                            break;
                        }
                        tris.push([v, more[0], more[1]]);
                        prev = Some((v, more[0], more[1]));
                    }
                }
            }
        }
        5 => {
            let per_row = int(b"VerticesPerRow")?;
            if per_row < 2 {
                return None;
            }
            let per_row = per_row as usize;
            let mut verts = Vec::new();
            while let Some(v) = read_vertex(&mut reader) {
                verts.push(v);
                if verts.len() > MAX_TRIANGLES {
                    break;
                }
            }
            let rows = verts.len() / per_row;
            for r in 0..rows.saturating_sub(1) {
                for i in 0..per_row - 1 {
                    let a = verts[r * per_row + i];
                    let b = verts[r * per_row + i + 1];
                    let c = verts[(r + 1) * per_row + i];
                    let e = verts[(r + 1) * per_row + i + 1];
                    tris.push([a, b, c]);
                    tris.push([b, c, e]);
                }
            }
        }
        6 | 7 => {
            let npts = if kind == 6 { 12 } else { 16 };
            let mut prev: Option<Patch> = None;
            while tris.len() < MAX_TRIANGLES {
                let Some(flag) = reader.read(bpf) else { break };
                let (new_pts, new_cols) = if flag == 0 { (npts, 4) } else { (npts - 4, 2) };
                let mut pts = Vec::with_capacity(new_pts);
                let mut ok = true;
                for _ in 0..new_pts {
                    match (
                        reader.read_scaled(bpc, decode[0], decode[1]),
                        reader.read_scaled(bpc, decode[2], decode[3]),
                    ) {
                        (Some(x), Some(y)) => pts.push([x, y]),
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                }
                let mut cols = Vec::with_capacity(new_cols);
                for _ in 0..new_cols {
                    let mut c = [0f32; 8];
                    for (i, slot) in c.iter_mut().take(ncomp).enumerate() {
                        match reader.read_scaled(bpcomp, decode[4 + 2 * i], decode[5 + 2 * i]) {
                            Some(v) => *slot = v,
                            None => ok = false,
                        }
                    }
                    cols.push(c);
                }
                reader.align();
                if !ok {
                    break;
                }
                let Some(patch) = build_patch(flag, kind, &pts, &cols, prev.as_ref()) else {
                    break;
                };
                patch_triangles(&patch.0, &patch.1, kind, &mut tris);
                prev = Some(patch);
            }
        }
        _ => return None,
    }
    if tris.is_empty() {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for t in &tris {
        for v in t {
            x0 = x0.min(v.x);
            y0 = y0.min(v.y);
            x1 = x1.max(v.x);
            y1 = y1.max(v.y);
        }
    }
    let mut r = Canvas::new(x0, y0, x1, y1, scale)?;
    for t in &tris {
        r.triangle(t, &ctx);
    }
    Some(r.finish())
}

/// Points of a patch in the 4×4 tensor layout (row-major `p[i][j]`, `i`
/// along u) and its four corner colours (in the spec's order).
type Patch = ([[f32; 2]; 16], [[f32; 8]; 4]);

fn build_patch(
    flag: u32,
    kind: i64,
    pts: &[[f32; 2]],
    cols: &[[f32; 8]],
    prev: Option<&Patch>,
) -> Option<Patch> {
    // Boundary points in stream order: 12 around the edge, then (Type 7)
    // the four interior points.
    let mut edge = [[0f32; 2]; 12];
    let mut colors = [[0f32; 8]; 4];
    let mut interior: Option<[[f32; 2]; 4]> = None;
    let boundary_of = |p: &Patch| -> [[f32; 2]; 12] {
        let g = &p.0;
        // Inverse of the layout below.
        [
            g[0], g[1], g[2], g[3], g[7], g[11], g[15], g[14], g[13], g[12], g[8], g[4],
        ]
    };
    if flag == 0 {
        edge.copy_from_slice(&pts[..12]);
        colors.copy_from_slice(&cols[..4]);
        if kind == 7 {
            interior = Some([pts[12], pts[13], pts[14], pts[15]]);
        }
    } else {
        let p = prev?;
        let pe = boundary_of(p);
        let pc = p.1;
        // The shared edge of the previous patch (4 points, 2 colours).
        let (shared, sc): ([[f32; 2]; 4], [[f32; 8]; 2]) = match flag {
            1 => ([pe[3], pe[4], pe[5], pe[6]], [pc[1], pc[2]]),
            2 => ([pe[6], pe[7], pe[8], pe[9]], [pc[2], pc[3]]),
            3 => ([pe[9], pe[10], pe[11], pe[0]], [pc[3], pc[0]]),
            _ => return None,
        };
        edge[..4].copy_from_slice(&shared);
        edge[4..].copy_from_slice(&pts[..8]);
        colors[0] = sc[0];
        colors[1] = sc[1];
        colors[2] = cols[0];
        colors[3] = cols[1];
        if kind == 7 {
            interior = Some([pts[8], pts[9], pts[10], pts[11]]);
        }
    }
    // Map the 12 boundary points to the 4×4 grid g[row*4+col], where the
    // spec's p00 = edge[0], p01..p03 along one side, etc.
    let mut g = [[0f32; 2]; 16];
    let set = |g: &mut [[f32; 2]; 16], r: usize, c: usize, v: [f32; 2]| g[r * 4 + c] = v;
    set(&mut g, 0, 0, edge[0]);
    set(&mut g, 0, 1, edge[1]);
    set(&mut g, 0, 2, edge[2]);
    set(&mut g, 0, 3, edge[3]);
    set(&mut g, 1, 3, edge[4]);
    set(&mut g, 2, 3, edge[5]);
    set(&mut g, 3, 3, edge[6]);
    set(&mut g, 3, 2, edge[7]);
    set(&mut g, 3, 1, edge[8]);
    set(&mut g, 3, 0, edge[9]);
    set(&mut g, 2, 0, edge[10]);
    set(&mut g, 1, 0, edge[11]);
    match interior {
        Some(i) => {
            // Type 7 order: p11, p12, p22, p21.
            set(&mut g, 1, 1, i[0]);
            set(&mut g, 1, 2, i[1]);
            set(&mut g, 2, 2, i[2]);
            set(&mut g, 2, 1, i[3]);
        }
        None => {
            // Coons: interior points from the boundary (ISO 32000-1, 8.7.4.5.7).
            let at = |r: usize, c: usize| g[r * 4 + c];
            let mix = |terms: &[(f32, [f32; 2])]| {
                let mut o = [0f32; 2];
                for (w, p) in terms {
                    o[0] += w * p[0];
                    o[1] += w * p[1];
                }
                o
            };
            let p11 = mix(&[
                (-4.0 / 9.0, at(0, 0)),
                (6.0 / 9.0, at(0, 1)),
                (6.0 / 9.0, at(1, 0)),
                (-2.0 / 9.0, at(0, 3)),
                (-2.0 / 9.0, at(3, 0)),
                (3.0 / 9.0, at(3, 1)),
                (3.0 / 9.0, at(1, 3)),
                (-1.0 / 9.0, at(3, 3)),
            ]);
            let p12 = mix(&[
                (-4.0 / 9.0, at(0, 3)),
                (6.0 / 9.0, at(0, 2)),
                (6.0 / 9.0, at(1, 3)),
                (-2.0 / 9.0, at(0, 0)),
                (-2.0 / 9.0, at(3, 3)),
                (3.0 / 9.0, at(3, 2)),
                (3.0 / 9.0, at(1, 0)),
                (-1.0 / 9.0, at(3, 0)),
            ]);
            let p21 = mix(&[
                (-4.0 / 9.0, at(3, 0)),
                (6.0 / 9.0, at(3, 1)),
                (6.0 / 9.0, at(2, 0)),
                (-2.0 / 9.0, at(3, 3)),
                (-2.0 / 9.0, at(0, 0)),
                (3.0 / 9.0, at(0, 1)),
                (3.0 / 9.0, at(2, 3)),
                (-1.0 / 9.0, at(0, 3)),
            ]);
            let p22 = mix(&[
                (-4.0 / 9.0, at(3, 3)),
                (6.0 / 9.0, at(3, 2)),
                (6.0 / 9.0, at(2, 3)),
                (-2.0 / 9.0, at(3, 0)),
                (-2.0 / 9.0, at(0, 3)),
                (3.0 / 9.0, at(0, 2)),
                (3.0 / 9.0, at(2, 0)),
                (-1.0 / 9.0, at(0, 0)),
            ]);
            set(&mut g, 1, 1, p11);
            set(&mut g, 1, 2, p12);
            set(&mut g, 2, 1, p21);
            set(&mut g, 2, 2, p22);
        }
    }
    Some((g, colors))
}

/// Evaluate a patch on a grid and emit its triangles. Corner colours
/// (spec order: c00, c03, c33, c30) are interpolated bilinearly.
fn patch_triangles(
    g: &[[f32; 2]; 16],
    cols: &[[f32; 8]; 4],
    _kind: i64,
    tris: &mut Vec<[Vertex; 3]>,
) {
    let span = |a: [f32; 2], b: [f32; 2]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
    let extent = span(g[0], g[3])
        .max(span(g[0], g[12]))
        .max(span(g[15], g[3]))
        .max(span(g[15], g[12]));
    let n = (extent / 4.0).clamp(4.0, 32.0) as usize;
    let bern = |t: f32| {
        let s = 1.0 - t;
        [s * s * s, 3.0 * t * s * s, 3.0 * t * t * s, t * t * t]
    };
    let point = |u: f32, v: f32| -> [f32; 2] {
        let (bu, bv) = (bern(u), bern(v));
        let mut o = [0f32; 2];
        for (i, wu) in bu.iter().enumerate() {
            for (j, wv) in bv.iter().enumerate() {
                // Row index along v (0 → 3 is p0j → p3j), column along u.
                let p = g[j * 4 + i];
                o[0] += wu * wv * p[0];
                o[1] += wu * wv * p[1];
            }
        }
        o
    };
    // Corners: (u, v) = (0,0) c00, (1,0) c03, (1,1) c33, (0,1) c30.
    let color = |u: f32, v: f32| -> [f32; 8] {
        let mut c = [0f32; 8];
        for (k, slot) in c.iter_mut().enumerate() {
            let top = cols[0][k] * (1.0 - u) + cols[1][k] * u;
            let bottom = cols[3][k] * (1.0 - u) + cols[2][k] * u;
            *slot = top * (1.0 - v) + bottom * v;
        }
        c
    };
    let mut grid = Vec::with_capacity((n + 1) * (n + 1));
    for jv in 0..=n {
        for iu in 0..=n {
            let (u, v) = (iu as f32 / n as f32, jv as f32 / n as f32);
            let [x, y] = point(u, v);
            grid.push(Vertex {
                x,
                y,
                c: color(u, v),
            });
        }
    }
    for jv in 0..n {
        for iu in 0..n {
            let a = grid[jv * (n + 1) + iu];
            let b = grid[jv * (n + 1) + iu + 1];
            let c = grid[(jv + 1) * (n + 1) + iu];
            let d = grid[(jv + 1) * (n + 1) + iu + 1];
            tris.push([a, b, c]);
            tris.push([b, d, c]);
        }
    }
}

fn function_based(
    res: &Res,
    dict: &Dictionary,
    cs: &ColorSpace,
    function: &Function,
    alpha: f32,
    scale: f32,
) -> Option<Raster> {
    let domain = dict
        .get(b"Domain")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| v.len() == 4)
        .unwrap_or_else(|| vec![0.0, 1.0, 0.0, 1.0]);
    let matrix = dict
        .get(b"Matrix")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| v.len() == 6)
        .map(|v| Transform::from_row(v[0], v[1], v[2], v[3], v[4], v[5]))
        .unwrap_or_default();
    let inv = matrix.invert()?;
    let corners = [
        (domain[0], domain[2]),
        (domain[1], domain[2]),
        (domain[0], domain[3]),
        (domain[1], domain[3]),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        let mut p = [tiny_skia::Point::from_xy(x, y)];
        matrix.map_points(&mut p);
        x0 = x0.min(p[0].x);
        y0 = y0.min(p[0].y);
        x1 = x1.max(p[0].x);
        y1 = y1.max(p[0].y);
    }
    let ctx = Ctx {
        cs,
        function: None,
        ncomp: cs.n_comps().min(8),
        alpha,
    };
    let mut canvas = Canvas::new(x0, y0, x1, y1, scale)?;
    let (w, h) = (canvas.w, canvas.h);
    let (left, top, s) = (canvas.x0, canvas.y0, canvas.s);
    // Each pixel depends only on its position, so the rows are independent.
    let draw_row = |(py, row): (usize, &mut [u8])| {
        let mut out = Vec::new();
        for (px, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (sx, sy) = to_space(left, top, s, px as f32 + 0.5, py as f32 + 0.5);
            let mut p = [tiny_skia::Point::from_xy(sx, sy)];
            inv.map_points(&mut p);
            let (u, v) = (p[0].x, p[0].y);
            if u < domain[0] || u > domain[1] || v < domain[2] || v > domain[3] {
                continue;
            }
            out.clear();
            function.eval_into(&[u, v], &mut out);
            let mut c = [0f32; 8];
            for (slot, &o) in c.iter_mut().zip(&out) {
                *slot = o;
            }
            *pixel = ctx.rgba(&c);
        }
    };
    if w * h >= PARALLEL_PIXELS && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        canvas
            .data
            .par_chunks_mut(w * 4)
            .enumerate()
            .for_each(draw_row);
    } else {
        canvas.data.chunks_mut(w * 4).enumerate().for_each(draw_row);
    }
    Some(canvas.finish())
}

/// The shading-space position of canvas pixel `(px, py)`.
fn to_space(x0: f32, y0: f32, s: f32, px: f32, py: f32) -> (f32, f32) {
    (x0 + px / s, y0 + py / s)
}

/// A premultiplied RGBA raster over a shading-space rectangle, with a
/// one-pixel transparent border so that edge padding stays transparent.
struct Canvas {
    data: Vec<u8>,
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    s: f32,
}

impl Canvas {
    fn new(x0: f32, y0: f32, x1: f32, y1: f32, scale: f32) -> Option<Self> {
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
            return None;
        }
        let (bw, bh) = ((x1 - x0).max(1e-3), (y1 - y0).max(1e-3));
        let mut s = scale.max(1e-3);
        s = s.min(MAX_SIDE / bw).min(MAX_SIDE / bh);
        if bw * bh * s * s > MAX_PIXELS {
            s = (MAX_PIXELS / (bw * bh)).sqrt();
        }
        let w = (bw * s).ceil() as usize + 2;
        let h = (bh * s).ceil() as usize + 2;
        Some(Canvas {
            data: vec![0; w * h * 4],
            w,
            h,
            x0: x0 - 1.0 / s,
            y0: y0 - 1.0 / s,
            s,
        })
    }

    fn put(&mut self, x: usize, y: usize, rgba: [u8; 4]) {
        if x < self.w && y < self.h {
            let o = (y * self.w + x) * 4;
            self.data[o..o + 4].copy_from_slice(&rgba);
        }
    }

    /// Gouraud-fill a triangle (pixel centres inside, edges inclusive).
    fn triangle(&mut self, t: &[Vertex; 3], ctx: &Ctx) {
        let p: Vec<(f32, f32)> = t
            .iter()
            .map(|v| ((v.x - self.x0) * self.s, (v.y - self.y0) * self.s))
            .collect();
        let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
        if area.abs() < 1e-9 || !area.is_finite() {
            return;
        }
        let minx = p
            .iter()
            .map(|q| q.0)
            .fold(f32::MAX, f32::min)
            .floor()
            .max(0.0) as usize;
        let maxx = (p.iter().map(|q| q.0).fold(f32::MIN, f32::max).ceil() as usize).min(self.w);
        let miny = p
            .iter()
            .map(|q| q.1)
            .fold(f32::MAX, f32::min)
            .floor()
            .max(0.0) as usize;
        let maxy = (p.iter().map(|q| q.1).fold(f32::MIN, f32::max).ceil() as usize).min(self.h);
        // Tolerance so neighbouring triangles leave no seams.
        let eps = -0.5 / (area.abs().sqrt().max(1.0));
        for y in miny..maxy {
            for x in minx..maxx {
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((p[1].0 - cx) * (p[2].1 - cy) - (p[2].0 - cx) * (p[1].1 - cy)) / area;
                let w1 = ((p[2].0 - cx) * (p[0].1 - cy) - (p[0].0 - cx) * (p[2].1 - cy)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < eps || w1 < eps || w2 < eps {
                    continue;
                }
                let mut c = [0f32; 8];
                for (k, slot) in c.iter_mut().enumerate().take(ctx.ncomp) {
                    *slot = w0 * t[0].c[k] + w1 * t[1].c[k] + w2 * t[2].c[k];
                }
                let rgba = ctx.rgba(&c);
                self.put(x, y, rgba);
            }
        }
    }

    fn finish(self) -> Raster {
        let transform = Transform::from_row(1.0 / self.s, 0.0, 0.0, 1.0 / self.s, self.x0, self.y0);
        let pixmap = IntSize::from_wh(self.w as u32, self.h as u32)
            .and_then(|size| Pixmap::from_vec(self.data, size))
            .unwrap_or_else(|| Pixmap::new(1, 1).expect("1x1 pixmap"));
        Raster { pixmap, transform }
    }
}

/// Big-endian bit reader for mesh data.
struct Bits<'d> {
    data: &'d [u8],
    bit: usize,
}

impl<'d> Bits<'d> {
    fn new(data: &'d [u8]) -> Self {
        Bits { data, bit: 0 }
    }

    fn read(&mut self, n: u32) -> Option<u32> {
        if n == 0 || n > 32 || self.bit + n as usize > self.data.len() * 8 {
            return None;
        }
        let mut v: u64 = 0;
        for _ in 0..n {
            let byte = self.data[self.bit / 8];
            let b = (byte >> (7 - self.bit % 8)) & 1;
            v = v << 1 | u64::from(b);
            self.bit += 1;
        }
        Some(v as u32)
    }

    fn read_scaled(&mut self, n: u32, lo: f32, hi: f32) -> Option<f32> {
        let v = self.read(n)? as f64;
        let max = ((1u64 << n) - 1) as f64;
        Some((f64::from(lo) + v * f64::from(hi - lo) / max) as f32)
    }

    fn align(&mut self) {
        self.bit = self.bit.div_ceil(8) * 8;
    }
}
