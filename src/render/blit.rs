//! Bilinear drawing of an upright image.
//!
//! `tiny-skia` draws a pixmap through its general raster pipeline. Page
//! images are nearly always upright, and for that case this computes the
//! same pixels, operation for operation in the same order, in one pass.

use tiny_skia::{Mask, PixmapMut, PixmapRef, Transform};

/// Targets beyond this are tiled by `tiny-skia`.
const MAX_TARGET_SIDE: u32 = 8191;
/// Device coordinates beyond this are left to `tiny-skia`'s own checks.
const MAX_COORDINATE: f32 = 1.0e6;
const FROM_U8: f32 = 1.0 / 255.0;
/// Areas from this many pixels on are drawn on several threads.
const PARALLEL_PIXELS: usize = 1 << 18;
/// Fewest rows handed to a thread at a time.
const PARALLEL_ROWS: usize = 16;

/// The two source indices and weights that one destination column or row
/// samples along its axis.
#[derive(Clone, Copy)]
struct Taps {
    index: [usize; 2],
    weight: [f32; 2],
}

/// Sampling positions of destination pixel `at`, for an image `len` long.
fn taps(at: usize, scale: f32, translate: f32, len: u32) -> Taps {
    let position = (at as f32 + 0.5) * scale + translate;
    let shifted = position + 0.5;
    let fraction = shifted - shifted.floor();
    // The largest float below `len`.
    let last = f32::from_bits((len as f32).to_bits() - 1);
    let first = position - 0.5;
    let index = [first, first + 1.0].map(|p| p.max(0.0).min(last) as usize);
    Taps {
        index,
        weight: [1.0 - fraction, fraction],
    }
}

/// The pixels `[start, end)` whose centres a non-anti-aliased edge pair
/// covers, clipped to `limit`.
fn span(a: f32, b: f32, limit: u32) -> (usize, usize) {
    let round = |v: f32| (((v * 64.0) as i32) + 32) >> 6;
    let clip = |v: f32| round(v.clamp(0.0, limit as f32)).clamp(0, limit as i32) as usize;
    (clip(a.min(b)), clip(a.max(b)))
}

