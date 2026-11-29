//! Colour spaces (ISO 32000-1 §8.6) and their conversion to sRGB.
//!
//! Conversion is deliberately simple: ICC profiles are not applied (the
//! component count decides the device space), CMYK uses the naive
//! subtractive formula and Lab uses the D65 sRGB matrix.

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
            ColorSpace::Rgb | ColorSpace::Lab { .. } => 3,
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
                    b"DeviceRGB" | b"CalRGB" | b"RGB" => Some(ColorSpace::Rgb),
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

pub(crate) fn cmyk_to_rgb(c: f32, m: f32, y: f32, k: f32) -> [f32; 3] {
    [
        (1.0 - c) * (1.0 - k),
        (1.0 - m) * (1.0 - k),
        (1.0 - y) * (1.0 - k),
    ]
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
        assert_eq!(
            ColorSpace::Cmyk.to_rgb(&[1.0, 0.0, 0.0, 0.0]),
            Some([0.0, 1.0, 1.0])
        );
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
