//! Shadings (ISO 32000-1 §8.7.4.5). Axial (Type 2) and radial (Type 3)
//! shadings become tiny-skia gradients; function-based (Type 1) and mesh
//! (Types 4–7) shadings are rasterised (see `mesh`), falling back to a
//! solid colour sampled from the shading's function when that fails.

use lopdf::Object;
use tiny_skia::{Color, GradientStop, LinearGradient, Point, RadialGradient, Shader, SpreadMode};

use super::color::ColorSpace;
use super::function::Function;
use super::obj::{Res, Resources, num_array};

/// Number of colour stops sampled from the shading function.
const STOPS: usize = 48;
/// How far a non-extended gradient line is stretched so that the area
/// beyond its ends can be made transparent.
const STRETCH: f32 = 64.0;

pub(crate) struct ParsedShading {
    pub(crate) shader: Shader<'static>,
    /// Function-based and mesh shadings, rasterised in shading space (the
    /// shader is unused then).
    pub(crate) raster: Option<super::mesh::Raster>,
    /// Whether the fallback (not an exact rendering) was used.
    pub(crate) approximate: bool,
    pub(crate) bbox: Option<[f32; 4]>,
}

impl ParsedShading {
    /// A copy of a shading without a raster (a raster is not copied).
    pub(crate) fn gradient_copy(&self) -> ParsedShading {
        ParsedShading {
            shader: self.shader.clone(),
            raster: None,
            approximate: self.approximate,
            bbox: self.bbox,
        }
    }
}

fn rgba(cs: &ColorSpace, comps: &[f32], alpha: f32) -> Color {
    let [r, g, b] = cs.to_rgb(comps).unwrap_or([0.0, 0.0, 0.0]);
    Color::from_rgba(r, g, b, alpha).unwrap_or(Color::BLACK)
}