/// Draw `source` over `target` through `transform` (source pixels to device
/// pixels) with bilinear filtering and source-over blending.
///
/// Returns `false`, drawing nothing, for any case not handled here.
pub(crate) fn draw_upright(
    target: &mut PixmapMut,
    source: PixmapRef,
    transform: Transform,
    opacity: f32,
    mask: Option<&Mask>,
) -> bool {
    let (width, height) = (target.width(), target.height());
    if transform.kx != 0.0 || transform.ky != 0.0 || width.max(height) > MAX_TARGET_SIDE {
        return false;
    }
    if mask.is_some_and(|m| m.width() != width || m.height() != height) {
        return false;
    }
    let left = transform.tx;
    let right = source.width() as f32 * transform.sx + transform.tx;
    let top = transform.ty;
    let bottom = source.height() as f32 * transform.sy + transform.ty;
    if ![left, right, top, bottom]
        .iter()
        .all(|v| v.abs() <= MAX_COORDINATE)
        || (right - left).abs() < 1.0 / 64.0
        || (bottom - top).abs() < 1.0 / 64.0
    {
        return false;
    }
    let Some(inverse) = transform.invert() else {
        return false;
    };
    // `tiny-skia` samples an unscaled image with the nearest filter.
    if inverse.sx == 1.0 && inverse.sy == 1.0 {
        return false;
    }
    let source_width = source.width() as usize;
    let source_height = source.height();
    let (x0, x1) = span(left, right, width);
    let (y0, y1) = span(top, bottom, height);
    if x0 >= x1 || y0 >= y1 {
        return true;
    }
    let columns: Vec<Taps> = (x0..x1)
        .map(|x| taps(x, inverse.sx, inverse.tx, source.width()))
        .collect();
    let pixels = source.data().as_chunks::<4>().0;
    let stride = width as usize;
    // The destination rows `y0..y1`, each drawn on its own.
    let destination = &mut target.data_mut().as_chunks_mut::<4>().0[y0 * stride..y1 * stride];
    let mask = mask.map(Mask::data);
    let draw_row = |y: usize, line: &mut [[u8; 4]]| {
        let row = taps(y, inverse.sy, inverse.ty, source_height);
        let rows = row
            .index
            .map(|i| &pixels[i * source_width..][..source_width]);
        let out = &mut line[x0..x1];
        let coverage = mask.map(|m| &m[y * stride + x0..][..x1 - x0]);
        for (i, (pixel, column)) in out.iter_mut().zip(&columns).enumerate() {
            let coverage = coverage.map(|c| c[i]);
            if coverage == Some(0) {
                continue;
            }
            let samples = [
                rows[0][column.index[0]],
                rows[0][column.index[1]],
                rows[1][column.index[0]],
                rows[1][column.index[1]],
            ];
            let flat = samples[1..] == [samples[0]; 3];
            // Adding transparent black changes nothing.
            if flat && samples[0] == [0; 4] {
                continue;
            }
            // Flat opaque areas (paper, margins) come out as they are: the
            // weighted sum is within rounding error of the sample itself.
            if flat && samples[0][3] == 255 && opacity == 1.0 && coverage.is_none_or(|c| c == 255) {
                *pixel = samples[0];
                continue;
            }
            let weights = [
                column.weight[0] * row.weight[0],
                column.weight[1] * row.weight[0],
                column.weight[0] * row.weight[1],
                column.weight[1] * row.weight[1],
            ];
            let mut colour = [0.0f32; 4];
            for (sample, weight) in samples.iter().zip(weights) {
                for c in 0..4 {
                    colour[c] += weight * (f32::from(sample[c]) * FROM_U8);
                }
            }
            if opacity != 1.0 {
                colour = colour.map(|v| v * opacity);
            }
            if let Some(coverage) = coverage {
                let coverage = f32::from(coverage) / 255.0;
                colour = colour.map(|v| v * coverage);
            }
            let remaining = 1.0 - colour[3];
            for c in 0..4 {
                let value = f32::from(pixel[c]) * FROM_U8 * remaining + colour[c];
                // Round half to even: the addition drops the fraction.
                const ROUND: f32 = 8_388_608.0;
                pixel[c] = (value.clamp(0.0, 1.0) * 255.0 + ROUND - ROUND) as u8;
            }
        }
    };
    // Waking other threads only pays off for a large area.
    if (x1 - x0) * (y1 - y0) >= PARALLEL_PIXELS && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        destination
            .par_chunks_mut(stride)
            .enumerate()
            .with_min_len(PARALLEL_ROWS)
            .for_each(|(i, line)| draw_row(y0 + i, line));
    } else {
        for (i, line) in destination.chunks_mut(stride).enumerate() {
            draw_row(y0 + i, line);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::{FilterQuality, Pixmap, PixmapPaint};

    /// A small deterministic random generator.
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }

        fn unit(&mut self) -> f32 {
            self.below(1 << 20) as f32 / (1 << 20) as f32
        }

        fn pixmap(&mut self, w: u32, h: u32) -> Pixmap {
            let mut map = Pixmap::new(w, h).unwrap();
            let flat = self.below(3) == 0;
            let mut previous = [0; 4];
            for px in map.data_mut().as_chunks_mut::<4>().0 {
                if flat && self.below(8) != 0 {
                    *px = previous;
                    continue;
                }
                let alpha = match self.below(4) {
                    0 => 0,
                    1 => self.below(256) as u8,
                    _ => 255,
                };
                for c in &mut px[..3] {
                    *c = (self.below(256) as u16 * alpha as u16 / 255) as u8;
                }
                px[3] = alpha;
                previous = *px;
            }
            map
        }
    }

    #[test]
    fn matches_tiny_skia() {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        let mut handled = 0;
        for case in 0..4000 {
            let source_size = (1 + random.below(40) as u32, 1 + random.below(40) as u32);
            let source = random.pixmap(source_size.0, source_size.1);
            // The last cases are large enough to be drawn on several threads.
            let size = if case < 3990 {
                (1 + random.below(70) as u32, 1 + random.below(70) as u32)
            } else {
                (600, 600)
            };
            let mut expected = random.pixmap(size.0, size.1);
            let mut actual = expected.clone();
            let mut scale = || {
                if case >= 3990 {
                    return 20.0 + random.unit() * 20.0;
                }
                let s = 0.05 + random.unit() * if random.below(2) == 0 { 2.0 } else { 9.0 };
                if random.below(4) == 0 { -s } else { s }
            };
            let (sx, sy) = (scale(), scale());
            // Some translations on the half and quarter pixel edges.
            let mut translate = |len: u32| {
                let t = random.unit() * len as f32 * 2.0 - len as f32 * 0.7;
                if random.below(3) == 0 {
                    (t * 4.0).round() / 4.0
                } else {
                    t
                }
            };
            let transform =
                Transform::from_row(sx, 0.0, 0.0, sy, translate(size.0), translate(size.1));
            let opacity = if random.below(3) == 0 {
                random.unit()
            } else {
                1.0
            };
            let mask = (random.below(3) == 0).then(|| {
                let mut mask = Mask::new(size.0, size.1).unwrap();
                for v in mask.data_mut() {
                    *v = [0, 255, random.below(256) as u8][random.below(3) as usize];
                }
                mask
            });
            if !draw_upright(
                &mut actual.as_mut(),
                source.as_ref(),
                transform,
                opacity,
                mask.as_ref(),
            ) {
                continue;
            }
            handled += 1;
            let paint = PixmapPaint {
                opacity,
                quality: FilterQuality::Bilinear,
                ..PixmapPaint::default()
            };
            expected.draw_pixmap(0, 0, source.as_ref(), &paint, transform, mask.as_ref());
            assert!(
                actual.data() == expected.data(),
                "case {case}: {transform:?} opacity {opacity} source {source_size:?} target {size:?} mask {}",
                mask.is_some()
            );
        }
        assert!(handled > 3000, "only {handled} cases handled");
    }
}
