//! Colour spaces (ISO 32000-1 §8.6) and their conversion to sRGB.
//!
//! Conversion is deliberately simple: ICC profiles are not applied (the
//! component count decides the device space), CMYK blends press-measured
//! ink corners as Poppler does, CalRGB goes through XYZ (Bradford-adapted
//! to D65) and Lab uses the D65 sRGB matrix.

use std::sync::Arc;

use lopdf::Object;

use super::function::Function;
use super::obj::{Res, Resources, num_array};

#[derive(Debug, Clone)]
pub(crate) enum ColorSpace {
    Gray,
    Rgb,
    Cmyk,
    Lab {
        white: [f32; 3],
        range: [f32; 4],
    },
    /// CalRGB: gamma-decoded ABC through `matrix` into XYZ under `white`.
    CalRgb {
        white: [f32; 3],
        gamma: [f32; 3],
        matrix: [f32; 9],
    },
    Indexed {
        base: Arc<ColorSpace>,
        hival: u32,
        lookup: Vec<u8>,
    },
    /// Separation and DeviceN: `n` tint components mapped through `tint`.
    Tinted {
        n: usize,
        alt: Arc<ColorSpace>,
        tint: Option<Function>,
        /// `/None` separations paint nothing.
        none: bool,
    },
    Pattern {
        base: Option<Arc<ColorSpace>>,
    },
}

impl ColorSpace {
    pub(crate) fn n_comps(&self) -> usize {
        match self {
            ColorSpace::Gray | ColorSpace::Indexed { .. } => 1,
            ColorSpace::Rgb | ColorSpace::Lab { .. } | ColorSpace::CalRgb { .. } => 3,
            ColorSpace::Cmyk => 4,
            ColorSpace::Tinted { n, .. } => *n,
            ColorSpace::Pattern { base } => base.as_ref().map_or(0, |b| b.n_comps()),
        }
    }

    /// Initial colour after `cs`/`CS` (§8.6.8).
    pub(crate) fn initial(&self) -> Vec<f32> {
        match self {
            ColorSpace::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            ColorSpace::Lab { range, .. } => vec![0.0, range[0].max(0.0), range[2].max(0.0)],
            ColorSpace::Tinted { n, .. } => vec![1.0; *n],
            ColorSpace::Pattern { .. } => Vec::new(),
            other => vec![0.0; other.n_comps()],
        }
    }

    /// Convert components to sRGB in 0..=1. Returns `None` when nothing
    /// should be painted (a `/None` separation).
    pub(crate) fn to_rgb(&self, c: &[f32]) -> Option<[f32; 3]> {
        let at = |i: usize| c.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        Some(match self {
            ColorSpace::Gray => {
                let g = at(0);
                [g, g, g]
            }
            ColorSpace::Rgb => [at(0), at(1), at(2)],
            ColorSpace::CalRgb {
                white,
                gamma,
                matrix: m,
            } => {
                let [a, b, c] = [
                    at(0).powf(gamma[0]),
                    at(1).powf(gamma[1]),
                    at(2).powf(gamma[2]),
                ];
                xyz_to_srgb(
                    m[0] * a + m[3] * b + m[6] * c,
                    m[1] * a + m[4] * b + m[7] * c,
                    m[2] * a + m[5] * b + m[8] * c,
                    *white,
                )
            }
            ColorSpace::Cmyk => cmyk_to_rgb(at(0), at(1), at(2), at(3)),
            ColorSpace::Lab { white, .. } => lab_to_rgb(
                c.first().copied().unwrap_or(0.0),
                c.get(1).copied().unwrap_or(0.0),
                c.get(2).copied().unwrap_or(0.0),
                *white,
            ),
            ColorSpace::Indexed {
                base,
                hival,
                lookup,
            } => {
                let idx = (c.first().copied().unwrap_or(0.0).round().max(0.0) as u32).min(*hival)
                    as usize;
                let n = base.n_comps();
                let comps: Vec<f32> = (0..n)
                    .map(|k| *lookup.get(idx * n + k).unwrap_or(&0) as f32 / 255.0)
                    .collect();
                // Lab lookup values span the Lab ranges, not 0..1.
                if let ColorSpace::Lab { range, .. } = base.as_ref() {
                    let l = comps[0] * 100.0;
                    let a = range[0] + comps[1] * (range[1] - range[0]);
                    let b = range[2] + comps[2] * (range[3] - range[2]);
                    return base.to_rgb(&[l, a, b]);
                }
                return base.to_rgb(&comps);
            }
            ColorSpace::Tinted {
                alt, tint, none, ..
            } => {
                if *none {
                    return None;
                }
                let out = match tint {
                    Some(f) => f.eval(c),
                    None => vec![0.0; alt.n_comps()],
                };
                return alt.to_rgb(&out);
            }
            ColorSpace::Pattern { .. } => [0.0, 0.0, 0.0],
        })
    }