/// `scale` is the shading-space → device scale, which sets the resolution
/// of rasterised (function-based and mesh) shadings.
pub(crate) fn parse(
    res: &Res,
    resources: &Resources,
    obj: &Object,
    alpha: f32,
    scale: f32,
) -> Option<ParsedShading> {
    let dict = res.dict(obj)?;
    let kind = res.int(dict.get(b"ShadingType").ok()?)?;
    let cs = ColorSpace::parse(res, resources, dict.get(b"ColorSpace").ok()?)?;
    let function = dict
        .get(b"Function")
        .ok()
        .and_then(|o| Function::parse(res, o));
    // A function taking the wrong number of inputs makes the shading
    // invalid; viewers paint nothing for it.
    let wanted = match kind {
        1 => Some(2),
        2 | 3 => Some(1),
        _ => None,
    };
    if let Some(n) = wanted
        && dict.has(b"Function")
        && function.as_ref().is_none_or(|f| f.inputs() != n)
    {
        return None;
    }
    let bbox = dict
        .get(b"BBox")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| v.len() == 4)
        .map(|v| [v[0], v[1], v[2], v[3]]);
    let domain = dict
        .get(b"Domain")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| v.len() >= 2)
        .map(|v| [v[0], v[1]])
        .unwrap_or([0.0, 1.0]);
    let extend = dict
        .get(b"Extend")
        .ok()
        .and_then(|o| res.resolve(o))
        .and_then(|o| o.as_array().ok())
        .map(|a| {
            let b = |i: usize| matches!(a.get(i), Some(Object::Boolean(true)));
            [b(0), b(1)]
        })
        .unwrap_or([false, false]);

    let color_at = |t: f32| -> Color {
        match &function {
            Some(f) => rgba(&cs, &f.eval(&[t]), alpha),
            None => rgba(&cs, &cs.initial(), alpha),
        }
    };

    match kind {
        2 | 3 => {
            let coords = num_array(res, dict.get(b"Coords").ok()?)?;
            let mut stops = Vec::with_capacity(STOPS + 2);
            let (lo, hi) = (
                if extend[0] { 0.0 } else { STRETCH },
                if extend[1] { 1.0 } else { STRETCH },
            );
            // Positions along the (possibly stretched) gradient: the real
            // segment [0, 1] maps to [a, b] inside [0, 1].
            let total = lo + 1.0 + if extend[1] { 0.0 } else { hi };
            let a = if extend[0] { 0.0 } else { lo / total };
            let b = a + 1.0 / total;
            let transparent = Color::from_rgba(0.0, 0.0, 0.0, 0.0).unwrap();
            if !extend[0] {
                stops.push(GradientStop::new(0.0, transparent));
                stops.push(GradientStop::new((a - 1e-6).max(0.0), transparent));
            }
            for i in 0..=STOPS {
                let s = i as f32 / STOPS as f32;
                let t = domain[0] + s * (domain[1] - domain[0]);
                stops.push(GradientStop::new(a + s * (b - a), color_at(t)));
            }
            if !extend[1] {
                stops.push(GradientStop::new((b + 1e-6).min(1.0), transparent));
                stops.push(GradientStop::new(1.0, transparent));
            }
            let unit_lo = if extend[0] { 0.0 } else { lo };
            let unit_hi = if extend[1] { 0.0 } else { hi };
            let shader = if kind == 2 && coords.len() >= 4 {
                let (x0, y0, x1, y1) = (coords[0], coords[1], coords[2], coords[3]);
                let (dx, dy) = (x1 - x0, y1 - y0);
                LinearGradient::new(
                    Point::from_xy(x0 - dx * unit_lo, y0 - dy * unit_lo),
                    Point::from_xy(x1 + dx * unit_hi, y1 + dy * unit_hi),
                    stops,
                    SpreadMode::Pad,
                    tiny_skia::Transform::identity(),
                )?
            } else if kind == 3 && coords.len() >= 6 {
                let (x0, y0, r0, x1, y1, r1) = (
                    coords[0], coords[1], coords[2], coords[3], coords[4], coords[5],
                );
                let (dx, dy, dr) = (x1 - x0, y1 - y0, r1 - r0);
                // Stretching below the start circle only works while the
                // radius stays non-negative.
                let back = if dr > 0.0 {
                    unit_lo.min(r0 / dr)
                } else {
                    unit_lo
                };
                let stops = if back < unit_lo {
                    // Rebuild with the reduced backward stretch.
                    let total = back + 1.0 + unit_hi;
                    let a = back / total;
                    let b = a + 1.0 / total;
                    let mut st = Vec::with_capacity(STOPS + 4);
                    if !extend[0] && back > 0.0 {
                        st.push(GradientStop::new(0.0, transparent));
                        st.push(GradientStop::new((a - 1e-6).max(0.0), transparent));
                    }
                    for i in 0..=STOPS {
                        let s = i as f32 / STOPS as f32;
                        let t = domain[0] + s * (domain[1] - domain[0]);
                        st.push(GradientStop::new(a + s * (b - a), color_at(t)));
                    }
                    if !extend[1] {
                        st.push(GradientStop::new((b + 1e-6).min(1.0), transparent));
                        st.push(GradientStop::new(1.0, transparent));
                    }
                    st
                } else {
                    stops
                };
                RadialGradient::new(
                    Point::from_xy(x0 - dx * back, y0 - dy * back),
                    (r0 - dr * back).max(0.0),
                    Point::from_xy(x1 + dx * unit_hi, y1 + dy * unit_hi),
                    (r1 + dr * unit_hi).max(0.0),
                    stops,
                    SpreadMode::Pad,
                    tiny_skia::Transform::identity(),
                )?
            } else {
                return None;
            };
            Some(ParsedShading {
                shader,
                raster: None,
                approximate: false,
                bbox,
            })
        }
        1 | 4..=7
            if let Some(raster) = super::mesh::rasterize(
                res,
                obj,
                dict,
                kind,
                &cs,
                function.as_ref(),
                alpha,
                scale,
            ) =>
        {
            Some(ParsedShading {
                shader: Shader::SolidColor(Color::TRANSPARENT),
                raster: Some(raster),
                approximate: false,
                bbox,
            })
        }
        _ => {
            // Function-based and mesh shadings: paint the mid colour.
            let mid = if kind == 1 {
                let d = dict
                    .get(b"Domain")
                    .ok()
                    .and_then(|o| num_array(res, o))
                    .filter(|v| v.len() == 4)
                    .unwrap_or_else(|| vec![0.0, 1.0, 0.0, 1.0]);
                function.as_ref().map(|f| {
                    rgba(
                        &cs,
                        &f.eval(&[(d[0] + d[1]) / 2.0, (d[2] + d[3]) / 2.0]),
                        alpha,
                    )
                })
            } else {
                function.as_ref().map(|f| rgba(&cs, &f.eval(&[0.5]), alpha))
            }
            .unwrap_or_else(|| {
                let mut gray = vec![0.5; cs.n_comps()];
                if matches!(cs, ColorSpace::Cmyk) {
                    gray = vec![0.0, 0.0, 0.0, 0.5];
                }
                rgba(&cs, &gray, alpha)
            });
            Some(ParsedShading {
                shader: Shader::SolidColor(mid),
                raster: None,
                approximate: true,
                bbox,
            })
        }
    }
}