    /// Parse a colour space operand (a name or an array).
    pub(crate) fn parse(res: &Res, resources: &Resources, obj: &Object) -> Option<ColorSpace> {
        Self::parse_depth(res, resources, obj, 0)
    }

    fn parse_depth(res: &Res, resources: &Resources, obj: &Object, depth: u32) -> Option<Self> {
        if depth > 8 {
            return None;
        }
        let obj = res.resolve(obj)?;
        match obj {
            Object::Name(n) => match n.as_slice() {
                b"DeviceGray" | b"G" | b"CalGray" => Some(ColorSpace::Gray),
                b"DeviceRGB" | b"RGB" | b"CalRGB" => Some(ColorSpace::Rgb),
                b"DeviceCMYK" | b"CMYK" => Some(ColorSpace::Cmyk),
                b"Pattern" => Some(ColorSpace::Pattern { base: None }),
                b"Indexed" | b"I" => None,
                other => {
                    let named = resources.lookup(res, b"ColorSpace", other)?;
                    Self::parse_depth(res, resources, named, depth + 1)
                }
            },
            Object::Array(items) => {
                let family = res.name(items.first()?)?;
                match family {
                    b"DeviceGray" | b"CalGray" | b"G" => Some(ColorSpace::Gray),
                    b"DeviceRGB" | b"RGB" => Some(ColorSpace::Rgb),
                    b"CalRGB" => Some(cal_rgb(res, items.get(1).and_then(|o| res.dict(o)))),
                    b"DeviceCMYK" | b"CMYK" => Some(ColorSpace::Cmyk),
                    b"Lab" => {
                        let d = items.get(1).and_then(|o| res.dict(o));
                        let white = d
                            .and_then(|d| d.get(b"WhitePoint").ok())
                            .and_then(|o| num_array(res, o))
                            .filter(|v| v.len() == 3)
                            .map(|v| [v[0], v[1], v[2]])
                            .unwrap_or([0.9505, 1.0, 1.089]);
                        let range = d
                            .and_then(|d| d.get(b"Range").ok())
                            .and_then(|o| num_array(res, o))
                            .filter(|v| v.len() == 4)
                            .map(|v| [v[0], v[1], v[2], v[3]])
                            .unwrap_or([-100.0, 100.0, -100.0, 100.0]);
                        Some(ColorSpace::Lab { white, range })
                    }
                    b"ICCBased" => {
                        let s = res.stream(items.get(1)?)?;
                        if let Some(alt) = s.dict.get(b"Alternate").ok()
                            && let Some(cs) = Self::parse_depth(res, resources, alt, depth + 1)
                            && !matches!(cs, ColorSpace::Pattern { .. })
                        {
                            return Some(cs);
                        }
                        match s.dict.get(b"N").ok().and_then(|o| res.int(o)) {
                            Some(1) => Some(ColorSpace::Gray),
                            Some(4) => Some(ColorSpace::Cmyk),
                            _ => Some(ColorSpace::Rgb),
                        }
                    }
                    b"Indexed" | b"I" => {
                        let base = Self::parse_depth(res, resources, items.get(1)?, depth + 1)?;
                        let hival = res.int(items.get(2)?)?.clamp(0, 255) as u32;
                        let lookup = match res.resolve(items.get(3)?)? {
                            Object::String(bytes, _) => bytes.clone(),
                            Object::Stream(s) => res.stream_data(s)?,
                            _ => return None,
                        };
                        Some(ColorSpace::Indexed {
                            base: Arc::new(base),
                            hival,
                            lookup,
                        })
                    }
                    b"Separation" | b"DeviceN" => {
                        let (n, none) = if family == b"Separation" {
                            let none = items.get(1).and_then(|o| res.name(o)) == Some(b"None");
                            (1, none)
                        } else {
                            let names = res.resolve(items.get(1)?)?.as_array().ok()?;
                            let none = !names.is_empty()
                                && names.iter().all(|o| res.name(o) == Some(b"None"));
                            (names.len().max(1), none)
                        };
                        let alt = Self::parse_depth(res, resources, items.get(2)?, depth + 1)
                            .unwrap_or(ColorSpace::Gray);
                        let tint = items.get(3).and_then(|o| Function::parse(res, o));
                        Some(ColorSpace::Tinted {
                            n,
                            alt: Arc::new(alt),
                            tint,
                            none,
                        })
                    }
                    b"Pattern" => {
                        let base = items
                            .get(1)
                            .and_then(|o| Self::parse_depth(res, resources, o, depth + 1))
                            .map(Arc::new);
                        Some(ColorSpace::Pattern { base })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The default colour space for a component count (images, `/Decode`).
    pub(crate) fn device_for(n: usize) -> ColorSpace {
        match n {
            1 => ColorSpace::Gray,
            4 => ColorSpace::Cmyk,
            _ => ColorSpace::Rgb,
        }
    }
}

/// DeviceCMYK → sRGB the way Poppler (and, closely, Pdfium) does without a
/// profile: trilinear blending of the 16 ink corners measured from a press
/// profile, so 100 % black is a rich dark grey rather than pure black.
pub(crate) fn cmyk_to_rgb(c: f32, m: f32, y: f32, k: f32) -> [f32; 3] {
    let (c1, m1, y1, k1) = (1.0 - c, 1.0 - m, 1.0 - y, 1.0 - k);
    // RGB (and a zero fourth lane, so the sums vectorise) of each corner of
    // C M Y K, K varying fastest.
    const CORNERS: [[f32; 4]; 16] = [
        [1.0, 1.0, 1.0, 0.0],
        [0.1373, 0.1216, 0.1255, 0.0],
        [1.0, 0.9490, 0.0, 0.0],
        [0.1098, 0.1020, 0.0, 0.0],
        [0.9255, 0.0, 0.5490, 0.0],
        [0.1412, 0.0, 0.0, 0.0],
        [0.9294, 0.1098, 0.1412, 0.0],
        [0.1333, 0.0, 0.0, 0.0],
        [0.0, 0.6784, 0.9373, 0.0],
        [0.0, 0.0588, 0.1412, 0.0],
        [0.0, 0.6510, 0.3137, 0.0],
        [0.0, 0.0745, 0.0, 0.0],
        [0.1804, 0.1922, 0.5725, 0.0],
        [0.0, 0.0, 0.0078, 0.0],
        [0.2118, 0.2119, 0.2235, 0.0],
        [0.0, 0.0, 0.0, 0.0],
    ];
    let cm = [c1 * m1, c1 * m, c * m1, c * m];
    let mut rgb = [0.0f32; 4];
    for (i, &cm) in cm.iter().enumerate() {
        let cmy = [cm * y1, cm * y];
        for (j, &cmy) in cmy.iter().enumerate() {
            for (l, w) in [cmy * k1, cmy * k].into_iter().enumerate() {
                let corner = &CORNERS[i * 4 + j * 2 + l];
                for (sum, v) in rgb.iter_mut().zip(corner) {
                    *sum += w * v;
                }
            }
        }
    }
    [rgb[0], rgb[1], rgb[2]].map(|v| v.clamp(0.0, 1.0))
}

/// CalRGB parameters; one that is plain sRGB-like stays a device space.
fn cal_rgb(res: &Res, d: Option<&lopdf::Dictionary>) -> ColorSpace {
    let get = |key: &[u8], n: usize| {
        d.and_then(|d| d.get(key).ok())
            .and_then(|o| num_array(res, o))
            .filter(|v| v.len() == n)
    };
    let white = get(b"WhitePoint", 3)
        .filter(|v| v[1] > 0.0 && v[0] > 0.0 && v[2] > 0.0)
        .map(|v| [v[0], v[1], v[2]]);
    let gamma = get(b"Gamma", 3).map(|v| [v[0], v[1], v[2]]);
    let matrix = get(b"Matrix", 9);
    match (white, gamma, matrix) {
        (Some(white), gamma, Some(m)) => ColorSpace::CalRgb {
            white,
            gamma: gamma.unwrap_or([1.0; 3]),
            matrix: [m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8]],
        },
        // Without a matrix the values are taken as RGB, as Pdfium and
        // Poppler do in practice.
        _ => ColorSpace::Rgb,
    }
}

/// XYZ under `white` → sRGB, adapting the white point to D65 (Bradford).
fn xyz_to_srgb(x: f32, y: f32, z: f32, white: [f32; 3]) -> [f32; 3] {
    const BRADFORD: [[f32; 3]; 3] = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    const BRADFORD_INV: [[f32; 3]; 3] = [
        [0.986_993, -0.147_054, 0.159_963],
        [0.432_305, 0.518_36, 0.049_291],
        [-0.008_529, 0.040_043, 0.968_487],
    ];
    const D65: [f32; 3] = [0.9505, 1.0, 1.089];
    let mul = |m: &[[f32; 3]; 3], v: [f32; 3]| {
        [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
        ]
    };
    let src = mul(&BRADFORD, white);
    let dst = mul(&BRADFORD, D65);
    let cone = mul(&BRADFORD, [x, y, z]);
    let adapted = [
        cone[0] * dst[0] / src[0],
        cone[1] * dst[1] / src[1],
        cone[2] * dst[2] / src[2],
    ];
    let [x, y, z] = mul(&BRADFORD_INV, adapted);
    let r = 3.2406 * x - 1.5372 * y - 0.4986 * z;
    let g = -0.9689 * x + 1.8758 * y + 0.0415 * z;
    let b = 0.0557 * x - 0.2040 * y + 1.0570 * z;
    [srgb_encode(r), srgb_encode(g), srgb_encode(b)]
}

fn srgb_encode(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if u <= 0.003_130_8 {
        12.92 * u
    } else {
        1.055 * u.powf(1.0 / 2.4) - 0.055
    }
}

fn lab_to_rgb(l: f32, a: f32, b: f32, white: [f32; 3]) -> [f32; 3] {
    let fy = (l + 16.0) / 116.0;
    let fx = fy + a / 500.0;
    let fz = fy - b / 200.0;
    let g = |t: f32| {
        if t > 6.0 / 29.0 {
            t * t * t
        } else {
            3.0 * (6.0f32 / 29.0).powi(2) * (t - 4.0 / 29.0)
        }
    };
    let x = white[0] * g(fx);
    let y = white[1] * g(fy);
    let z = white[2] * g(fz);
    let r = 3.2406 * x - 1.5372 * y - 0.4986 * z;
    let gg = -0.9689 * x + 1.8758 * y + 0.0415 * z;
    let bb = 0.0557 * x - 0.2040 * y + 1.0570 * z;
    let gamma = |u: f32| {
        let u = u.clamp(0.0, 1.0);
        if u <= 0.003_130_8 {
            12.92 * u
        } else {
            1.055 * u.powf(1.0 / 2.4) - 0.055
        }
    };
    [gamma(r), gamma(gg), gamma(bb)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_conversions() {
        assert_eq!(ColorSpace::Gray.to_rgb(&[0.5]), Some([0.5, 0.5, 0.5]));
        // Press-like CMYK: cyan and rich black as Poppler draws them.
        let to8 = |c: [f32; 3]| c.map(|v| (v * 255.0).round() as u8);
        let cmyk = |v: [f32; 4]| to8(ColorSpace::Cmyk.to_rgb(&v).unwrap());
        assert_eq!(cmyk([1.0, 0.0, 0.0, 0.0]), [0, 173, 239]);
        assert_eq!(cmyk([0.0, 0.0, 0.0, 1.0]), [35, 31, 32]);
        assert_eq!(cmyk([0.0; 4]), [255, 255, 255]);
        assert_eq!(cmyk([0.5, 0.3, 0.2, 0.1]), [120, 143, 165]);
        // CalRGB with sRGB primaries and gamma 2.2 is close to sRGB; with
        // gamma 1 (linear light) mid grey comes out lighter.
        let cal = |gamma: f32| ColorSpace::CalRgb {
            white: [0.9505, 1.0, 1.089],
            gamma: [gamma; 3],
            matrix: [
                0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505,
            ],
        };
        let g = cal(2.2).to_rgb(&[0.5, 0.5, 0.5]).unwrap();
        assert!(g.iter().all(|v| (v - 0.5).abs() < 0.02), "{g:?}");
        let g = cal(1.0).to_rgb(&[0.5, 0.5, 0.5]).unwrap();
        assert!(g.iter().all(|v| (v - 0.735).abs() < 0.02), "{g:?}");
        let lab = ColorSpace::Lab {
            white: [0.9505, 1.0, 1.089],
            range: [-100.0, 100.0, -100.0, 100.0],
        };
        let white = lab.to_rgb(&[100.0, 0.0, 0.0]).unwrap();
        assert!(white.iter().all(|&v| v > 0.98));
    }

    #[test]
    fn indexed_lookup() {
        let cs = ColorSpace::Indexed {
            base: Arc::new(ColorSpace::Rgb),
            hival: 1,
            lookup: vec![255, 0, 0, 0, 0, 255],
        };
        assert_eq!(cs.to_rgb(&[1.0]), Some([0.0, 0.0, 1.0]));
        assert_eq!(cs.to_rgb(&[7.0]), Some([0.0, 0.0, 1.0]));
    }
}
